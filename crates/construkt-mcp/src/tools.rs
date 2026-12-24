//! The MCP tools. Every tool is read-only and every list is capped.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Element, Units};
use construkt_index::{Geometry, Hit};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::{Deserialize, Serialize};

use rmcp::handler::server::router::tool::ToolRouter;

use construkt_xref::Stack;

use crate::search_tools::LinkCache;
use crate::{Design, Layout};

/// Hard cap on items returned by any tool, whatever the agent asks for.
pub(crate) const MAX_RESULTS: usize = 1000;
/// Items returned when the agent does not say.
const DEFAULT_RESULTS: usize = 100;

/// Matches counted before a search stops, so a query over a whole
/// full-chip design answers quickly instead of listing billions of shapes.
pub(crate) const MAX_SCANNED: usize = 100_000;

const INSTRUCTIONS: &str = "\
CONSTRUKT answers questions about chip designs using the original design \
files. Layout tools (list_layouts first) give exact geometry: coordinates \
are in user units, usually micrometers; layers are written LAYER/DATATYPE, \
e.g. \"68/20\"; every shape comes with an instance path such as \
TOP/INV#e1[3,1] (cell names from the top down, the reference element index \
and, for arrays, the column and row). Netlist tools (netlist_summary first) \
give connectivity: which cell pins share each net, which pins drive it, and \
how two cells are linked; instance paths there look like u_core/_123_. \
Similarity tools find look-alikes (similar_cells, similar_modules, \
similar_instances) and names you only half remember (fuzzy_find); their \
scores run from 0 to 1 and come with a per-aspect breakdown, but treat them \
as leads to confirm with the exact tools. If search_by_meaning is \
offered, it finds cells, modules and document passages from a plain-language \
description. With both a layout and a netlist loaded, \
compare_layout_netlist checks that they describe the same design and \
locate_net finds where a net is labeled in the layout. trace_metal follows a \
net from there through metal and vias, to every shape and cell pin on it. \
search_design combines likeness, location and wiring in one question. \
Cite paths, net names and coordinates in answers so engineers can verify \
them.";

/// The MCP server: a fixed set of layouts and an optional netlist design,
/// loaded at startup.
#[derive(Clone)]
pub struct Server {
    pub(crate) layouts: Arc<BTreeMap<String, Layout>>,
    pub(crate) design: Option<Arc<Design>>,
    pub(crate) stack: Option<Arc<Stack>>,
    pub(crate) links: Arc<LinkCache>,
    #[cfg(feature = "text-model")]
    pub(crate) meaning: Option<Arc<crate::meaning_tools::Meaning>>,
    tool_router: ToolRouter<Self>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("layouts", &self.layouts.keys().collect::<Vec<_>>())
            .field("design", &self.design.as_ref().map(|d| d.graph.top()))
            .finish_non_exhaustive()
    }
}

/// Parameters for `list_cells`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct ListCellsParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Only cells whose name contains this text (case-insensitive).
    #[serde(default)]
    pub name_contains: Option<String>,
    /// Maximum number of cells to return (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `describe_cell`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct DescribeCellParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Cell name.
    pub cell: String,
}

/// Parameters for `query_region`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct QueryRegionParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Left edge, in user units (usually micrometers).
    pub x0: f64,
    /// Bottom edge, in user units.
    pub y0: f64,
    /// Right edge, in user units. Use the same value as x0 to query a point.
    pub x1: f64,
    /// Top edge, in user units.
    pub y1: f64,
    /// Only these layers, written "LAYER/DATATYPE" such as "68/20". Omit for all layers.
    #[serde(default)]
    pub layers: Option<Vec<String>>,
    /// Maximum number of shapes to return (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `find_labels`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FindLabelsParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Text to look for inside labels (case-insensitive), such as a pin or net name.
    pub text: String,
    /// Match the whole label exactly (case-sensitive) instead of a substring.
    #[serde(default)]
    pub exact: bool,
    /// Maximum number of labels to return (default 100, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// A loaded design.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LayoutSummary {
    /// Name to pass to the other tools.
    pub name: String,
    /// File name (without directories).
    pub file: String,
    /// Top cell that was indexed.
    pub top_cell: String,
    /// Size of one database unit in meters.
    pub meters_per_db_unit: f64,
    /// Size of one database unit in user units.
    pub user_units_per_db_unit: f64,
    /// Number of cells in the library.
    pub cells: usize,
    /// Number of geometric shapes (polygons and wires), counting every copy, not counting labels.
    pub shapes: u64,
    /// Number of text labels, counting every copy.
    pub labels: u64,
    /// Bounding box of the whole design in user units: [x0, y0, x1, y1].
    pub bounds: Option<[f64; 4]>,
    /// Item count per layer, counting every copy (shapes and labels).
    pub layers: Vec<LayerCount>,
}

/// Items on one layer.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LayerCount {
    /// "LAYER/DATATYPE".
    pub layer: String,
    /// Number of shapes.
    pub shapes: u64,
}

/// Result of `list_layouts`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LayoutList {
    /// Loaded designs.
    pub layouts: Vec<LayoutSummary>,
}

/// One cell in a listing.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CellSummary {
    /// Cell name.
    pub name: String,
    /// Number of elements defined directly in the cell.
    pub elements: usize,
    /// Number of references to other cells.
    pub references: usize,
}

/// Result of `list_cells`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CellList {
    /// Total matching cells, which may exceed the number returned.
    pub total: usize,
    /// The cells.
    pub cells: Vec<CellSummary>,
}

/// Result of `describe_cell`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CellDescription {
    /// Cell name.
    pub name: String,
    /// Element counts by kind.
    pub polygons: usize,
    /// Wires (GDSII paths).
    pub wires: usize,
    /// Boxes.
    pub boxes: usize,
    /// Text labels, often pin names.
    pub labels: Vec<String>,
    /// Shapes per layer, defined directly in this cell.
    pub layers: Vec<LayerCount>,
    /// Cells this cell places, with how many times (arrays count every copy).
    pub uses: Vec<CellUse>,
    /// Cells that place this cell.
    pub used_by: Vec<String>,
}

/// One child cell.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CellUse {
    /// Child cell name.
    pub cell: String,
    /// Number of copies placed.
    pub copies: usize,
}

/// One shape found by a query.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ShapeHit {
    /// "LAYER/DATATYPE".
    pub layer: String,
    /// "polygon", "wire" or "label".
    pub kind: String,
    /// Bounding box in user units: [x0, y0, x1, y1].
    pub bbox: [f64; 4],
    /// Wire width in user units, for wires.
    pub width: Option<f64>,
    /// Label text, for labels.
    pub text: Option<String>,
    /// Cell that defines the shape.
    pub cell: String,
    /// Path from the top cell to this copy of the shape.
    pub instance_path: String,
}

/// Result of `query_region` and `find_labels`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ShapeList {
    /// Total matches, which may exceed the number returned.
    pub total: usize,
    /// `false` if counting stopped at 100,000 matches: `total` is then a
    /// lower bound. Narrow the region or the layers to see everything.
    pub complete: bool,
    /// The shapes.
    pub shapes: Vec<ShapeHit>,
}

impl Server {
    pub(crate) fn new(
        layouts: Arc<BTreeMap<String, Layout>>,
        design: Option<Arc<Design>>,
        stack: Option<Stack>,
    ) -> Self {
        Self {
            layouts,
            design,
            stack: stack.map(Arc::new),
            links: Arc::default(),
            #[cfg(feature = "text-model")]
            meaning: None,
            tool_router: Self::layout_router()
                + Self::netlist_router()
                + Self::similarity_router()
                + Self::xref_router()
                + Self::search_router(),
        }
    }

    /// Adds the text model and its `search_by_meaning` tool.
    #[cfg(feature = "text-model")]
    pub(crate) fn with_meaning(mut self, meaning: crate::meaning_tools::Meaning) -> Self {
        self.meaning = Some(Arc::new(meaning));
        self.tool_router += Self::meaning_router();
        self
    }
}

#[tool_router(router = layout_router)]
impl Server {
    pub(crate) fn layout(&self, name: &str) -> Result<&Layout, ErrorData> {
        self.layouts.get(name).ok_or_else(|| {
            let known: Vec<&str> = self.layouts.keys().map(String::as_str).collect();
            ErrorData::invalid_params(
                format!(
                    "unknown layout {name:?}; loaded layouts: {}",
                    known.join(", ")
                ),
                None,
            )
        })
    }

    /// List the loaded layouts with their top cell, units, size and layers.
    #[tool(
        description = "List the chip layouts loaded in this server, with top cell, units, bounds, shape and label counts, and items per layer. Call this first.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    #[must_use]
    pub fn list_layouts(&self) -> Json<LayoutList> {
        let layouts = self
            .layouts
            .iter()
            .map(|(name, layout)| {
                let units = layout.library.units;
                let labels = layout.index.label_count();
                LayoutSummary {
                    name: name.clone(),
                    file: layout
                        .path
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    top_cell: layout.index.top().to_owned(),
                    meters_per_db_unit: units.meters_per_db_unit,
                    user_units_per_db_unit: units.user_units_per_db_unit,
                    cells: layout.library.cells.len(),
                    shapes: layout.index.len() - labels,
                    labels,
                    bounds: layout.index.bounds().map(|r| to_user_rect(&r, units)),
                    layers: layout
                        .index
                        .layers()
                        .map(|(layer, shapes)| LayerCount {
                            layer: layer_name(layer),
                            shapes,
                        })
                        .collect(),
                }
            })
            .collect();
        Json(LayoutList { layouts })
    }

    /// List the cells of a layout.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout.
    #[tool(
        description = "List the cells (reusable blocks) in a layout, optionally filtered by name.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn list_cells(
        &self,
        Parameters(p): Parameters<ListCellsParams>,
    ) -> Result<Json<CellList>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let needle = p.name_contains.as_deref().map(str::to_lowercase);
        let matching: Vec<_> = layout
            .library
            .cells
            .iter()
            .filter(|c| {
                needle
                    .as_deref()
                    .is_none_or(|n| c.name.to_lowercase().contains(n))
            })
            .collect();
        let cells = matching
            .iter()
            .take(cap(p.limit))
            .map(|c| CellSummary {
                name: c.name.clone(),
                elements: c.elements.len(),
                references: c
                    .elements
                    .iter()
                    .filter(|e| e.referenced_cell().is_some())
                    .count(),
            })
            .collect();
        Ok(Json(CellList {
            total: matching.len(),
            cells,
        }))
    }

    /// Describe one cell.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout or cell.
    #[tool(
        description = "Describe one cell: its shapes per layer, its labels (often pin names), which cells it places and which cells place it.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn describe_cell(
        &self,
        Parameters(p): Parameters<DescribeCellParams>,
    ) -> Result<Json<CellDescription>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let cell = layout.library.cell(&p.cell).ok_or_else(|| {
            ErrorData::invalid_params(
                format!("no cell named {:?} in layout {:?}", p.cell, p.layout),
                None,
            )
        })?;

        let mut description = CellDescription {
            name: cell.name.clone(),
            polygons: 0,
            wires: 0,
            boxes: 0,
            labels: Vec::new(),
            layers: Vec::new(),
            uses: Vec::new(),
            used_by: Vec::new(),
        };
        let mut layers: BTreeMap<Layer, u64> = BTreeMap::new();
        let mut uses: BTreeMap<&str, usize> = BTreeMap::new();
        for element in &cell.elements {
            match element {
                Element::Boundary(_) => description.polygons += 1,
                Element::Path(_) => description.wires += 1,
                Element::Box(_) => description.boxes += 1,
                Element::Text(t) => {
                    if description.labels.len() < MAX_RESULTS {
                        description.labels.push(t.text.clone());
                    }
                }
                Element::Ref(r) => *uses.entry(&r.cell).or_default() += 1,
                Element::Array(a) => {
                    *uses.entry(&a.cell).or_default() +=
                        usize::from(a.columns) * usize::from(a.rows);
                }
            }
            if let Some(layer) = element.layer() {
                *layers.entry(layer).or_default() += 1;
            }
        }
        description.layers = layers
            .into_iter()
            .map(|(layer, shapes)| LayerCount {
                layer: layer_name(layer),
                shapes,
            })
            .collect();
        description.uses = uses
            .into_iter()
            .map(|(cell, copies)| CellUse {
                cell: cell.to_owned(),
                copies,
            })
            .collect();
        description.used_by = layout
            .library
            .cells
            .iter()
            .filter(|parent| {
                parent
                    .elements
                    .iter()
                    .any(|e| e.referenced_cell() == Some(cell.name.as_str()))
            })
            .map(|parent| parent.name.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .take(MAX_RESULTS)
            .collect();
        Ok(Json(description))
    }

    /// Find shapes in a region.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout, a non-finite coordinate or a malformed layer.
    #[tool(
        description = "Find the shapes that touch a rectangular region (or a point, when x0==x1 and y0==y1), optionally on specific layers. Results use exact geometry and include each shape's cell and instance path.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn query_region(
        &self,
        Parameters(p): Parameters<QueryRegionParams>,
    ) -> Result<Json<ShapeList>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let units = layout.library.units;
        let coords = [p.x0, p.y0, p.x1, p.y1];
        if coords.iter().any(|v| !v.is_finite()) {
            return Err(ErrorData::invalid_params(
                "region coordinates must be finite numbers",
                None,
            ));
        }
        let layers = p
            .layers
            .as_deref()
            .map(|names| {
                names
                    .iter()
                    .map(|n| parse_layer(n))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        let region = to_db_rect([p.x0, p.y0, p.x1, p.y1], units);
        let mut hits = Vec::new();
        let complete = layout.index.query_each(region, layers.as_deref(), |hit| {
            hits.push(hit);
            if hits.len() < MAX_SCANNED {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        });
        hits.sort_by_key(|h| (h.shape.layer, h.shape.bbox.min().x, h.shape.bbox.min().y));
        Ok(Json(ShapeList {
            total: hits.len(),
            complete,
            shapes: hits
                .iter()
                .take(cap(p.limit))
                .map(|h| shape_hit(layout, h, units))
                .collect(),
        }))
    }

    /// Find labels by text.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout.
    #[tool(
        description = "Find text labels (usually pin or net names) containing the given text (or exactly equal to it with exact=true), with their position and instance path.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn find_labels(
        &self,
        Parameters(p): Parameters<FindLabelsParams>,
    ) -> Result<Json<ShapeList>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let units = layout.library.units;
        let needle = p.text.to_lowercase();
        let mut matches: Vec<Hit<'_>> = Vec::new();
        let mut complete = true;
        layout.index.find_labels(
            |text| {
                if p.exact {
                    text == p.text
                } else {
                    text.to_lowercase().contains(&needle)
                }
            },
            |hit| {
                matches.push(hit);
                complete = matches.len() < MAX_SCANNED;
                if complete {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
        );
        Ok(Json(ShapeList {
            total: matches.len(),
            complete,
            shapes: matches
                .iter()
                .take(cap(p.limit))
                .map(|h| shape_hit(layout, h, units))
                .collect(),
        }))
    }
}

// The macro generates `async` trait methods that complete immediately.
#[allow(clippy::unused_async_trait_impl)]
#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("construkt", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

pub(crate) fn cap(limit: Option<usize>) -> usize {
    limit.unwrap_or(DEFAULT_RESULTS).min(MAX_RESULTS)
}

fn layer_name(layer: Layer) -> String {
    format!("{}/{}", layer.layer, layer.datatype)
}

pub(crate) fn parse_layer(s: &str) -> Result<Layer, ErrorData> {
    let invalid = || {
        ErrorData::invalid_params(
            format!("invalid layer {s:?}; expected LAYER/DATATYPE such as \"68/20\""),
            None,
        )
    };
    let (layer, datatype) = s.split_once('/').unwrap_or((s, "0"));
    Ok(Layer {
        layer: layer.trim().parse().map_err(|_| invalid())?,
        datatype: datatype.trim().parse().map_err(|_| invalid())?,
    })
}

/// User units to database units. Values beyond the i64 range saturate, which
/// simply makes the region cover everything in that direction.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn to_db(value: f64, units: Units) -> i64 {
    (value / units.user_units_per_db_unit).round() as i64
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn to_user(value: i64, units: Units) -> f64 {
    // Round to the database grid so JSON shows 1.38, not 1.3800000000000001.
    let step = units.user_units_per_db_unit;
    let decimals = if step > 0.0 && step < 1.0 {
        (-step.log10()).ceil().min(12.0)
    } else {
        0.0
    };
    let scale = 10f64.powf(decimals);
    (value as f64 * step * scale).round() / scale
}

pub(crate) fn to_db_rect([x0, y0, x1, y1]: [f64; 4], units: Units) -> Rect {
    Rect::new(
        Point::new(to_db(x0, units), to_db(y0, units)),
        Point::new(to_db(x1, units), to_db(y1, units)),
    )
}

pub(crate) fn to_user_rect(r: &Rect, units: Units) -> [f64; 4] {
    [
        to_user(r.min().x, units),
        to_user(r.min().y, units),
        to_user(r.max().x, units),
        to_user(r.max().y, units),
    ]
}

pub(crate) fn shape_hit(layout: &Layout, hit: &Hit<'_>, units: Units) -> ShapeHit {
    let (kind, width, text) = match &hit.shape.geometry {
        Geometry::Polygon(_) => ("polygon", None, None),
        Geometry::Wire { width, .. } => ("wire", Some(to_user(*width, units)), None),
        Geometry::Label { text, .. } => ("label", None, Some(text.clone())),
    };
    ShapeHit {
        layer: layer_name(hit.shape.layer),
        kind: kind.to_owned(),
        bbox: to_user_rect(&hit.shape.bbox, units),
        width,
        text,
        cell: hit.cell.to_owned(),
        instance_path: layout.index.instance_path(&hit.placement),
    }
}
