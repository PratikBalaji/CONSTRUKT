//! The hybrid search tool: likeness, location and wiring in one question.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use construkt_search::{search, Found, Like, Query, SearchLimits};
use construkt_xref::{Links, Stack};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::netlist_tools::DEFAULT_MAX_FANOUT;
use crate::similarity_tools::{limit, round, AspectScore};
use crate::tools::{to_db_rect, to_user_rect, Server};
use crate::Layout;

/// Which placed cell is which netlist instance, worked out the first time a
/// search needs it. The key is the layout and the layer stack that was asked for.
pub(crate) type LinkCache = Mutex<HashMap<(String, Option<String>), Arc<Links>>>;

/// Parameters for `search_design`. Give at least one of a likeness
/// (`like_cell`, `like_instance` or `name`), a region or a net.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct SearchDesignParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// Rank by likeness to this layout cell: layers, shape counts, pin names.
    #[serde(default)]
    pub like_cell: Option<String>,
    /// Rank by likeness to this netlist instance: cell function, neighbors,
    /// pins. Needs a netlist and a layer stack.
    #[serde(default)]
    pub like_instance: Option<String>,
    /// Rank by resemblance of the cell type or instance name to this text.
    #[serde(default)]
    pub name: Option<String>,
    /// Only cells touching this box, in user units (usually micrometers):
    /// [x0, y0, x1, y1].
    #[serde(default)]
    pub region: Option<[f64; 4]>,
    /// Only cells with a pin on this net. Needs a layer stack.
    #[serde(default)]
    pub net: Option<String>,
    /// Which layers connect, by process name: `sky130`. Leave it out if the
    /// server was started with a layer stack.
    #[serde(default)]
    pub stack: Option<String>,
    /// Maximum number of cells to list (default 10, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Result of `search_design`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SearchResult {
    /// Number of placed cells that fit every condition, listed or not.
    pub total: usize,
    /// `false` if the search stopped early, after 5 million cells or on a
    /// net too large to follow completely. More cells may then fit; ask
    /// about a smaller region.
    pub complete: bool,
    /// The cells, best match first.
    pub cells: Vec<FoundCell>,
}

/// One placed cell.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FoundCell {
    /// Cell type.
    pub cell: String,
    /// Path of this copy in the layout.
    pub instance_path: String,
    /// The same cell's path in the netlist, if it could be told.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub netlist_instance: Option<String>,
    /// Box around the cell in user units: [x0, y0, x1, y1].
    pub bbox: [f64; 4],
    /// Its pins on the net that was asked for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pins_on_net: Vec<String>,
    /// Likeness from 0 to 1, if one was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<f32>,
    /// Likeness per aspect, to explain the score.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aspects: Vec<AspectScore>,
}

impl Server {
    /// Which placed cell is which netlist instance, if there is a netlist
    /// and a layer stack to tell. Worked out once.
    pub(crate) fn links(
        &self,
        layout_name: &str,
        layout: &Layout,
        stack: Option<&Stack>,
        stack_name: Option<&str>,
    ) -> Option<Arc<Links>> {
        let graph = &self.design.as_deref()?.graph;
        let stack = stack?;
        let key = (layout_name.to_owned(), stack_name.map(str::to_owned));
        // A panic elsewhere cannot leave a half-made entry behind.
        let mut cache = self.links.lock().unwrap_or_else(PoisonError::into_inner);
        let links = cache
            .entry(key)
            .or_insert_with(|| Arc::new(Links::build(&layout.index, graph, stack)));
        Some(Arc::clone(links))
    }

    /// What there is to search in `layout`, handed to `ask`.
    pub(crate) fn with_design<T>(
        &self,
        layout_name: &str,
        layout: &Layout,
        stack: Option<&Stack>,
        stack_name: Option<&str>,
        ask: impl FnOnce(&construkt_search::Design<'_>) -> T,
    ) -> T {
        let links = self.links(layout_name, layout, stack, stack_name);
        ask(&construkt_search::Design {
            index: &layout.index,
            fingerprints: &layout.fingerprints,
            stack,
            graph: self.design.as_deref().map(|d| &d.graph),
            links: links.as_deref(),
        })
    }
}

#[tool_router(router = search_router, vis = "pub(crate)")]
impl Server {
    /// Find placed cells by likeness, location and wiring together.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if no condition is given, if
    /// something it names is unknown, or if it needs a netlist or a layer
    /// stack that is not there.
    #[tool(
        description = "Find placed cells by likeness, location and wiring in one question, such as \"cells like nand2_1, in this area, on net reset\". Region and net are exact conditions: every result satisfies them. Likeness (like_cell, like_instance or name; at most one) only ranks. Each result has its position and, when a netlist is loaded, its netlist instance name.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn search_design(
        &self,
        Parameters(p): Parameters<SearchDesignParams>,
    ) -> Result<Json<SearchResult>, ErrorData> {
        let invalid = |message: String| ErrorData::invalid_params(message, None);
        let layout = self.layout(&p.layout)?;
        // Only some questions need the layer stack; the others still use it
        // to name netlist instances if there is one.
        let needs_stack = p.net.is_some() || p.like_instance.is_some() || p.stack.is_some();
        let stack = match self.stack(p.stack.as_deref()) {
            Ok(stack) => Some(stack),
            Err(e) if needs_stack => return Err(e),
            Err(_) => None,
        };
        let like = match (p.like_cell, p.like_instance, p.name) {
            (None, None, None) => None,
            (Some(cell), None, None) => Some(Like::Cell(cell)),
            (None, Some(path), None) => Some(Like::Instance {
                path,
                max_fanout: DEFAULT_MAX_FANOUT,
            }),
            (None, None, Some(text)) => Some(Like::Name(text)),
            _ => {
                return Err(invalid(
                    "give only one of like_cell, like_instance and name".to_owned(),
                ))
            }
        };
        let units = layout.library.units;
        let query = Query {
            like,
            region: p.region.map(|r| to_db_rect(r, units)),
            net: p.net,
        };
        self.with_design(
            &p.layout,
            layout,
            stack.as_ref(),
            p.stack.as_deref(),
            |design| {
                let results = search(design, &query, SearchLimits::results(limit(p.limit)))
                    .map_err(|e| invalid(format!("{e}; fuzzy_find can look up names")))?;
                let describe = |found: &Found<'_>| FoundCell {
                    cell: found.placed.cell.to_owned(),
                    instance_path: layout.index.instance_path(&found.placed.placement),
                    netlist_instance: design
                        .graph
                        .zip(found.instance)
                        .map(|(graph, id)| graph.instance(id).path.to_string()),
                    bbox: to_user_rect(&found.placed.bbox, units),
                    pins_on_net: found.pins_on_net.clone(),
                    score: found.likeness.as_ref().map(|c| round(c.score)),
                    aspects: found
                        .likeness
                        .iter()
                        .flat_map(|c| &c.blocks)
                        .map(|(aspect, score)| AspectScore {
                            aspect: (*aspect).to_owned(),
                            score: round(*score),
                        })
                        .collect(),
                };
                Ok(Json(SearchResult {
                    total: results.total,
                    complete: results.complete,
                    cells: results.found.iter().map(describe).collect(),
                }))
            },
        )
    }
}
