//! Matching netlist instances with the cells placed in the layout.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;

use construkt_graph::{Connectivity, InstId, NetId};
use construkt_index::{Hit, LayoutIndex, PlacementId};

use crate::trace::label_text;
use crate::{trace, Stack, Start, TraceLimits};

/// Nets with more pins than this are taken for power and not followed.
const MAX_SIGNAL_PINS: usize = 10_000;

/// Most pin labels to follow. A design with more is not matched at all: with
/// some of its wiring unknown, matches could be wrong.
const MAX_PINS: usize = 5_000_000;

/// How many wires away a cell's surroundings may be compared. Larger
/// distances only matter for long chains of equal cells.
const MAX_RADIUS: usize = 32;

/// Which placed cell in the layout is which instance in the netlist.
///
/// A layout does not record instance names, but both sides are wired the
/// same way. [`Links::build`] follows every signal net through the metal,
/// starts from the nets whose names the top-cell labels give, and works
/// outward: the only inverter on net `a` in the layout must be the only
/// inverter on net `a` in the netlist, which tells its other net, and so on.
///
/// Only matches without an alternative are made. Cells that the wiring
/// cannot tell apart stay unmatched: two equal diodes on one wire, or
/// filler cells, which touch nothing but power. Layouts with more than 5
/// million signal pins are not matched at all.
#[derive(Debug, Clone, Default)]
pub struct Links {
    placements: HashMap<InstId, PlacementId>,
    instances: HashMap<PlacementId, InstId>,
    starts: HashMap<NetId, Start>,
    /// Netlist instances with a pin on a signal net: those that could match.
    pub wired_instances: usize,
    /// Matches that were given up because the two sides disagree about the
    /// nets on their pins, which points at an open or short circuit.
    pub conflicts: usize,
}

impl Links {
    /// Where an instance is placed, if it could be told.
    #[must_use]
    pub fn placement(&self, instance: InstId) -> Option<&PlacementId> {
        self.placements.get(&instance)
    }

    /// Which instance a placed cell is, if it could be told.
    #[must_use]
    pub fn instance(&self, placement: &PlacementId) -> Option<InstId> {
        self.instances.get(placement).copied()
    }

    /// A point on a net's metal to start a [`trace`] from. Unlike a label
    /// in the top cell, nets inside the design have one too.
    #[must_use]
    pub fn start(&self, net: NetId) -> Option<Start> {
        self.starts.get(&net).copied()
    }

    /// Number of instances matched.
    #[must_use]
    pub fn len(&self) -> usize {
        self.placements.len()
    }

    /// Returns `true` if nothing was matched.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    /// Matches the instances of `graph` with the placed cells of `index`.
    #[must_use]
    pub fn build(index: &LayoutIndex, graph: &Connectivity, stack: &Stack) -> Self {
        let netlist = netlist_side(graph);
        let layout = layout_side(index, graph, stack);
        let mut matcher = Matcher::new(&layout.side, &netlist);
        for (net, name) in &layout.names {
            matcher.pair_net(*net, name.index());
        }
        matcher.run();

        let mut links = Self {
            wired_instances: netlist.cells.iter().filter(|c| !c.pins.is_empty()).count(),
            ..Self::default()
        };
        let instances: Vec<InstId> = graph.instance_ids().collect();
        for (cell, matched) in matcher.cells.left.iter().enumerate() {
            let Some(other) = *matched else { continue };
            if matcher.disagree(cell, other) {
                links.conflicts += 1;
                continue;
            }
            let (id, placement) = (instances[other], layout.placements[cell].clone());
            links.placements.insert(id, placement.clone());
            links.instances.insert(placement, id);
        }
        for (net, start) in layout.starts.iter().enumerate() {
            if let Some(other) = matcher.nets.left[net] {
                // Any pin of the net knows its id.
                if let Some(&(cell, _)) = netlist.nets[other].first() {
                    let leaf = graph.instance(instances[cell]);
                    let id = leaf.pins.iter().find(|p| p.net.index() == other);
                    links.starts.extend(id.map(|p| (p.net, *start)));
                }
            }
        }
        links
    }
}

/// One side of the comparison: cells and nets, by number.
#[derive(Debug, Default)]
struct Side<'n> {
    cells: Vec<Cell<'n>>,
    /// The cells on each net, with the pin each uses.
    nets: Vec<Vec<(usize, &'n str)>>,
}

#[derive(Debug)]
struct Cell<'n> {
    kind: &'n str,
    /// Its signal pins and the net on each, sorted by pin.
    pins: Vec<(&'n str, usize)>,
}

/// The netlist's cells and signal nets, numbered as in `graph`.
fn netlist_side(graph: &Connectivity) -> Side<'_> {
    let mut side = Side {
        cells: Vec::with_capacity(graph.instances().len()),
        nets: vec![Vec::new(); graph.nets().len()],
    };
    for (i, leaf) in graph.instances().iter().enumerate() {
        let mut pins: Vec<(&str, usize)> = leaf
            .pins
            .iter()
            .filter(|p| graph.net(p.net).pins.len() <= MAX_SIGNAL_PINS)
            .map(|p| (&*p.pin, p.net.index()))
            .collect();
        pins.sort_unstable();
        for &(pin, net) in &pins {
            side.nets[net].push((i, pin));
        }
        side.cells.push(Cell {
            kind: &leaf.master,
            pins,
        });
    }
    side
}

/// The layout's cells and signal nets, as found by tracing.
struct LayoutSide<'n> {
    side: Side<'n>,
    /// Which placement each cell is.
    placements: Vec<PlacementId>,
    /// A point on each net.
    starts: Vec<Start>,
    /// Nets that a top-cell label names.
    names: Vec<(usize, NetId)>,
}

fn layout_side<'n>(index: &LayoutIndex, graph: &'n Connectivity, stack: &Stack) -> LayoutSide<'n> {
    // The signal pins of each cell type. Power pins are left out here, so
    // that power nets, which touch every cell, are never traced.
    let mut signal_pins: HashMap<&'n str, HashSet<&'n str>> = HashMap::new();
    let mut power_pins: HashSet<(&str, &str)> = HashSet::new();
    for leaf in graph.instances() {
        let pins = signal_pins.entry(&leaf.master).or_default();
        for p in &leaf.pins {
            if graph.net(p.net).pins.len() <= MAX_SIGNAL_PINS {
                pins.insert(&p.pin);
            } else {
                power_pins.insert((&leaf.master, &p.pin));
            }
        }
    }
    for (cell, pins) in &mut signal_pins {
        pins.retain(|pin| !power_pins.contains(&(*cell, *pin)));
    }
    let names: HashSet<&str> = signal_pins.values().flatten().copied().collect();

    let mut labels: Vec<Hit<'_>> = Vec::new();
    index.find_labels(
        |text| names.contains(text),
        |hit| {
            let is_pin = label_text(&hit)
                .zip(signal_pins.get(hit.cell))
                .is_some_and(|(text, pins)| pins.contains(text));
            if is_pin && !hit.placement.is_top() && stack.labeled_by(hit.shape.layer).is_some() {
                labels.push(hit);
            }
            if labels.len() > MAX_PINS {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        },
    );
    if labels.len() > MAX_PINS {
        labels.clear();
    }

    let mut out = LayoutSide {
        side: Side::default(),
        placements: Vec::new(),
        starts: Vec::new(),
        names: Vec::new(),
    };
    let mut cell_numbers: HashMap<PlacementId, usize> = HashMap::new();
    let mut seen: HashSet<(PlacementId, usize)> = HashSet::new();
    for label in &labels {
        if seen.contains(&(label.placement.clone(), label.shape.element)) {
            continue;
        }
        let start = Start::at_label(label);
        let found = trace(index, stack, &[start], TraceLimits::default());
        seen.extend(
            found
                .labels
                .iter()
                .map(|hit| (hit.placement.clone(), hit.shape.element)),
        );
        if !found.complete || found.shapes.is_empty() {
            continue;
        }
        // A pin may be drawn as separate pieces of metal that only join
        // inside the cell. Its first piece then already has a net, and
        // this piece belongs to the same one.
        let mut net = out.side.nets.len();
        let mut pins: Vec<(usize, &'n str)> = Vec::new();
        for pin in found.pins() {
            let Some((&kind, known)) = signal_pins.get_key_value(pin.cell) else {
                continue;
            };
            let Some(&name) = known.get(pin.pin.as_str()) else {
                continue;
            };
            let cell = *cell_numbers
                .entry(pin.placement.clone())
                .or_insert_with(|| {
                    out.placements.push(pin.placement.clone());
                    out.side.cells.push(Cell {
                        kind,
                        pins: Vec::new(),
                    });
                    out.side.cells.len() - 1
                });
            let existing = out.side.cells[cell].pins.iter().find(|(p, _)| *p == name);
            if let Some(&(_, earlier)) = existing {
                net = net.min(earlier);
            } else {
                pins.push((cell, name));
            }
        }
        if net == out.side.nets.len() {
            out.side.nets.push(Vec::new());
            out.starts.push(start);
        }
        for (cell, pin) in pins {
            out.side.cells[cell].pins.push((pin, net));
            out.side.nets[net].push((cell, pin));
        }
        let known = found.names().into_iter().filter_map(|n| graph.net_id(n));
        out.names.extend(known.map(|id| (net, id)));
    }
    for cell in &mut out.side.cells {
        cell.pins.sort_unstable();
    }
    out
}

/// Pairs of equal things on the two sides: `left[i] == Some(j)` exactly
/// when `right[j] == Some(i)`.
struct Pairs {
    left: Vec<Option<usize>>,
    right: Vec<Option<usize>>,
}

impl Pairs {
    fn new(left: usize, right: usize) -> Self {
        Self {
            left: vec![None; left],
            right: vec![None; right],
        }
    }

    /// Pairs the two if both are free.
    fn pair(&mut self, left: usize, right: usize) -> bool {
        if self.left[left].is_some() || self.right[right].is_some() {
            return false;
        }
        self.left[left] = Some(right);
        self.right[right] = Some(left);
        true
    }

    /// Pairs whatever is the only one of its color on both sides. Color 0
    /// means "nothing known".
    fn pair_unique(&mut self, left: &[u64], right: &[u64]) -> bool {
        let count = |colors: &[u64], paired: &[Option<usize>]| {
            let mut only: HashMap<u64, Option<usize>> = HashMap::new();
            for (i, &color) in colors.iter().enumerate() {
                if paired[i].is_none() && color != 0 {
                    only.entry(color)
                        .and_modify(|e| *e = None)
                        .or_insert(Some(i));
                }
            }
            only
        };
        let candidates = count(left, &self.left);
        let others = count(right, &self.right);
        let mut any = false;
        for (color, one) in candidates {
            if let (Some(l), Some(Some(r))) = (one, others.get(&color)) {
                any |= self.pair(l, *r);
            }
        }
        any
    }
}

/// Matches two sides by their wiring. Left is the layout, right the netlist.
struct Matcher<'s, 'n> {
    sides: [&'s Side<'n>; 2],
    cells: Pairs,
    nets: Pairs,
}

impl<'s, 'n> Matcher<'s, 'n> {
    fn new(left: &'s Side<'n>, right: &'s Side<'n>) -> Self {
        Self {
            sides: [left, right],
            cells: Pairs::new(left.cells.len(), right.cells.len()),
            nets: Pairs::new(left.nets.len(), right.nets.len()),
        }
    }

    fn pair_net(&mut self, left: usize, right: usize) {
        self.nets.pair(left, right);
    }

    /// Repeats until nothing more can be matched. Every match is a new
    /// fixed point for the next round. The nearest surroundings are
    /// compared first, so a fault in one corner of the design does not
    /// keep the rest from being matched.
    fn run(&mut self) {
        while self.neighbors() || self.round() {}
    }

    /// Matches what sits right next to earlier matches: the nets on the
    /// pins of a matched cell, and, on a matched net, the only cell of its
    /// type that is still open. This works even where the two sides differ
    /// a little further on.
    fn neighbors(&mut self) -> bool {
        let [left, right] = self.sides;
        let mut any = false;
        for (cell, other) in left.cells.iter().zip(&self.cells.left) {
            let Some(other) = *other else { continue };
            for &(pin, net) in &cell.pins {
                let same = right.cells[other].pins.iter().find(|(p, _)| *p == pin);
                if let Some(&(_, other_net)) = same {
                    any |= self.nets.pair(net, other_net);
                }
            }
        }
        for net in 0..left.nets.len() {
            let Some(other) = self.nets.left[net] else {
                continue;
            };
            let open = only_of_a_kind(left, net, &self.cells.left);
            let other_open = only_of_a_kind(right, other, &self.cells.right);
            for (kind, cell) in open {
                if let (Some(cell), Some(Some(other_cell))) = (cell, other_open.get(&kind)) {
                    any |= self.cells.pair(cell, *other_cell);
                }
            }
        }
        any
    }

    /// Compares ever larger surroundings until something new matches.
    ///
    /// Each cell and net gets a color, a number that stands for what it
    /// looks like: at first a cell's type, then its type and the colors of
    /// its nets, and so on, one wire further each time.
    fn round(&mut self) -> bool {
        let mut cells = [0, 1].map(|side| self.first_cell_colors(side));
        for _ in 0..MAX_RADIUS {
            let nets = [0, 1].map(|side| self.net_colors(side, &cells[side]));
            let mut progress = self.nets.pair_unique(&nets[0], &nets[1]);
            cells = [0, 1].map(|side| self.cell_colors(side, &nets[side]));
            progress |= self.cells.pair_unique(&cells[0], &cells[1]);
            if progress {
                return true;
            }
        }
        false
    }

    /// The color of a matched item: the same on both sides, and unlike any other.
    fn fixed(pairs: &Pairs, side: usize, i: usize, what: &str) -> Option<u64> {
        let other = if side == 0 {
            pairs.left[i]
        } else {
            pairs.right[i]
        }?;
        let right = if side == 0 { other } else { i };
        Some(color(&(what, right)))
    }

    fn first_cell_colors(&self, side: usize) -> Vec<u64> {
        let cells = self.sides[side].cells.iter().enumerate();
        cells
            .map(|(i, cell)| {
                Self::fixed(&self.cells, side, i, "cell").unwrap_or_else(|| color(&cell.kind))
            })
            .collect()
    }

    fn net_colors(&self, side: usize, cells: &[u64]) -> Vec<u64> {
        let nets = self.sides[side].nets.iter().enumerate();
        nets.map(|(i, pins)| {
            Self::fixed(&self.nets, side, i, "net").unwrap_or_else(|| {
                if pins.is_empty() {
                    return 0;
                }
                let mut around: Vec<(u64, &str)> =
                    pins.iter().map(|&(cell, pin)| (cells[cell], pin)).collect();
                around.sort_unstable();
                color(&around)
            })
        })
        .collect()
    }

    fn cell_colors(&self, side: usize, nets: &[u64]) -> Vec<u64> {
        let cells = self.sides[side].cells.iter().enumerate();
        cells
            .map(|(i, cell)| {
                Self::fixed(&self.cells, side, i, "cell").unwrap_or_else(|| {
                    if cell.pins.is_empty() {
                        return 0;
                    }
                    let around: Vec<(&str, u64)> = cell
                        .pins
                        .iter()
                        .map(|&(pin, net)| (pin, nets[net]))
                        .collect();
                    color(&(cell.kind, around))
                })
            })
            .collect()
    }

    /// Is some pin of a matched cell on one net in the layout, and on
    /// another in the netlist?
    fn disagree(&self, left: usize, right: usize) -> bool {
        let other = &self.sides[1].cells[right].pins;
        self.sides[0].cells[left].pins.iter().any(|(pin, net)| {
            let expected = other.iter().find(|(p, _)| p == pin).map(|(_, n)| *n);
            let matched = self.nets.left[*net];
            expected.is_some_and(|n| {
                matched.is_some_and(|m| m != n) || self.nets.right[n].is_some_and(|l| l != *net)
            })
        })
    }
}

/// The unmatched cells on a net by type and pin, where there is just one.
fn only_of_a_kind<'n>(
    side: &Side<'n>,
    net: usize,
    matched: &[Option<usize>],
) -> HashMap<(&'n str, &'n str), Option<usize>> {
    let mut only = HashMap::new();
    for &(cell, pin) in &side.nets[net] {
        if matched[cell].is_none() {
            only.entry((side.cells[cell].kind, pin))
                .and_modify(|e| *e = None)
                .or_insert(Some(cell));
        }
    }
    only
}

fn color(of: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    // 0 is reserved for "nothing known".
    hasher.finish().max(1)
}
