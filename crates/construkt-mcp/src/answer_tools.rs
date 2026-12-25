//! The question tool: facts from every source, each with its citation.

use construkt_answer::{answer, Design, Question};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::netlist_tools::DEFAULT_MAX_FANOUT;
use crate::tools::{layer_name, parse_layer, to_db_rect, Server, MAX_RESULTS};
use crate::Layout;

/// Facts returned when the agent does not say.
const DEFAULT_FACTS: usize = 30;

/// Parameters for `gather_facts`. Give exactly one subject: `net`,
/// `instance`, `cell`, `at`, `region`, or `from` with `to`.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct GatherFactsParams {
    /// What is on this net (name or alias), and where does it run?
    #[serde(default)]
    pub net: Option<String>,
    /// What is this netlist instance connected to, and where is it?
    #[serde(default)]
    pub instance: Option<String>,
    /// How often is this cell type used, and where?
    #[serde(default)]
    pub cell: Option<String>,
    /// What is at this point: [x, y], in user units (usually micrometers)?
    #[serde(default)]
    pub at: Option<[f64; 2]>,
    /// What is in this box: [x0, y0, x1, y1], in user units?
    #[serde(default)]
    pub region: Option<[f64; 4]>,
    /// How is this netlist instance connected to the one in `to`?
    #[serde(default)]
    pub from: Option<String>,
    /// The other end of the connection that starts at `from`.
    #[serde(default)]
    pub to: Option<String>,
    /// With `at` or `region`: only shapes on these layers, such as "68/20".
    #[serde(default)]
    pub layers: Option<Vec<String>>,
    /// With `from` and `to`: do not go through nets with more pins than this
    /// (default 50), such as power, ground and clocks.
    #[serde(default)]
    pub max_fanout: Option<usize>,
    /// Layout name, as returned by `list_layouts`. Not needed if only one
    /// layout is loaded.
    #[serde(default)]
    pub layout: Option<String>,
    /// Which layers connect, by process name: `sky130`. Leave it out if the
    /// server was started with a layer stack.
    #[serde(default)]
    pub stack: Option<String>,
    /// Maximum number of facts (default 30, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Result of `gather_facts`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FactList {
    /// The facts, most important first.
    pub facts: Vec<CitedFact>,
    /// How many facts there are, listed or not.
    pub total: usize,
    /// `false` if a search stopped at its limit, so there is more to find.
    pub complete: bool,
    /// What could not be told, and what would help.
    pub notes: Vec<String>,
}

/// One fact and its source.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CitedFact {
    /// The fact.
    pub fact: String,
    /// Its source on one line. Quote it after the fact in your answer.
    pub cite: String,
    /// The same source, in parts.
    pub source: FactSource,
}

/// Where to look a fact up. Parts that do not apply are left out.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct FactSource {
    /// File name.
    pub file: String,
    /// Line, in a netlist file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Netlist instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// Cell type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<String>,
    /// Path of the placed cell in the layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_path: Option<String>,
    /// "LAYER/DATATYPE".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// Place in the layout, in user units: [x0, y0, x1, y1].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[f64; 4]>,
    /// Net.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net: Option<String>,
}

impl GatherFactsParams {
    /// The question that was asked. A place needs the layout, for its units.
    fn question(self, layout: Option<&Layout>) -> Result<Question, String> {
        let region = match (self.at, self.region) {
            (Some(_), Some(_)) => return Err("give at or region, not both".to_owned()),
            (Some([x, y]), None) => Some([x, y, x, y]),
            (None, region) => region,
        };
        let subjects = [
            self.net.map(Question::Net),
            self.instance.map(Question::Instance),
            self.cell.map(Question::Cell),
            match (self.from, self.to) {
                (Some(from), Some(to)) => Some(Question::Connection {
                    from,
                    to,
                    max_fanout: self.max_fanout.unwrap_or(DEFAULT_MAX_FANOUT),
                }),
                (None, None) => None,
                _ => return Err("from and to go together".to_owned()),
            },
            match region {
                Some(region) => {
                    if region.iter().any(|v| !v.is_finite()) {
                        return Err("coordinates must be finite numbers".to_owned());
                    }
                    let layout = layout.ok_or("no layout is loaded")?;
                    let layers = self.layers.map(|names| {
                        let layers = names.iter().map(|name| parse_layer(name));
                        layers.collect::<Result<Vec<_>, _>>()
                    });
                    Some(Question::Place {
                        region: to_db_rect(region, layout.library.units),
                        layers: layers.transpose().map_err(|e| e.message.into_owned())?,
                    })
                }
                None => None,
            },
        ];
        let mut asked = subjects.into_iter().flatten();
        match (asked.next(), asked.next()) {
            (Some(question), None) => Ok(question),
            _ => Err(
                "give exactly one subject: net, instance, cell, at, region, or from with to"
                    .to_owned(),
            ),
        }
    }
}

#[tool_router(router = answer_router, vis = "pub(crate)")]
impl Server {
    /// Answer one question with facts that name their source.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if there is not exactly one
    /// subject, if it is unknown, or if it needs a file that is not loaded.
    #[tool(
        description = "Start here for most questions. Ask about one thing (a net, a netlist instance, a cell type, a point or area of the layout, or how two instances are connected) and get everything known about it from layout and netlist together, as single facts. Every fact comes with one citation (file and line, or file, cell, layer and coordinates, plus the net) that an engineer can look up. Quote the cite text in your answer.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn gather_facts(
        &self,
        Parameters(p): Parameters<GatherFactsParams>,
    ) -> Result<Json<FactList>, ErrorData> {
        let invalid = |message: String| ErrorData::invalid_params(message, None);
        let names: Vec<&str> = self.layouts.keys().map(String::as_str).collect();
        let layout_name = match (p.layout.clone(), &names[..]) {
            (Some(name), _) => Some(name),
            (None, []) => None,
            (None, [only]) => Some((*only).to_owned()),
            (None, _) => {
                return Err(invalid(format!(
                    "several layouts are loaded; pass one as layout: {}",
                    names.join(", ")
                )))
            }
        };
        let layout = match &layout_name {
            Some(name) => Some((name.as_str(), self.layout(name)?)),
            None => None,
        };
        // Without a stack the answer is shorter and says so.
        let stack = match self.stack(p.stack.as_deref()) {
            Err(e) if p.stack.is_some() => return Err(e),
            stack => stack.ok(),
        };
        let links =
            layout.and_then(|(name, l)| self.links(name, l, stack.as_ref(), p.stack.as_deref()));
        let limit = p.limit.unwrap_or(DEFAULT_FACTS).min(MAX_RESULTS);
        let question = p.question(layout.map(|(_, l)| l)).map_err(invalid)?;
        let file = layout.map(|(_, l)| l.path.to_string_lossy().into_owned());
        let design = Design {
            layout: file.as_deref().zip(layout.map(|(_, l)| &l.index)),
            graph: self.design.as_deref().map(|d| &d.graph),
            stack: stack.as_ref(),
            links: links.as_deref(),
        };
        let answer = answer(&design, &question, limit)
            .map_err(|e| invalid(format!("{e}; fuzzy_find can look up names")))?;
        Ok(Json(FactList {
            facts: answer
                .facts
                .into_iter()
                .map(|fact| CitedFact {
                    cite: fact.source.to_string(),
                    fact: fact.claim,
                    source: FactSource {
                        file: fact.source.file,
                        line: fact.source.line,
                        instance: fact.source.instance,
                        cell: fact.source.cell,
                        instance_path: fact.source.layout_path,
                        layer: fact.source.layer.map(layer_name),
                        bbox: fact.source.bbox,
                        net: fact.source.net,
                    },
                })
                .collect(),
            total: answer.total,
            complete: answer.complete,
            notes: answer.notes,
        }))
    }
}
