//! The netlist tools: connectivity questions over the loaded design.

use std::collections::HashMap;

use construkt_graph::{Connectivity, Direction, InstId, NetId, PinRef};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::tools::{cap, Server, MAX_RESULTS};
use crate::Design;

/// Nets with more pins than this are not crossed by `trace_connection`
/// (or used by `similar_instances`) unless the agent asks: they are
/// usually power, ground or clocks.
pub(crate) const DEFAULT_MAX_FANOUT: usize = 50;
/// How many of the most used cells `netlist_summary` lists.
const TOP_CELLS: usize = 30;
/// How many of the top module's pins `netlist_summary` lists.
const TOP_PORTS: usize = 50;
/// How many reader warnings `netlist_summary` quotes.
const WARNING_EXAMPLES: usize = 10;

/// Parameters for `describe_net`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct NetParams {
    /// Net name or alias, such as `clk` or `u_core/n123`.
    pub net: String,
    /// Maximum number of pins to list (default 100, at most 1000). Drivers are always listed.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `describe_instance`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct InstanceParams {
    /// Hierarchical instance path, such as `u_core/_123_`.
    pub instance: String,
}

/// Parameters for `find_nets`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FindNetsParams {
    /// Text to look for in the names and aliases (case-insensitive). Leave
    /// it empty for all nets.
    pub pattern: String,
    /// List the nets with the most pins first, instead of in netlist order.
    #[serde(default)]
    pub most_pins_first: bool,
    /// Maximum number of results (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `find_instances`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FindParams {
    /// Text to look for (case-insensitive) in the path or the cell name.
    pub pattern: String,
    /// Maximum number of results (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `trace_connection`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct TraceParams {
    /// Starting instance path.
    pub from: String,
    /// Destination instance path.
    pub to: String,
    /// Do not cross nets with more pins than this (default 50), to avoid
    /// trivial paths through power, ground or clock nets.
    #[serde(default)]
    pub max_fanout: Option<usize>,
}

/// Result of `netlist_summary`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NetlistSummary {
    /// Top module.
    pub top: String,
    /// Netlist files loaded (names only).
    pub files: Vec<String>,
    /// Cells or devices after flattening the hierarchy.
    pub instances: usize,
    /// Nets after joining names across the hierarchy.
    pub nets: usize,
    /// Pins of the top module (the first 50; `describe_net` tells whether
    /// any other net is one).
    pub ports: Vec<PortInfo>,
    /// Total number of top module pin bits.
    pub total_ports: usize,
    /// The most used cells, with counts.
    pub cell_usage: Vec<CellCount>,
    /// Constructs the reader skipped (for example behavioral code).
    pub warnings: usize,
    /// The first few skipped constructs.
    pub warning_examples: Vec<String>,
}

/// A top module pin.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PortInfo {
    /// Pin bit name.
    pub name: String,
    /// "input", "output", "inout" or "unknown".
    pub direction: String,
    /// The net behind it.
    pub net: String,
}

/// How often a cell is used.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CellCount {
    /// Cell (master) name.
    pub cell: String,
    /// Number of instances.
    pub count: usize,
}

/// One pin of one instance.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PinInfo {
    /// Instance path.
    pub instance: String,
    /// Cell (master) name.
    pub cell: String,
    /// Pin name.
    pub pin: String,
    /// "input", "output", "inout" or "unknown" (unknown when no cell definition was loaded).
    pub direction: String,
}

/// Result of `describe_net`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NetDescription {
    /// The net's main name (the one nearest the top).
    pub name: String,
    /// Other names of the same wire (capped at 1000).
    pub aliases: Vec<String>,
    /// Direction if the net is a top module pin.
    pub top_port: Option<String>,
    /// Total number of pins on the net.
    pub pin_count: usize,
    /// Pins that drive the net (output pins).
    pub drivers: Vec<PinInfo>,
    /// Pins on the net, up to the limit.
    pub pins: Vec<PinInfo>,
}

/// One pin of a described instance.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct InstancePin {
    /// Pin name.
    pub pin: String,
    /// "input", "output", "inout" or "unknown".
    pub direction: String,
    /// The net on this pin.
    pub net: String,
    /// How many pins that net has in total.
    pub net_pins: usize,
}

/// Result of `describe_instance`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct InstanceDescription {
    /// Instance path.
    pub instance: String,
    /// Cell (master) name.
    pub cell: String,
    /// Its pins.
    pub pins: Vec<InstancePin>,
}

/// One net in a search result.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NetMatch {
    /// Net name.
    pub name: String,
    /// Number of pins on it.
    pub pins: usize,
}

/// Result of `find_nets`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NetMatches {
    /// Total matches (more than listed if capped).
    pub total: usize,
    /// Matching nets.
    pub nets: Vec<NetMatch>,
}

/// One instance in a search result.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct InstanceMatch {
    /// Instance path.
    pub instance: String,
    /// Cell (master) name.
    pub cell: String,
}

/// Result of `find_instances`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct InstanceMatches {
    /// Total matches (more than listed if capped).
    pub total: usize,
    /// Matching instances.
    pub instances: Vec<InstanceMatch>,
}

/// One step of a trace.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TraceHop {
    /// The net crossed.
    pub net: String,
    /// How many pins that net has.
    pub net_pins: usize,
    /// The instance reached.
    pub instance: String,
    /// Its cell (master) name.
    pub cell: String,
}

/// Result of `trace_connection`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Trace {
    /// Whether a path was found.
    pub connected: bool,
    /// The hops from `from` to `to`, empty if not connected.
    pub hops: Vec<TraceHop>,
    /// The fanout limit that was applied.
    pub max_fanout: usize,
}

#[tool_router(router = netlist_router, vis = "pub(crate)")]
impl Server {
    pub(crate) fn design(&self) -> Result<&Design, ErrorData> {
        self.design.as_deref().ok_or_else(|| {
            ErrorData::invalid_params(
                "no netlist is loaded; start the server with a Verilog (.v) or SPICE (.sp, .spice, .cdl) file",
                None,
            )
        })
    }

    /// Summarize the loaded netlist design.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if no netlist is loaded.
    #[tool(
        description = "Summarize the loaded netlist: top module, number of cells and nets, top-level pins, the most used cells, and anything the reader skipped. Call this first for connectivity questions.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn netlist_summary(&self) -> Result<Json<NetlistSummary>, ErrorData> {
        let design = self.design()?;
        let g = &design.graph;
        let mut usage: HashMap<&str, usize> = HashMap::new();
        for leaf in g.instances() {
            *usage.entry(&leaf.master).or_default() += 1;
        }
        let mut cell_usage: Vec<CellCount> = usage
            .into_iter()
            .map(|(cell, count)| CellCount {
                cell: cell.to_owned(),
                count,
            })
            .collect();
        cell_usage.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.cell.cmp(&b.cell)));
        cell_usage.truncate(TOP_CELLS);
        Ok(Json(NetlistSummary {
            top: g.top().to_owned(),
            files: design.files.clone(),
            instances: g.instances().len(),
            nets: g.nets().len(),
            ports: g
                .ports()
                .iter()
                .take(TOP_PORTS)
                .map(|p| PortInfo {
                    name: p.name.clone(),
                    direction: p.direction.as_str().to_owned(),
                    net: g.net(p.net).name.to_string(),
                })
                .collect(),
            total_ports: g.ports().len(),
            cell_usage,
            warnings: design.warnings.len(),
            warning_examples: design
                .warnings
                .iter()
                .take(WARNING_EXAMPLES)
                .map(|w| format!("line {}: {}", w.line, w.message))
                .collect(),
        }))
    }

    /// List every pin on a net.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown net.
    #[tool(
        description = "Describe a net (wire): its names, whether it is a top-level pin, which pins drive it, and every cell pin on it.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn describe_net(
        &self,
        Parameters(p): Parameters<NetParams>,
    ) -> Result<Json<NetDescription>, ErrorData> {
        let g = &self.design()?.graph;
        let id = net_id(g, &p.net)?;
        let net = g.net(id);
        let info = |pin: &PinRef| pin_info(g, *pin);
        Ok(Json(NetDescription {
            name: net.name.to_string(),
            aliases: net
                .aliases
                .iter()
                .take(MAX_RESULTS)
                .map(ToString::to_string)
                .collect(),
            top_port: g
                .ports()
                .iter()
                .find(|port| port.net == id)
                .map(|port| port.direction.as_str().to_owned()),
            pin_count: net.pins.len(),
            drivers: net
                .pins
                .iter()
                .filter(|pin| g.pin(**pin).1.direction == Direction::Output)
                .take(MAX_RESULTS)
                .map(info)
                .collect(),
            pins: net.pins.iter().take(cap(p.limit)).map(info).collect(),
        }))
    }

    /// List an instance's pins and their nets.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown instance.
    #[tool(
        description = "Describe a cell instance: its cell type and, for each pin, the net connected and how many pins that net has.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn describe_instance(
        &self,
        Parameters(p): Parameters<InstanceParams>,
    ) -> Result<Json<InstanceDescription>, ErrorData> {
        let g = &self.design()?.graph;
        let leaf = g.instance(instance_id(g, &p.instance)?);
        Ok(Json(InstanceDescription {
            instance: leaf.path.to_string(),
            cell: leaf.master.to_string(),
            pins: leaf
                .pins
                .iter()
                .map(|pin| {
                    let net = g.net(pin.net);
                    InstancePin {
                        pin: pin.pin.to_string(),
                        direction: pin.direction.as_str().to_owned(),
                        net: net.name.to_string(),
                        net_pins: net.pins.len(),
                    }
                })
                .collect(),
        }))
    }

    /// Find nets by name.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if no netlist is loaded.
    #[tool(
        description = "Find nets whose name or alias contains the given text (case-insensitive), with their pin counts. Set most_pins_first to find the busiest nets.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn find_nets(
        &self,
        Parameters(p): Parameters<FindNetsParams>,
    ) -> Result<Json<NetMatches>, ErrorData> {
        let g = &self.design()?.graph;
        let needle = p.pattern.to_lowercase();
        let mut matches: Vec<_> = g
            .nets()
            .iter()
            .filter(|n| {
                std::iter::once(&n.name)
                    .chain(&n.aliases)
                    .any(|name| name.to_lowercase().contains(&needle))
            })
            .collect();
        if p.most_pins_first {
            matches.sort_by_key(|n| std::cmp::Reverse(n.pins.len()));
        }
        Ok(Json(NetMatches {
            total: matches.len(),
            nets: matches
                .iter()
                .take(cap(p.limit))
                .map(|n| NetMatch {
                    name: n.name.to_string(),
                    pins: n.pins.len(),
                })
                .collect(),
        }))
    }

    /// Find instances by path or cell name.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if no netlist is loaded.
    #[tool(
        description = "Find cell instances whose path or cell type contains the given text (case-insensitive).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn find_instances(
        &self,
        Parameters(p): Parameters<FindParams>,
    ) -> Result<Json<InstanceMatches>, ErrorData> {
        let g = &self.design()?.graph;
        let needle = p.pattern.to_lowercase();
        let matches: Vec<_> = g
            .instances()
            .iter()
            .filter(|l| {
                l.path.to_lowercase().contains(&needle) || l.master.to_lowercase().contains(&needle)
            })
            .collect();
        Ok(Json(InstanceMatches {
            total: matches.len(),
            instances: matches
                .iter()
                .take(cap(p.limit))
                .map(|l| InstanceMatch {
                    instance: l.path.to_string(),
                    cell: l.master.to_string(),
                })
                .collect(),
        }))
    }

    /// Find the shortest chain of nets linking two instances.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown instance.
    #[tool(
        description = "Find the shortest chain of nets and cells connecting two cell instances, ignoring nets with more than max_fanout pins (power, ground, clocks).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn trace_connection(
        &self,
        Parameters(p): Parameters<TraceParams>,
    ) -> Result<Json<Trace>, ErrorData> {
        let g = &self.design()?.graph;
        let from = instance_id(g, &p.from)?;
        let to = instance_id(g, &p.to)?;
        let max_fanout = p.max_fanout.unwrap_or(DEFAULT_MAX_FANOUT);
        let hops = g.trace(from, to, max_fanout);
        Ok(Json(Trace {
            connected: hops.is_some(),
            hops: hops
                .unwrap_or_default()
                .into_iter()
                .take(MAX_RESULTS)
                .map(|hop| {
                    let net = g.net(hop.net);
                    let leaf = g.instance(hop.instance);
                    TraceHop {
                        net: net.name.to_string(),
                        net_pins: net.pins.len(),
                        instance: leaf.path.to_string(),
                        cell: leaf.master.to_string(),
                    }
                })
                .collect(),
            max_fanout,
        }))
    }
}

fn net_id(g: &Connectivity, name: &str) -> Result<NetId, ErrorData> {
    g.net_id(name).ok_or_else(|| {
        ErrorData::invalid_params(
            format!("unknown net {name:?}; use find_nets to search by part of the name"),
            None,
        )
    })
}

pub(crate) fn instance_id(g: &Connectivity, path: &str) -> Result<InstId, ErrorData> {
    g.instance_id(path).ok_or_else(|| {
        ErrorData::invalid_params(
            format!("unknown instance {path:?}; use find_instances to search"),
            None,
        )
    })
}

fn pin_info(g: &Connectivity, pin: PinRef) -> PinInfo {
    let (leaf, pin) = g.pin(pin);
    PinInfo {
        instance: leaf.path.to_string(),
        cell: leaf.master.to_string(),
        pin: pin.pin.to_string(),
        direction: pin.direction.as_str().to_owned(),
    }
}
