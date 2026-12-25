//! The connectivity graph: which cell pins share each wire.
//!
//! [`Connectivity::build`] takes a [`Netlist`] and flattens its hierarchy
//! into the actual cells (or transistors) of the design, joining each net
//! across module boundaries. Every net then knows every pin on it and every
//! instance knows its nets, so questions such as "what is on this net?",
//! "what does this cell connect to?" and "how are these two cells linked?"
//! are lookups rather than searches.
//!
//! ```
//! use construkt_graph::Connectivity;
//!
//! let netlist = construkt_netlist::parse_verilog(
//!     "module top(input a, output y); wire n;
//!        inv u1(.A(a), .Y(n)); inv u2(.A(n), .Y(y)); endmodule",
//! )?;
//! let graph = Connectivity::build(&netlist, None)?;
//! let n = graph.net_id("n").unwrap();
//! let on_n: Vec<String> = graph
//!     .net(n)
//!     .pins
//!     .iter()
//!     .map(|p| {
//!         let (instance, pin) = graph.pin(*p);
//!         format!("{}.{}", instance.path, pin.pin)
//!     })
//!     .collect();
//! assert_eq!(on_n, ["u1.Y", "u2.A"]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A definition with no instances inside (a black-box cell such as a
//! standard cell's `.blackbox.v`) stays a single leaf, and its port
//! directions tell which pins drive a net. Anything instantiated but never
//! defined is also a leaf, with pins named as they are connected.

mod build;

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;

pub use construkt_netlist::Direction;
use construkt_netlist::Netlist;

/// Identifies a net in a [`Connectivity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NetId(u32);

impl NetId {
    /// Position in [`Connectivity::nets`].
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Identifies a leaf instance in a [`Connectivity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstId(u32);

impl InstId {
    /// Position in [`Connectivity::instances`].
    #[must_use]
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// One cell or device in the flattened design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaf {
    /// Hierarchical path from the top, such as `u_core/u_alu/_123_`.
    pub path: Arc<str>,
    /// The cell or device it is an instance of. Shared by every instance
    /// of the same cell, so it is stored once.
    pub master: Arc<str>,
    /// Its connected pins.
    pub pins: Vec<PinNet>,
    /// Where a netlist file places it. See [`Connectivity::source`].
    pub(crate) written: Written,
}

/// A line of one of [`Connectivity::files`], kept small because every leaf
/// has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) file: Option<u16>,
    pub(crate) line: u32,
}

/// Where something is written in a netlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceLine<'a> {
    /// The file, as it was given to the reader.
    pub file: &'a str,
    /// 1-based line.
    pub line: u32,
}

/// One pin of a leaf and the net on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinNet {
    /// Pin name (a bus pin bit looks like `D[3]`), shared by every pin of
    /// that name.
    pub pin: Arc<str>,
    /// Direction, when the cell's definition says.
    pub direction: Direction,
    /// The net.
    pub net: NetId,
}

/// A net (a wire), with every name it goes by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Net {
    /// The name closest to the top of the hierarchy.
    pub name: Arc<str>,
    /// Other names for the same wire, in submodules or via `assign`.
    pub aliases: Vec<Arc<str>>,
    /// Every leaf pin on the net.
    pub pins: Vec<PinRef>,
}

/// Points at one pin of one leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PinRef {
    /// The leaf.
    pub instance: InstId,
    /// Position in that leaf's [`Leaf::pins`].
    pub pin: u32,
}

/// A pin of the top module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopPort {
    /// Pin bit name.
    pub name: String,
    /// Direction, if declared.
    pub direction: Direction,
    /// The net behind it.
    pub net: NetId,
}

/// One hop of a [`Connectivity::trace`]: across `net` to `instance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hop {
    /// The shared net.
    pub net: NetId,
    /// The instance reached.
    pub instance: InstId,
}

/// Limits that stop hostile or broken netlists from exhausting memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildLimits {
    /// Most leaf instances after flattening.
    pub max_instances: usize,
    /// Most module expansions (one per placed non-leaf instance).
    pub max_expansions: usize,
    /// Deepest hierarchy.
    pub max_depth: usize,
}

impl Default for BuildLimits {
    fn default() -> Self {
        Self {
            max_instances: 20_000_000,
            max_expansions: 5_000_000,
            max_depth: 256,
        }
    }
}

/// Why a graph could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GraphError {
    /// No module could serve as the top.
    NoTop,
    /// Several modules could be the top; pick one.
    AmbiguousTop(Vec<String>),
    /// The requested top module is not defined.
    UnknownTop(String),
    /// Two definitions share a name.
    Duplicate(String),
    /// A module contains itself, directly or indirectly.
    Cycle(Vec<String>),
    /// A [`BuildLimits`] value was exceeded.
    LimitExceeded {
        /// Which limit.
        limit: &'static str,
        /// Its value.
        max: usize,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTop => write!(f, "no module instantiates other cells, so there is no top"),
            Self::AmbiguousTop(names) => {
                write!(
                    f,
                    "several possible top modules ({}); choose one",
                    names.join(", ")
                )
            }
            Self::UnknownTop(name) => write!(f, "top module {name:?} is not defined"),
            Self::Duplicate(name) => write!(f, "{name:?} is defined more than once"),
            Self::Cycle(stack) => write!(f, "module hierarchy loops: {}", stack.join(" -> ")),
            Self::LimitExceeded { limit, max } => {
                write!(f, "design exceeds the {limit} limit of {max}")
            }
        }
    }
}

impl std::error::Error for GraphError {}

/// The flattened connectivity of one design.
#[derive(Debug, Clone)]
pub struct Connectivity {
    top: String,
    instances: Vec<Leaf>,
    nets: Vec<Net>,
    ports: Vec<TopPort>,
    files: Vec<String>,
    top_written: Written,
    /// Lookups by name. The keys share their text with the nets and
    /// instances, so they cost no extra copy of each name.
    net_names: HashMap<Arc<str>, NetId>,
    instance_paths: HashMap<Arc<str>, InstId>,
}

impl Connectivity {
    /// Flattens `netlist` from `top`, or from its only top module if `top`
    /// is `None`, with default [`BuildLimits`].
    ///
    /// # Errors
    ///
    /// See [`GraphError`].
    pub fn build(netlist: &Netlist, top: Option<&str>) -> Result<Self, GraphError> {
        Self::build_with_limits(netlist, top, BuildLimits::default())
    }

    /// Like [`build`](Self::build), with explicit limits.
    ///
    /// # Errors
    ///
    /// See [`GraphError`].
    pub fn build_with_limits(
        netlist: &Netlist,
        top: Option<&str>,
        limits: BuildLimits,
    ) -> Result<Self, GraphError> {
        build::build(netlist, top, limits)
    }

    /// Name of the top module.
    #[must_use]
    pub fn top(&self) -> &str {
        &self.top
    }

    /// The line that places an instance. An instance inside a module that is
    /// used many times shares its line with its copies. `None` if the
    /// netlist was not read from a file.
    ///
    /// # Panics
    ///
    /// Panics if `id` came from another graph.
    #[must_use]
    pub fn source(&self, id: InstId) -> Option<SourceLine<'_>> {
        self.source_line(self.instance(id).written)
    }

    /// The line that defines the top module, and with it the chip's pins.
    #[must_use]
    pub fn top_source(&self) -> Option<SourceLine<'_>> {
        self.source_line(self.top_written)
    }

    fn source_line(&self, written: Written) -> Option<SourceLine<'_>> {
        let file = self.files.get(usize::from(written.file?))?;
        Some(SourceLine {
            file,
            line: written.line,
        })
    }

    /// All leaf instances.
    #[must_use]
    pub fn instances(&self) -> &[Leaf] {
        &self.instances
    }

    /// The ids of all leaf instances, in order.
    pub fn instance_ids(&self) -> impl Iterator<Item = InstId> + '_ {
        // The instance count was checked against u32 when the graph was built.
        (0..self.instances.len()).map(|i| InstId(u32::try_from(i).unwrap_or(u32::MAX)))
    }

    /// All nets.
    #[must_use]
    pub fn nets(&self) -> &[Net] {
        &self.nets
    }

    /// The top module's pins.
    #[must_use]
    pub fn ports(&self) -> &[TopPort] {
        &self.ports
    }

    /// One net.
    ///
    /// # Panics
    ///
    /// If `id` came from another graph.
    #[must_use]
    pub fn net(&self, id: NetId) -> &Net {
        &self.nets[id.index()]
    }

    /// One leaf instance.
    ///
    /// # Panics
    ///
    /// If `id` came from another graph.
    #[must_use]
    pub fn instance(&self, id: InstId) -> &Leaf {
        &self.instances[id.index()]
    }

    /// The leaf and pin a [`PinRef`] points at.
    ///
    /// # Panics
    ///
    /// If `pin` came from another graph.
    #[must_use]
    pub fn pin(&self, pin: PinRef) -> (&Leaf, &PinNet) {
        let leaf = self.instance(pin.instance);
        (leaf, &leaf.pins[pin.pin as usize])
    }

    /// Finds a net by its name or any alias.
    #[must_use]
    pub fn net_id(&self, name: &str) -> Option<NetId> {
        self.net_names.get(name).copied()
    }

    /// Finds a leaf by its hierarchical path.
    #[must_use]
    pub fn instance_id(&self, path: &str) -> Option<InstId> {
        self.instance_paths.get(path).copied()
    }

    /// Instances that share a net with `id`, with the nets they share.
    /// Nets with more than `max_fanout` pins (typically power, ground and
    /// clocks) are ignored, since they connect nearly everything.
    #[must_use]
    pub fn neighbors(&self, id: InstId, max_fanout: usize) -> Vec<(InstId, Vec<NetId>)> {
        let mut shared: HashMap<InstId, Vec<NetId>> = HashMap::new();
        for pin in &self.instance(id).pins {
            let net = self.net(pin.net);
            if net.pins.len() > max_fanout {
                continue;
            }
            for other in &net.pins {
                if other.instance != id {
                    let nets = shared.entry(other.instance).or_default();
                    if !nets.contains(&pin.net) {
                        nets.push(pin.net);
                    }
                }
            }
        }
        let mut out: Vec<_> = shared.into_iter().collect();
        out.sort_by_key(|(inst, _)| *inst);
        out
    }

    /// The shortest chain of nets and instances from `from` to `to`, or
    /// `None` if they are not connected. Nets with more than `max_fanout`
    /// pins are not crossed (see [`neighbors`](Self::neighbors)).
    #[must_use]
    pub fn trace(&self, from: InstId, to: InstId, max_fanout: usize) -> Option<Vec<Hop>> {
        if from == to {
            return Some(Vec::new());
        }
        let mut came_from: HashMap<InstId, Hop> = HashMap::new();
        let mut net_seen = vec![false; self.nets.len()];
        let mut queue = VecDeque::from([from]);
        while let Some(current) = queue.pop_front() {
            for pin in &self.instance(current).pins {
                let net_index = pin.net.index();
                if net_seen[net_index] || self.nets[net_index].pins.len() > max_fanout {
                    continue;
                }
                net_seen[net_index] = true;
                for other in &self.nets[net_index].pins {
                    let next = other.instance;
                    if next == from || came_from.contains_key(&next) {
                        continue;
                    }
                    came_from.insert(
                        next,
                        Hop {
                            net: pin.net,
                            instance: current,
                        },
                    );
                    if next == to {
                        return Some(unwind(&came_from, from, to));
                    }
                    queue.push_back(next);
                }
            }
        }
        None
    }
}

/// Rebuilds the forward path from the back-pointers left by `trace`.
fn unwind(came_from: &HashMap<InstId, Hop>, from: InstId, to: InstId) -> Vec<Hop> {
    let mut hops = Vec::new();
    let mut at = to;
    while at != from {
        let back = came_from[&at];
        hops.push(Hop {
            net: back.net,
            instance: at,
        });
        at = back.instance;
    }
    hops.reverse();
    hops
}
