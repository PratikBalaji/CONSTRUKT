//! Hybrid search: one question over look-alikes, location and wiring.
//!
//! CONSTRUKT has three ways to find things: fingerprints say what a cell is
//! *like*, the geometry index says *where* it is, and the netlist and the
//! metal say what it is *connected* to. [`search`] combines them: "cells
//! like this NAND gate, in this corner of the chip, on net `reset`".
//!
//! Location and wiring are facts, so they decide which cells are in the
//! answer at all. Likeness is an estimate, so it only decides their order.
//! A cell in the wrong place, or on another net, is never returned, however
//! similar it is.
//!
//! What is searched are the placed cells of a layout: each result is one
//! copy of a cell at one spot, with its netlist name where that is known.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::ops::ControlFlow;

use construkt_core::Rect;
use construkt_embed::{instance_fingerprint, Comparison, Fingerprint, NameMatcher};
use construkt_graph::{Connectivity, InstId, NetId};
use construkt_index::{LayoutIndex, Placed, PlacementId};
use construkt_xref::{trace, trace_labeled, Links, Stack, TraceError, TraceLimits};

/// Names scoring below this do not count as resembling the text.
const MIN_NAME_SCORE: f32 = 0.2;

/// How much to look at and to return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchLimits {
    /// Most results to return.
    pub max_found: usize,
    /// Most placed cells to look at. A tiny file can place billions.
    pub max_scanned: usize,
}

impl SearchLimits {
    /// At most `max_found` results, after looking at no more than 5 million
    /// placed cells, which takes a few seconds.
    #[must_use]
    pub fn results(max_found: usize) -> Self {
        Self {
            max_found,
            max_scanned: 5_000_000,
        }
    }
}

/// What to search. Only the layout is required; conditions that need more
/// say so in a [`SearchError`].
#[derive(Debug, Clone, Copy)]
pub struct Design<'a> {
    /// The layout.
    pub index: &'a LayoutIndex,
    /// A fingerprint for each layout cell, from
    /// [`construkt_embed::cell_fingerprints`].
    pub fingerprints: &'a [(String, Fingerprint)],
    /// Which layers connect, to follow nets through metal.
    pub stack: Option<&'a Stack>,
    /// The netlist.
    pub graph: Option<&'a Connectivity>,
    /// Which placed cell is which netlist instance.
    pub links: Option<&'a Links>,
}

/// A search question. Leave out what does not matter.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// What the cells should be like. This ranks the results.
    pub like: Option<Like>,
    /// Only cells whose box touches this region, in database units.
    pub region: Option<Rect>,
    /// Only cells with a pin on this net.
    pub net: Option<String>,
}

/// What a cell can be like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Like {
    /// Shaped like this layout cell. Copies of the cell itself count too.
    Cell(String),
    /// Wired like this netlist instance, which is left out of the results.
    Instance {
        /// Its path, such as `u_core/_123_`.
        path: String,
        /// Nets with more pins than this do not count as wiring in common.
        max_fanout: usize,
    },
    /// Named roughly like this: the cell type or the instance path.
    Name(String),
}

/// One placed cell that fits the question.
#[derive(Debug, Clone)]
pub struct Found<'a> {
    /// The cell and where it is placed.
    pub placed: Placed<'a>,
    /// Which netlist instance it is, if known.
    pub instance: Option<InstId>,
    /// How well it fits [`Query::like`], from 0 to 1, and the score of each
    /// aspect. `None` if the question has no such part.
    pub likeness: Option<Comparison>,
    /// The cell's pins on [`Query::net`].
    pub pins_on_net: Vec<String>,
}

/// The answer to a [`Query`].
#[derive(Debug, Clone)]
pub struct Results<'a> {
    /// The best matches, best first. Without [`Query::like`], in the order
    /// the design places them.
    pub found: Vec<Found<'a>>,
    /// How many cells fit all conditions, listed or not.
    pub total: usize,
    /// `false` if the search stopped at [`SearchLimits::max_scanned`], or
    /// the net was too large to follow completely. There may then be more
    /// cells that fit, and better ones.
    pub complete: bool,
}

/// Why a question could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SearchError {
    /// The question has no condition at all.
    Empty,
    /// There is no layout cell with this name.
    UnknownCell(String),
    /// There is no netlist instance with this path.
    UnknownInstance(String),
    /// There is no netlist net with this name.
    UnknownNet(String),
    /// The question needs something that was not given.
    Missing(&'static str),
    /// The net could not be followed.
    Trace(TraceError),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(
                f,
                "give at least one condition: a likeness, a region or a net"
            ),
            Self::UnknownCell(name) => write!(f, "no layout cell named {name:?}"),
            Self::UnknownInstance(path) => write!(f, "no instance named {path:?} in the netlist"),
            Self::UnknownNet(name) => write!(f, "no net named {name:?} in the netlist"),
            Self::Missing(what) => write!(f, "this question needs {what}"),
            Self::Trace(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SearchError {}

/// Finds the placed cells that fit every condition of `query`, and returns
/// the best ones.
///
/// # Errors
///
/// Fails if the question is empty, names something unknown, or needs a
/// netlist or layer stack that `design` does not have.
pub fn search<'a>(
    design: &Design<'a>,
    query: &Query,
    limits: SearchLimits,
) -> Result<Results<'a>, SearchError> {
    if query.like.is_none() && query.region.is_none() && query.net.is_none() {
        return Err(SearchError::Empty);
    }
    let mut ranking = Ranking::new(design, query.like.as_ref())?;
    let mut best = Best::new(limits.max_found);
    let mut consider = |placed: Placed<'a>, pins_on_net: Vec<String>| {
        let instance = design.links.and_then(|l| l.instance(&placed.placement));
        let likeness = match ranking.score(&placed, instance) {
            Score::Unranked => None,
            Score::Ranked(comparison) => Some(comparison),
            Score::Unfit => return,
        };
        best.push(Found {
            placed,
            instance,
            likeness,
            pins_on_net,
        });
    };

    // The narrower condition picks the candidates; the other one checks them.
    let complete;
    if let Some(name) = &query.net {
        let (on_net, whole_net) = cells_on_net(design, name)?;
        complete = whole_net;
        for (placement, pins) in on_net {
            let Some(placed) = design.index.placed(&placement) else {
                continue;
            };
            if query.region.is_none_or(|r| r.intersects(&placed.bbox)) {
                consider(placed, pins.into_iter().collect());
            }
        }
    } else {
        let mut scanned = 0;
        complete = design.index.each_placement(query.region, |placed| {
            if scanned == limits.max_scanned {
                return ControlFlow::Break(());
            }
            scanned += 1;
            consider(placed, Vec::new());
            ControlFlow::Continue(())
        });
    }

    Ok(Results {
        total: best.total,
        found: best.finish(),
        complete,
    })
}

/// Keeps the best results without holding on to all of them.
struct Best<'a> {
    found: Vec<Found<'a>>,
    max: usize,
    /// Results seen, kept or not.
    total: usize,
}

impl<'a> Best<'a> {
    fn new(max: usize) -> Self {
        Self {
            found: Vec::new(),
            max,
            total: 0,
        }
    }

    fn push(&mut self, found: Found<'a>) {
        self.total += 1;
        self.found.push(found);
        // Sorting only once in a while keeps this cheap.
        if self.found.len() >= self.max.saturating_mul(2).max(1024) {
            self.shrink();
        }
    }

    /// Drops all but the best. The sort is stable, so equally good results
    /// stay in design order.
    fn shrink(&mut self) {
        let score = |f: &Found<'_>| f.likeness.as_ref().map_or(0.0, |c| c.score);
        self.found.sort_by(|a, b| score(b).total_cmp(&score(a)));
        self.found.truncate(self.max);
    }

    fn finish(mut self) -> Vec<Found<'a>> {
        self.shrink();
        self.found
    }
}

type PinsByCell = Vec<(PlacementId, BTreeSet<String>)>;

/// The placed cells whose pins the net's metal reaches, nearest to its
/// start first, and whether that is all of them.
fn cells_on_net(design: &Design<'_>, name: &str) -> Result<(PinsByCell, bool), SearchError> {
    let stack = design
        .stack
        .ok_or(SearchError::Missing("a layer stack, to follow the net"))?;
    let limits = TraceLimits::default();
    let found = if let Some(graph) = design.graph {
        let net = graph
            .net_id(name)
            .ok_or_else(|| SearchError::UnknownNet(name.to_owned()))?;
        match trace_labeled(design.index, stack, &names(graph, net), limits) {
            // Nets inside the design have no label in the top cell, but a
            // matched cell on the net gives a place to start.
            Err(e) => {
                let start = design.links.and_then(|l| l.start(net));
                let start = start.ok_or(SearchError::Trace(e))?;
                trace(design.index, stack, &[start], limits)
            }
            Ok(found) => found,
        }
    } else {
        trace_labeled(design.index, stack, &[name], limits).map_err(SearchError::Trace)?
    };
    let mut order: HashMap<PlacementId, usize> = HashMap::new();
    let mut cells: PinsByCell = Vec::new();
    for pin in found.pins() {
        let at = *order.entry(pin.placement.clone()).or_insert_with(|| {
            cells.push((pin.placement.clone(), BTreeSet::new()));
            cells.len() - 1
        });
        cells[at].1.insert(pin.pin);
    }
    Ok((cells, found.complete))
}

fn names(graph: &Connectivity, net: NetId) -> Vec<&str> {
    let net = graph.net(net);
    std::iter::once(&*net.name)
        .chain(net.aliases.iter().map(|a| &**a))
        .collect()
}

/// How well one placed cell fits.
enum Score {
    /// The question does not ask for a likeness.
    Unranked,
    /// It fits this well.
    Ranked(Comparison),
    /// It cannot be compared, or is nothing like it.
    Unfit,
}

/// Scores placed cells against [`Query::like`].
enum Ranking<'a> {
    None,
    Cell {
        /// Every cell type's likeness, computed once: there are far fewer
        /// types than copies.
        by_type: BTreeMap<&'a str, Comparison>,
    },
    Instance {
        graph: &'a Connectivity,
        itself: InstId,
        fingerprint: Fingerprint,
        max_fanout: usize,
    },
    Name {
        matcher: NameMatcher,
        by_type: HashMap<&'a str, f32>,
        graph: Option<&'a Connectivity>,
    },
}

impl<'a> Ranking<'a> {
    fn new(design: &Design<'a>, like: Option<&Like>) -> Result<Self, SearchError> {
        Ok(match like {
            None => Self::None,
            Some(Like::Cell(name)) => {
                let all = design.fingerprints;
                let (_, wanted) = all
                    .iter()
                    .find(|(n, _)| n == name)
                    .ok_or_else(|| SearchError::UnknownCell(name.clone()))?;
                let compared = all.iter().map(|(n, f)| (n.as_str(), wanted.compare(f)));
                Self::Cell {
                    by_type: compared.collect(),
                }
            }
            Some(Like::Instance { path, max_fanout }) => {
                let graph = design.graph.ok_or(SearchError::Missing("a netlist"))?;
                if design.links.is_none() {
                    return Err(SearchError::Missing(
                        "a layer stack, to tell which placed cell is which instance",
                    ));
                }
                let itself = graph
                    .instance_id(path)
                    .ok_or_else(|| SearchError::UnknownInstance(path.clone()))?;
                Self::Instance {
                    graph,
                    itself,
                    fingerprint: instance_fingerprint(graph, itself, *max_fanout),
                    max_fanout: *max_fanout,
                }
            }
            Some(Like::Name(text)) => Self::Name {
                matcher: NameMatcher::new(text),
                by_type: HashMap::new(),
                graph: design.graph,
            },
        })
    }

    fn score(&mut self, placed: &Placed<'a>, instance: Option<InstId>) -> Score {
        match self {
            Self::None => Score::Unranked,
            Self::Cell { by_type } => by_type
                .get(placed.cell)
                .map_or(Score::Unfit, |c| Score::Ranked(c.clone())),
            Self::Instance {
                graph,
                itself,
                fingerprint,
                max_fanout,
            } => match instance {
                Some(id) if id != *itself => {
                    let other = instance_fingerprint(graph, id, *max_fanout);
                    Score::Ranked(fingerprint.compare(&other))
                }
                _ => Score::Unfit,
            },
            Self::Name {
                matcher,
                by_type,
                graph,
            } => {
                let cell = *by_type
                    .entry(placed.cell)
                    .or_insert_with(|| matcher.score(placed.cell));
                let path = graph
                    .zip(instance)
                    .map_or(0.0, |(g, id)| matcher.score(&g.instance(id).path));
                let score = cell.max(path);
                if score < MIN_NAME_SCORE {
                    return Score::Unfit;
                }
                Score::Ranked(Comparison {
                    score,
                    blocks: vec![("cell name", cell), ("instance name", path)],
                })
            }
        }
    }
}
