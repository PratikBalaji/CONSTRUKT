//! Links between a chip's layout and its netlist.
//!
//! GDSII and OASIS files keep the shapes and where each cell is placed, but
//! not the names the netlist gives its instances (`u_core/_123_`). So the
//! links go through the names both sides do share:
//!
//! - **Cell types.** A netlist instance of `sky130_fd_sc_hd__nand2_1` should
//!   be a placed copy of the layout cell with that name. [`compare`] counts
//!   both sides for every cell type, which is a quick check that the layout
//!   and the netlist describe the same design (a "count check", the first
//!   step of a full layout-versus-schematic comparison).
//! - **Nets.** Text labels on the layout's top cell usually name its pins,
//!   and pins are nets. [`net_labels`] finds the labels of a netlist net,
//!   giving its position on the chip, and [`compare`] reports how many top
//!   labels name a net.
//! - **Metal.** From a label (or any point), [`trace`] follows a net from
//!   shape to touching shape and through the vias between layers, given a
//!   [`Stack`] that says which layers connect. [`trace_net`] then compares
//!   the cell pins it reached with the ones the netlist lists.
//!
//! ```
//! use construkt_core::{Layer, Point};
//! use construkt_gds::{Cell, Element, Library, Reference, Text, Transform, Units};
//! use construkt_graph::Connectivity;
//! use construkt_index::LayoutIndex;
//!
//! let mut top = Cell::new("chip");
//! top.elements.push(Element::Ref(Reference {
//!     cell: "INV".into(),
//!     origin: Point::new(0, 0),
//!     transform: Transform::IDENTITY,
//! }));
//! top.elements.push(Element::Text(Text {
//!     layer: Layer { layer: 68, datatype: 5 },
//!     position: Point::new(5, 5),
//!     text: "a".into(),
//!     transform: Transform::IDENTITY,
//! }));
//! let mut layout = Library::new("chip", Units::default());
//! layout.cells.extend([Cell::new("INV"), top]);
//! let index = LayoutIndex::build(&layout, "chip").unwrap();
//!
//! let netlist = construkt_netlist::parse_verilog(
//!     "module chip(input a, output y); INV u1 (.A(a), .Y(y)); endmodule",
//! )
//! .unwrap();
//! let graph = Connectivity::build(&netlist, None).unwrap();
//!
//! let report = construkt_xref::compare(&layout, &index, &graph);
//! assert_eq!(report.agreeing(), 1); // one INV on each side
//! assert_eq!(report.labels.naming_a_net, 1); // the label "a" is net a
//!
//! let a = graph.net_id("a").unwrap();
//! let found = construkt_xref::net_labels(&index, &graph, a, true, 10);
//! assert_eq!(found.hits[0].shape.bbox.min(), Point::new(5, 5));
//! ```

mod link;
mod stack;
mod trace;

pub use link::Links;
pub use stack::{Part, Stack, StackError};
pub use trace::{
    trace, trace_labeled, trace_net, NetTrace, PinCheck, PinCount, ReachedPin, Start, Trace,
    TraceError, TraceLimits, TracedShape,
};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::ControlFlow;

use construkt_gds::{Element, Library};
use construkt_graph::{Connectivity, NetId};
use construkt_index::{Geometry, Hit, LayoutIndex};

/// How many label texts that name no net [`compare`] keeps as examples.
const EXAMPLES: usize = 20;

/// One cell type, counted on both sides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellCount {
    /// The name, as the netlist spells it (or the layout, for layout-only cells).
    pub name: String,
    /// The matching layout cell, if it is spelled differently (only case
    /// differs) or `None` when the names are identical or there is none.
    pub layout_name: Option<String>,
    /// Instances in the flattened netlist.
    pub in_netlist: u64,
    /// Copies in the layout, counting every level of nesting.
    pub in_layout: u64,
}

impl CellCount {
    /// Both sides have it, the same number of times.
    #[must_use]
    pub fn agrees(&self) -> bool {
        self.in_netlist > 0 && self.in_netlist == self.in_layout
    }
}

/// How well the top cell's labels line up with netlist nets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelCheck {
    /// Text labels placed directly in the layout's top cell.
    pub top_labels: u64,
    /// Of those, labels whose text is the name (or an alias) of a netlist net.
    pub naming_a_net: u64,
    /// A few label texts that name no net, for a first look.
    pub unmatched_examples: Vec<String>,
}

/// The result of [`compare`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comparison {
    /// Every cell type the netlist uses, plus layout leaf cells (cells
    /// that place no others) that the netlist does not use, such as filler
    /// or tap cells. Sorted with disagreements first, then by name.
    pub cells: Vec<CellCount>,
    /// How the top cell's labels line up with nets.
    pub labels: LabelCheck,
}

impl Comparison {
    /// Cell types with the same count on both sides.
    #[must_use]
    pub fn agreeing(&self) -> usize {
        self.cells.iter().filter(|c| c.agrees()).count()
    }

    /// Cell types the netlist uses but the layout has no cell for.
    pub fn netlist_only(&self) -> impl Iterator<Item = &CellCount> {
        self.cells
            .iter()
            .filter(|c| c.in_netlist > 0 && c.in_layout == 0)
    }

    /// Layout leaf cells the netlist never uses.
    pub fn layout_only(&self) -> impl Iterator<Item = &CellCount> {
        self.cells.iter().filter(|c| c.in_netlist == 0)
    }

    /// Cell types on both sides, but with different counts.
    pub fn different_counts(&self) -> impl Iterator<Item = &CellCount> {
        self.cells
            .iter()
            .filter(|c| c.in_netlist > 0 && c.in_layout > 0 && c.in_netlist != c.in_layout)
    }
}

/// Counts each cell type in the layout and in the netlist, and checks the
/// top cell's labels against the netlist's nets.
///
/// Cell names are matched exactly first, then ignoring case. A layout cell
/// is matched to one netlist type at most, and a case-insensitive match is
/// made only when exactly one layout cell fits. `library` must
/// be the library `index` was built from.
#[must_use]
pub fn compare(library: &Library, index: &LayoutIndex, graph: &Connectivity) -> Comparison {
    let mut netlist: BTreeMap<&str, u64> = BTreeMap::new();
    for leaf in graph.instances() {
        *netlist.entry(&*leaf.master).or_default() += 1;
    }

    let placed = index.placed_cells();
    let exact: HashMap<&str, u64> = placed.iter().map(|p| (p.name, p.copies)).collect();
    // Layout cells a netlist type names exactly are taken first, so a
    // case-insensitive match can never count the same copies twice.
    let mut used: HashSet<&str> = netlist
        .keys()
        .copied()
        .filter(|name| exact.contains_key(name))
        .collect();
    let mut folded: HashMap<String, Vec<(&str, u64)>> = HashMap::new();
    for p in placed.iter().filter(|p| !used.contains(p.name)) {
        folded
            .entry(p.name.to_lowercase())
            .or_default()
            .push((p.name, p.copies));
    }

    let mut cells: Vec<CellCount> = netlist
        .iter()
        .map(|(&name, &in_netlist)| {
            let (layout_name, in_layout) = if let Some(&n) = exact.get(name) {
                (None, n)
            } else {
                // Only a single unclaimed layout cell is a safe match: with
                // two candidates (`Inv` and `INV` for `inv`) it is a guess.
                match folded.get(&name.to_lowercase()).map(Vec::as_slice) {
                    Some(&[(other, n)]) if used.insert(other) => (Some(other.to_owned()), n),
                    _ => (None, 0),
                }
            };
            CellCount {
                name: name.to_owned(),
                layout_name,
                in_netlist,
                in_layout,
            }
        })
        .collect();
    cells.extend(
        placed
            .iter()
            .filter(|p| p.is_leaf && p.name != index.top() && !used.contains(p.name))
            .map(|p| CellCount {
                name: p.name.to_owned(),
                layout_name: None,
                in_netlist: 0,
                in_layout: p.copies,
            }),
    );
    cells.sort_by(|a, b| {
        a.agrees()
            .cmp(&b.agrees())
            .then_with(|| a.name.cmp(&b.name))
    });

    Comparison {
        cells,
        labels: check_labels(library, index.top(), graph),
    }
}

fn check_labels(library: &Library, top: &str, graph: &Connectivity) -> LabelCheck {
    let mut check = LabelCheck::default();
    let Some(cell) = library.cells.iter().find(|c| c.name == top) else {
        return check;
    };
    for element in &cell.elements {
        let Element::Text(t) = element else { continue };
        check.top_labels += 1;
        if graph.net_id(&t.text).is_some() {
            check.naming_a_net += 1;
        } else if check.unmatched_examples.len() < EXAMPLES
            && !check.unmatched_examples.contains(&t.text)
        {
            check.unmatched_examples.push(t.text.clone());
        }
    }
    check
}

/// Labels found by [`net_labels`].
#[derive(Debug, Clone)]
pub struct NetLabels<'a> {
    /// The labels, in the order the design lists them.
    pub hits: Vec<Hit<'a>>,
    /// `false` if the search stopped at its limit and more labels exist.
    pub complete: bool,
}

/// The layout labels that name `net` (by its name or any alias), in the
/// order the design lists them, stopping after `max` of them.
///
/// With `top_only`, only labels placed directly in the top cell count. That
/// is usually what you want: labels inside standard cells name the cell's
/// own pins (`A`, `Y`), which would clash with nets of the same name.
///
/// The limit matters without `top_only`: a label inside a cell placed a
/// billion times is a billion labels, so the search stops after `max` and
/// says so in [`NetLabels::complete`].
#[must_use]
pub fn net_labels<'a>(
    index: &'a LayoutIndex,
    graph: &Connectivity,
    net: NetId,
    top_only: bool,
    max: usize,
) -> NetLabels<'a> {
    let n = graph.net(net);
    let names: HashSet<&str> = std::iter::once(&*n.name)
        .chain(n.aliases.iter().map(|a| &**a))
        .collect();
    let carries_name = |hit: &Hit<'_>| matches!(&hit.shape.geometry, Geometry::Label { text, .. } if names.contains(text.as_str()));
    let mut hits = Vec::new();
    let mut complete = true;
    let mut keep = |hit: Hit<'a>| {
        if hits.len() == max {
            complete = false;
            return ControlFlow::Break(());
        }
        hits.push(hit);
        ControlFlow::Continue(())
    };
    if top_only {
        for hit in index.top_labels().filter(carries_name) {
            if keep(hit).is_break() {
                break;
            }
        }
    } else {
        index.find_labels(|text| names.contains(text), keep);
    }
    NetLabels { hits, complete }
}
