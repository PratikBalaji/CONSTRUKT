//! The cross-reference tools: how the layout and the netlist line up.

use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::tools::{cap, shape_hit, Server, ShapeHit, MAX_SCANNED};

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
}
