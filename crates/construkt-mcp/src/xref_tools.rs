//! The cross-reference tools: how the layout and the netlist line up.

use std::collections::BTreeMap;

use construkt_core::Point;
use construkt_xref::{trace, trace_labeled, trace_net, NetTrace, Stack, Start, Trace, TraceLimits};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::tools::{
    cap, parse_layer, shape_hit, to_db, to_user_rect, Server, ShapeHit, MAX_SCANNED,
};
use crate::Layout;

/// Parameters for `compare_layout_netlist`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct CompareParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Maximum number of cell types to list (default 100, at most 1000).
    /// Disagreements are listed first.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `locate_net`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct LocateNetParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Net name or alias from the netlist, such as `wb_clk_i` or `la_data_out[5]`.
    pub net: String,
    /// Maximum number of labels to return (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// One cell type, counted on both sides.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CellCountRow {
    /// Cell name (as the netlist spells it, or the layout for layout-only cells).
    pub cell: String,
    /// The layout cell's name when only its case differs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout_cell: Option<String>,
    /// Instances in the flattened netlist.
    pub in_netlist: u64,
    /// Copies in the layout, counting every level of nesting.
    pub in_layout: u64,
    /// Same non-zero count on both sides.
    pub agrees: bool,
}

/// Result of `compare_layout_netlist`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CompareResult {
    /// Cell types the netlist uses.
    pub netlist_cell_types: usize,
    /// Of those, how many have the same count in the layout.
    pub agreeing: usize,
    /// Cell types with different counts.
    pub different_counts: usize,
    /// Cell types the netlist uses that the layout lacks.
    pub netlist_only: usize,
    /// Layout leaf cells the netlist never uses (often filler or tap cells).
    pub layout_only: usize,
    /// Text labels in the layout's top cell.
    pub top_labels: u64,
    /// Of those, labels whose text is a netlist net name or alias.
    pub labels_naming_nets: u64,
    /// A few top labels that name no net.
    pub unmatched_label_examples: Vec<String>,
    /// Per cell type, disagreements first.
    pub cells: Vec<CellCountRow>,
}

/// Result of `locate_net`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LocateNetResult {
    /// The net's main name.
    pub net: String,
    /// Cell pins on the net, from the netlist.
    pub pins: usize,
    /// `top cell` if the labels came from the top cell, `anywhere` if none
    /// were there and labels inside cells were used instead.
    pub scope: String,
    /// Number of labels found.
    pub total: usize,
    /// `false` if the search stopped early (at 100,000 labels) and `total`
    /// is a lower bound.
    pub complete: bool,
    /// The labels, with position and instance path.
    pub labels: Vec<ShapeHit>,
}

/// Parameters for `trace_metal`. Give either `net`, or `x`, `y` and `layer`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct TraceMetalParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Follow the net that a label in the layout's top cell names. With a
    /// netlist loaded, any alias of the net works too.
    #[serde(default)]
    pub net: Option<String>,
    /// Or follow whatever is at this point: x in user units (usually micrometers).
    #[serde(default)]
    pub x: Option<f64>,
    /// The point's y, in user units.
    #[serde(default)]
    pub y: Option<f64>,
    /// The metal or via layer the point is on, such as "68/20".
    #[serde(default)]
    pub layer: Option<String>,
    /// Which layers connect, by process name: `sky130`. Leave it out if the
    /// server was started with a layer stack.
    #[serde(default)]
    pub stack: Option<String>,
    /// Maximum number of shapes and of pins to list (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Result of `trace_metal`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TraceMetalResult {
    /// `false` if the trace stopped early (at 100,000 shapes), as it does on
    /// power nets of large chips: totals are then lower bounds.
    pub complete: bool,
    /// Number of connected metal and via shapes.
    pub total_shapes: usize,
    /// Shapes per metal and via.
    pub per_layer: Vec<TracedLayer>,
    /// Box around all of them, in user units: [x0, y0, x1, y1].
    pub bounds: Option<[f64; 4]>,
    /// Names that labels in the top cell give this metal.
    pub names: Vec<String>,
    /// Number of separate pieces the net's labels sit on. More than one
    /// means the metal does not join them all.
    pub pieces: usize,
    /// Number of cell pins reached.
    pub total_pins: usize,
    /// The cell pins reached, found from the pin labels inside cells.
    pub pins: Vec<TracedPin>,
    /// Comparison with the netlist. Only when `net` was given, a netlist
    /// is loaded, and the trace is complete.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub netlist_check: Option<NetlistCheck>,
    /// The shapes, nearest to the start first.
    pub shapes: Vec<ShapeHit>,
}

/// Traced shapes on one metal or via.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TracedLayer {
    /// Its name in the layer stack, such as `met1`.
    pub name: String,
    /// Number of shapes.
    pub shapes: usize,
}

/// A pin of a placed cell.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TracedPin {
    /// Cell type.
    pub cell: String,
    /// Pin name.
    pub pin: String,
    /// Path from the top cell to this copy of the cell.
    pub instance_path: String,
}

/// The traced pins against the netlist's. Layouts do not record netlist
/// instance names, so pins are counted by cell type and pin name.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NetlistCheck {
    /// Every pin has a counterpart on the other side.
    pub agrees: bool,
    /// Number of pins with a counterpart.
    pub matched: usize,
    /// Pins the netlist puts on this net that the metal does not reach.
    pub only_in_netlist: Vec<PinCountRow>,
    /// Pins the metal reaches that the netlist does not put on this net.
    pub only_in_layout: Vec<PinCountRow>,
    /// Other nets labeled on the same metal: a possible short circuit.
    pub also_named: Vec<String>,
}

/// A number of equal pins.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PinCountRow {
    /// Cell type.
    pub cell: String,
    /// Pin name.
    pub pin: String,
    /// How many.
    pub count: usize,
}

impl Server {
    /// The layer stack to use: the built-in one asked for, or the server's.
    pub(crate) fn stack(&self, name: Option<&str>) -> Result<Stack, ErrorData> {
        let known = Stack::built_in_names().collect::<Vec<_>>().join(", ");
        match (name, &self.stack) {
            // Names only: an agent cannot make the server open a file.
            (Some(name), _) => Stack::built_in(name)
                .ok_or_else(|| format!("no built-in layer stack {name:?}; there is: {known}")),
            (None, Some(stack)) => Ok(Stack::clone(stack)),
            (None, None) => Err(format!(
                "the server was started without a layer stack (--stack); if the layout is in one of these processes, pass it as stack: {known}"
            )),
        }
        .map_err(|message| ErrorData::invalid_params(message, None))
    }
}

/// The part of a trace's report that needs no netlist.
fn describe_trace(
    layout: &Layout,
    stack: &Stack,
    found: &Trace<'_>,
    limit: usize,
) -> TraceMetalResult {
    let units = layout.library.units;
    let mut per_part: BTreeMap<usize, usize> = BTreeMap::new();
    for s in &found.shapes {
        *per_part.entry(s.part).or_default() += 1;
    }
    let pins = found.pins();
    TraceMetalResult {
        complete: found.complete,
        total_shapes: found.shapes.len(),
        per_layer: per_part
            .into_iter()
            .map(|(part, shapes)| TracedLayer {
                name: stack.parts()[part].name().to_owned(),
                shapes,
            })
            .collect(),
        bounds: found.bounds().map(|b| to_user_rect(&b, units)),
        names: found.names().into_iter().map(str::to_owned).collect(),
        pieces: found.pieces,
        total_pins: pins.len(),
        pins: pins
            .into_iter()
            .take(limit)
            .map(|p| TracedPin {
                cell: p.cell.to_owned(),
                instance_path: layout.index.instance_path(&p.placement),
                pin: p.pin,
            })
            .collect(),
        netlist_check: None,
        shapes: found
            .shapes
            .iter()
            .take(limit)
            .map(|s| shape_hit(layout, &s.hit, units))
            .collect(),
    }
}

fn netlist_check(design: &crate::Design, found: &NetTrace<'_>, limit: usize) -> NetlistCheck {
    let rows = |list: &[construkt_xref::PinCount]| {
        list.iter()
            .take(limit)
            .map(|p| PinCountRow {
                cell: p.cell.clone(),
                pin: p.pin.clone(),
                count: p.count,
            })
            .collect()
    };
    NetlistCheck {
        agrees: found.pins.agrees(),
        matched: found.pins.matched,
        only_in_netlist: rows(&found.pins.only_in_netlist),
        only_in_layout: rows(&found.pins.only_in_layout),
        also_named: found
            .also_named
            .iter()
            .take(limit)
            .map(|&n| design.graph.net(n).name.to_string())
            .collect(),
    }
}

#[tool_router(router = xref_router, vis = "pub(crate)")]
impl Server {
    /// Compare a layout with the netlist.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout or when no
    /// netlist is loaded.
    #[tool(
        description = "Check a layout against the loaded netlist: for every cell type, count instances in the netlist and copies in the layout (a quick layout-versus-netlist count check), and count how many top-cell labels name netlist nets. Disagreements are listed first.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn compare_layout_netlist(
        &self,
        Parameters(p): Parameters<CompareParams>,
    ) -> Result<Json<CompareResult>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let design = self.design()?;
        let report = construkt_xref::compare(&layout.library, &layout.index, &design.graph);
        let netlist_cell_types = report.cells.iter().filter(|c| c.in_netlist > 0).count();
        Ok(Json(CompareResult {
            netlist_cell_types,
            agreeing: report.agreeing(),
            different_counts: report.different_counts().count(),
            netlist_only: report.netlist_only().count(),
            layout_only: report.layout_only().count(),
            top_labels: report.labels.top_labels,
            labels_naming_nets: report.labels.naming_a_net,
            unmatched_label_examples: report.labels.unmatched_examples.clone(),
            cells: report
                .cells
                .iter()
                .take(cap(p.limit))
                .map(|c| CellCountRow {
                    cell: c.name.clone(),
                    layout_cell: c.layout_name.clone(),
                    in_netlist: c.in_netlist,
                    in_layout: c.in_layout,
                    agrees: c.agrees(),
                })
                .collect(),
        }))
    }

    /// Find where a netlist net is labeled in a layout.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout or net, or
    /// when no netlist is loaded.
    #[tool(
        description = "Find where a netlist net sits in a layout: the text labels that carry its name (or an alias), with exact positions. Looks in the top cell first, where chip pins are labeled; if none are there, looks inside cells.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn locate_net(
        &self,
        Parameters(p): Parameters<LocateNetParams>,
    ) -> Result<Json<LocateNetResult>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let design = self.design()?;
        let g = &design.graph;
        let id = g.net_id(&p.net).ok_or_else(|| {
            ErrorData::invalid_params(format!("no net named {:?}; try find_nets", p.net), None)
        })?;
        let mut found = construkt_xref::net_labels(&layout.index, g, id, true, MAX_SCANNED);
        let mut scope = "top cell";
        if found.hits.is_empty() {
            found = construkt_xref::net_labels(&layout.index, g, id, false, MAX_SCANNED);
            scope = "anywhere";
        }
        let hits = found.hits;
        let units = layout.library.units;
        let net = g.net(id);
        Ok(Json(LocateNetResult {
            net: net.name.to_string(),
            pins: net.pins.len(),
            scope: scope.to_owned(),
            total: hits.len(),
            complete: found.complete,
            labels: hits
                .iter()
                .take(cap(p.limit))
                .map(|h| shape_hit(layout, h, units))
                .collect(),
        }))
    }

    /// Follow a net through metal and vias.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout, net,
    /// layer or layer stack, or if there is no metal at the start.
    #[tool(
        description = "Follow a net through the layout's metal: every connected shape across layers and vias, and every cell pin it reaches, with exact positions. Start from a net name (labeled in the top cell) or from a point (x, y, layer). With a netlist loaded, also checks that the pins reached are the ones the netlist lists, which reveals open and short circuits.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn trace_metal(
        &self,
        Parameters(p): Parameters<TraceMetalParams>,
    ) -> Result<Json<TraceMetalResult>, ErrorData> {
        let invalid = |message: String| ErrorData::invalid_params(message, None);
        let layout = self.layout(&p.layout)?;
        let stack = self.stack(p.stack.as_deref())?;
        let limits = TraceLimits::default();
        let limit = cap(p.limit);
        let index = &layout.index;
        match (&p.net, p.x, p.y, &p.layer) {
            (Some(name), None, None, None) => {
                let Some(design) = &self.design else {
                    let found = trace_labeled(index, &stack, &[name], limits)
                        .map_err(|e| invalid(e.to_string()))?;
                    return Ok(Json(describe_trace(layout, &stack, &found, limit)));
                };
                let net = design
                    .graph
                    .net_id(name)
                    .ok_or_else(|| invalid(format!("no net named {name:?}; try find_nets")))?;
                let found = trace_net(index, &design.graph, net, &stack, limits)
                    .map_err(|e| invalid(e.to_string()))?;
                let mut result = describe_trace(layout, &stack, &found.trace, limit);
                if found.trace.complete {
                    result.netlist_check = Some(netlist_check(design, &found, limit));
                }
                Ok(Json(result))
            }
            (None, Some(x), Some(y), Some(layer_name)) => {
                let layer = parse_layer(layer_name)?;
                if stack.part_on(layer).or(stack.labeled_by(layer)).is_none() {
                    return Err(invalid(format!(
                        "layer {layer_name} is not a metal or via in the layer stack"
                    )));
                }
                let units = layout.library.units;
                let point = Point::new(to_db(x, units), to_db(y, units));
                let found = trace(index, &stack, &[Start { point, layer }], limits);
                if found.shapes.is_empty() {
                    return Err(invalid(format!("no shape on {layer_name} at ({x}, {y})")));
                }
                Ok(Json(describe_trace(layout, &stack, &found, limit)))
            }
            _ => Err(invalid(
                "give either net, or all of x, y and layer".to_owned(),
            )),
        }
    }
}
