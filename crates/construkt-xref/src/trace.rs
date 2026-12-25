//! Following a net through the metal of a layout.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt;
use std::ops::ControlFlow;

use construkt_core::{Layer, Point, Rect};
use construkt_graph::{Connectivity, NetId};
use construkt_index::{Geometry, Hit, LayoutIndex, Outline, PlacementId};

use crate::Stack;

/// When a trace gives up. A power net can touch every cell of a chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceLimits {
    /// Most shapes and labels to collect.
    pub max_shapes: usize,
    /// Most neighbors to look at. A few huge overlapping shapes can have
    /// many more neighbors than the net has shapes.
    pub max_checks: usize,
}

impl Default for TraceLimits {
    /// 100,000 shapes and 10 million neighbors: enough for any signal net,
    /// and a few seconds of work at most for a power net.
    fn default() -> Self {
        Self {
            max_shapes: 100_000,
            max_checks: 10_000_000,
        }
    }
}

/// Where a trace starts: a point on a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Start {
    /// The point, in database units of the top cell.
    pub point: Point,
    /// A metal's or via's own layer, or a layer that labels a metal.
    pub layer: Layer,
}

impl Start {
    /// Starts at a label, on the metal that its layer names nets on.
    #[must_use]
    pub fn at_label(label: &Hit<'_>) -> Self {
        Self {
            point: label.shape.bbox.min(),
            layer: label.shape.layer,
        }
    }
}

/// One shape of a traced net.
#[derive(Debug, Clone)]
pub struct TracedShape<'a> {
    /// The shape and where it came from.
    pub hit: Hit<'a>,
    /// Which metal or via it is, as a position in [`Stack::parts`].
    pub part: usize,
}

/// Everything found by [`trace`].
#[derive(Debug, Clone, Default)]
pub struct Trace<'a> {
    /// The connected metal and via shapes, nearest to the start first.
    pub shapes: Vec<TracedShape<'a>>,
    /// Text labels sitting on those shapes: net names from the top cell and
    /// pin names from the cells inside it.
    pub labels: Vec<Hit<'a>>,
    /// How many separate pieces the starting points belong to: more than
    /// one means that no metal in the stack joins them.
    pub pieces: usize,
    /// Starting points with no metal under them.
    pub bare_starts: usize,
    /// `false` if the trace stopped at one of its [`TraceLimits`]. The net
    /// then has more shapes than listed, and `pieces` may be off.
    pub complete: bool,
}

/// A pin of a placed cell that a trace reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReachedPin<'a> {
    /// The cell type.
    pub cell: &'a str,
    /// The pin's name, from the label inside the cell.
    pub pin: String,
    /// Which copy of the cell, for [`LayoutIndex::instance_path`].
    pub placement: PlacementId,
}

impl<'a> Trace<'a> {
    /// The cell pins the trace reached, each listed once, in the order
    /// they were reached.
    #[must_use]
    pub fn pins(&self) -> Vec<ReachedPin<'a>> {
        let mut seen = HashSet::new();
        self.labels
            .iter()
            .filter(|hit| !hit.placement.is_top())
            .filter_map(|hit| {
                let pin = label_text(hit)?;
                seen.insert((hit.placement.clone(), pin))
                    .then(|| ReachedPin {
                        cell: hit.cell,
                        pin: pin.to_owned(),
                        placement: hit.placement.clone(),
                    })
            })
            .collect()
    }

    /// The distinct names that top-cell labels give this net.
    #[must_use]
    pub fn names(&self) -> BTreeSet<&str> {
        let top = self.labels.iter().filter(|hit| hit.placement.is_top());
        top.filter_map(label_text).collect()
    }

    /// The box around all traced shapes.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        self.shapes
            .iter()
            .map(|s| s.hit.shape.bbox)
            .reduce(|a, b| a.union(&b))
    }
}

/// Collects every shape connected to the starting points.
///
/// Two shapes connect if they overlap or touch and are on the same metal,
/// or are a metal and a via that joins it. The test is exact (see
/// [`Outline`]), so shapes that merely pass close by are never included.
/// Nothing is assumed about how the design is drawn: the pieces of a net
/// may be spread over any number of cells.
#[must_use]
pub fn trace<'a>(
    index: &'a LayoutIndex,
    stack: &Stack,
    starts: &[Start],
    limits: TraceLimits,
) -> Trace<'a> {
    let mut tracer = Tracer {
        index,
        stack,
        limits,
        checks: 0,
        seen: HashSet::new(),
        waiting: VecDeque::new(),
        out: Trace {
            complete: true,
            ..Trace::default()
        },
    };
    for start in starts {
        if tracer.follow(*start).is_break() {
            tracer.out.complete = false;
            break;
        }
    }
    tracer.out
}

/// The search state: a breadth-first walk over touching shapes.
struct Tracer<'a, 's> {
    index: &'a LayoutIndex,
    stack: &'s Stack,
    limits: TraceLimits,
    checks: usize,
    /// Shapes and labels already collected, by placement and element.
    seen: HashSet<(PlacementId, usize)>,
    /// Positions in `out.shapes` whose neighbors are still to be found.
    waiting: VecDeque<usize>,
    out: Trace<'a>,
}

impl<'a> Tracer<'a, '_> {
    /// Collects everything connected to one starting point.
    fn follow(&mut self, start: Start) -> ControlFlow<()> {
        let by_label = self.stack.labeled_by(start.layer);
        let Some(part) = by_label.or_else(|| self.stack.part_on(start.layer)) else {
            self.out.bare_starts += 1;
            return ControlFlow::Continue(());
        };
        let point = Rect::new(start.point, start.point);
        let layers = self.stack.shape_layers(part);
        let under = self.index.query(point, Some(&layers));
        let shapes: Vec<Hit<'a>> = under
            .into_iter()
            .filter(|hit| !matches!(hit.shape.geometry, Geometry::Label { .. }))
            // The query is generous around slanted wires.
            .filter(|hit| Outline::of(&hit.shape).contains_point(start.point))
            .collect();
        let Some(first) = shapes.first() else {
            self.out.bare_starts += 1;
            return ControlFlow::Continue(());
        };
        // Shapes under one point touch each other, so one stands for all.
        if self.seen.contains(&key(first)) {
            return ControlFlow::Continue(());
        }
        self.out.pieces += 1;
        for hit in shapes {
            self.collect(hit)?;
        }
        while let Some(next) = self.waiting.pop_front() {
            self.expand(next)?;
        }
        ControlFlow::Continue(())
    }

    /// Collects every neighbor of a shape that was collected before.
    fn expand(&mut self, position: usize) -> ControlFlow<()> {
        let TracedShape { hit, part } = &self.out.shapes[position];
        let outline = Outline::of(&hit.shape);
        let around = self.stack.parts()[*part].around();
        let index = self.index;
        for region in outline.boxes() {
            let mut flow = ControlFlow::Continue(());
            index.query_each(region, Some(around), |neighbor| {
                self.checks += 1;
                flow = if self.checks > self.limits.max_checks {
                    ControlFlow::Break(())
                } else if self.seen.contains(&key(&neighbor))
                    || !outline.touches(&Outline::of(&neighbor.shape))
                {
                    ControlFlow::Continue(())
                } else {
                    self.collect(neighbor)
                };
                flow
            });
            flow?;
        }
        ControlFlow::Continue(())
    }

    /// Adds a shape or label that is known to be on the net.
    fn collect(&mut self, hit: Hit<'a>) -> ControlFlow<()> {
        let layer = hit.shape.layer;
        let is_label = matches!(hit.shape.geometry, Geometry::Label { .. });
        let part = if is_label {
            self.stack.labeled_by(layer)
        } else {
            self.stack.part_on(layer)
        };
        // Otherwise a shape on a label layer, or text on a shape layer.
        let Some(part) = part else {
            return ControlFlow::Continue(());
        };
        if self.out.shapes.len() + self.out.labels.len() >= self.limits.max_shapes {
            return ControlFlow::Break(());
        }
        if self.seen.insert(key(&hit)) {
            if is_label {
                self.out.labels.push(hit);
            } else {
                self.waiting.push_back(self.out.shapes.len());
                self.out.shapes.push(TracedShape { hit, part });
            }
        }
        ControlFlow::Continue(())
    }
}

fn key(hit: &Hit<'_>) -> (PlacementId, usize) {
    (hit.placement.clone(), hit.shape.element)
}

pub(crate) fn label_text<'h>(hit: &'h Hit<'_>) -> Option<&'h str> {
    match &hit.shape.geometry {
        Geometry::Label { text, .. } => Some(text),
        _ => None,
    }
}

/// A net's metal, checked against the netlist. See [`trace_net`].
#[derive(Debug, Clone)]
pub struct NetTrace<'a> {
    /// The metal, vias and labels found.
    pub trace: Trace<'a>,
    /// Other netlist nets whose top-cell labels sit on the same metal. Two
    /// names on one wire usually mean a short circuit.
    pub also_named: Vec<NetId>,
    /// Do the cell pins on the metal match the pins in the netlist?
    pub pins: PinCheck,
}

impl<'a> NetTrace<'a> {
    /// Compares metal that was followed from somewhere on `net` with what
    /// the netlist says about that net.
    #[must_use]
    pub fn check(trace: Trace<'a>, graph: &Connectivity, net: NetId) -> Self {
        let mut also_named: Vec<NetId> = trace
            .names()
            .into_iter()
            .filter_map(|name| graph.net_id(name))
            .filter(|&other| other != net)
            .collect();
        also_named.sort_unstable();
        also_named.dedup();
        let pins = check_pins(&trace, graph, net);
        Self {
            trace,
            also_named,
            pins,
        }
    }
}

/// Cell pins on a net, in the layout and in the netlist.
///
/// A layout does not record the netlist's instance names, so pins are
/// counted by cell type and pin name: "three `nand2_1` cells on pin `A`".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinCheck {
    /// Pins with a counterpart on the other side.
    pub matched: usize,
    /// Pins the netlist puts on the net that the trace did not reach.
    pub only_in_netlist: Vec<PinCount>,
    /// Pins the trace reached that the netlist does not put on the net.
    /// Only cells that the netlist uses as cells are considered.
    pub only_in_layout: Vec<PinCount>,
}

/// A number of equal pins: same cell type, same pin name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinCount {
    /// The cell type.
    pub cell: String,
    /// The pin's name.
    pub pin: String,
    /// How many.
    pub count: usize,
}

impl PinCheck {
    /// Every pin on either side has a counterpart on the other.
    #[must_use]
    pub fn agrees(&self) -> bool {
        self.only_in_netlist.is_empty() && self.only_in_layout.is_empty()
    }
}

/// Why a net could not be traced.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TraceError {
    /// No label in the top cell carries the net's name, so there is no
    /// known place to start.
    NoLabel(String),
    /// The net has labels, but none lies on metal that the stack describes.
    NotOnMetal {
        /// The net.
        net: String,
        /// The layers its labels are on.
        layers: Vec<Layer>,
    },
}

impl fmt::Display for TraceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoLabel(net) => write!(
                f,
                "no label in the layout's top cell names net {net:?}; start from a point on it instead"
            ),
            Self::NotOnMetal { net, layers } => {
                let layers: Vec<String> = layers
                    .iter()
                    .map(|l| format!("{}/{}", l.layer, l.datatype))
                    .collect();
                write!(
                    f,
                    "the labels of net {net:?} (on {}) do not lie on any metal of the layer stack",
                    layers.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for TraceError {}

/// Follows the net whose top-cell labels carry one of `names`.
///
/// # Errors
///
/// Fails if there is no such label, or none that lies on a metal.
pub fn trace_labeled<'a>(
    index: &'a LayoutIndex,
    stack: &Stack,
    names: &[&str],
    limits: TraceLimits,
) -> Result<Trace<'a>, TraceError> {
    let labels: Vec<Hit<'_>> = index
        .top_labels()
        .filter(|hit| label_text(hit).is_some_and(|text| names.contains(&text)))
        .collect();
    let net = || names.first().copied().unwrap_or_default().to_owned();
    if labels.is_empty() {
        return Err(TraceError::NoLabel(net()));
    }
    let starts: Vec<Start> = labels.iter().map(Start::at_label).collect();
    let found = trace(index, stack, &starts, limits);
    if found.shapes.is_empty() {
        let layers: BTreeSet<Layer> = starts.iter().map(|s| s.layer).collect();
        return Err(TraceError::NotOnMetal {
            net: net(),
            layers: layers.into_iter().collect(),
        });
    }
    Ok(found)
}

/// Follows a netlist net through the layout's metal, starting from its
/// labels in the top cell, and compares the cell pins it reaches with the
/// pins the netlist puts on it.
///
/// # Errors
///
/// Fails if no top-cell label names the net, or none lies on a metal.
pub fn trace_net<'a>(
    index: &'a LayoutIndex,
    graph: &Connectivity,
    net: NetId,
    stack: &Stack,
    limits: TraceLimits,
) -> Result<NetTrace<'a>, TraceError> {
    let n = graph.net(net);
    let names: Vec<&str> = std::iter::once(&*n.name)
        .chain(n.aliases.iter().map(|a| &**a))
        .collect();
    let trace = trace_labeled(index, stack, &names, limits)?;
    Ok(NetTrace::check(trace, graph, net))
}

fn check_pins(trace: &Trace<'_>, graph: &Connectivity, net: NetId) -> PinCheck {
    // Per cell type and pin name: how many in the netlist, how many in the
    // layout.
    let mut counts: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    for &pin in &graph.net(net).pins {
        let (leaf, pin) = graph.pin(pin);
        let key = (leaf.master.to_string(), pin.pin.to_string());
        counts.entry(key).or_default().0 += 1;
    }
    let mut others: BTreeMap<(&str, String), usize> = BTreeMap::new();
    for p in trace.pins() {
        match counts.get_mut(&(p.cell.to_owned(), p.pin.clone())) {
            Some((_, in_layout)) => *in_layout += 1,
            None => *others.entry((p.cell, p.pin)).or_default() += 1,
        }
    }
    if !others.is_empty() {
        // Blocks that the netlist takes apart have labels too. Only what it
        // uses as a cell has pins that can be missing.
        let cells: HashSet<&str> = graph.instances().iter().map(|leaf| &*leaf.master).collect();
        others.retain(|(cell, _), _| cells.contains(cell));
    }
    counts.extend(
        others
            .into_iter()
            .map(|((cell, pin), n)| ((cell.to_owned(), pin), (0, n))),
    );

    let mut check = PinCheck::default();
    for ((cell, pin), (in_netlist, in_layout)) in counts {
        check.matched += in_netlist.min(in_layout);
        let missing = in_netlist.saturating_sub(in_layout);
        let extra = in_layout.saturating_sub(in_netlist);
        for (list, count) in [
            (&mut check.only_in_netlist, missing),
            (&mut check.only_in_layout, extra),
        ] {
            if count > 0 {
                let (cell, pin) = (cell.clone(), pin.clone());
                list.push(PinCount { cell, pin, count });
            }
        }
    }
    check
}
