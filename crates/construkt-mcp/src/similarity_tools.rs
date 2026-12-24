//! The similarity tools: the catalog of look-alikes and fuzzy names.

use construkt_embed::{instance_fingerprint, nearest, Comparison, Fingerprint, NameMatcher};
use construkt_graph::InstId;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::netlist_tools::{instance_id, DEFAULT_MAX_FANOUT};
use crate::tools::{Server, MAX_RESULTS};

/// Results returned when the agent does not say.
const DEFAULT_MATCHES: usize = 10;
/// Fuzzy matches scoring below this are not worth showing.
const MIN_NAME_SCORE: f32 = 0.2;

/// Parameters for `similar_cells`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SimilarCellsParams {
    /// Layout name, as returned by `list_layouts`.
    pub layout: String,
    /// The cell to find look-alikes of.
    pub cell: String,
    /// Maximum number of matches (default 10, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `similar_modules`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SimilarModulesParams {
    /// The module or subcircuit to find look-alikes of.
    pub module: String,
    /// Maximum number of matches (default 10, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Parameters for `similar_instances`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SimilarInstancesParams {
    /// Instance path, such as `u_core/_123_`.
    pub instance: String,
    /// Maximum number of matches (default 10, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
    /// Ignore nets with more pins than this (default 50): power, ground, clocks.
    #[serde(default)]
    pub max_fanout: Option<usize>,
}

/// Parameters for `fuzzy_find`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct FuzzyFindParams {
    /// Text to look for. Case, separators and small spelling differences do not matter.
    pub text: String,
    /// Maximum number of matches (default 10, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// How alike one aspect is.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AspectScore {
    /// The aspect, such as "layers" or "parts".
    pub aspect: String,
    /// Similarity from 0 to 1.
    pub score: f32,
}

/// One look-alike.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Match {
    /// Name or path of the match.
    pub name: String,
    /// Cell type, for instance matches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<String>,
    /// Overall similarity from 0 to 1.
    pub score: f32,
    /// Similarity per aspect, to explain the score.
    pub aspects: Vec<AspectScore>,
}

/// Result of the `similar_*` tools.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Matches {
    /// What was compared, for example "layers, shapes, pins".
    pub compared_on: Vec<String>,
    /// The closest matches, best first.
    pub matches: Vec<Match>,
}

/// One fuzzy name match.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NameMatch {
    /// "layout cell", "module", "net" or "instance".
    pub kind: String,
    /// The name or path.
    pub name: String,
    /// Where it lives: the layout name, or "netlist".
    pub source: String,
    /// Name similarity from 0 to 1.
    pub score: f32,
}

/// Result of `fuzzy_find`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct NameMatches {
    /// The best matches across all loaded files, best first.
    pub matches: Vec<NameMatch>,
}

#[tool_router(router = similarity_router, vis = "pub(crate)")]
impl Server {
    /// Find layout cells similar to a cell.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error for an unknown layout or cell.
    #[tool(
        description = "Find layout cells that look like the given cell: similar mix of layers, shape counts and pin names, regardless of size. Use it to find other drive strengths or variants of a cell, or blocks resembling one you know. Scores are leads; confirm with describe_cell.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn similar_cells(
        &self,
        Parameters(p): Parameters<SimilarCellsParams>,
    ) -> Result<Json<Matches>, ErrorData> {
        let layout = self.layout(&p.layout)?;
        let query = find(&layout.fingerprints, &p.cell, "cell")?;
        let others = layout
            .fingerprints
            .iter()
            .filter(|(name, _)| *name != p.cell)
            .map(|(name, f)| (name.as_str(), f));
        Ok(Json(matches(
            query,
            nearest(query, others, limit(p.limit)),
            |_| None,
        )))
    }

    /// Find netlist modules similar to a module.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if no netlist is loaded or the module is unknown.
    #[tool(
        description = "Find netlist modules or subcircuits built like the given one: similar parts (cells or transistor types), similar wiring patterns and pin fanout, regardless of drive strength. Only modules with contents are compared. Scores are leads; confirm with the netlist tools.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn similar_modules(
        &self,
        Parameters(p): Parameters<SimilarModulesParams>,
    ) -> Result<Json<Matches>, ErrorData> {
        let design = self.design()?;
        let query = find(
            &design.module_fingerprints,
            &p.module,
            "module with contents",
        )?;
        let others = design
            .module_fingerprints
            .iter()
            .filter(|(name, _)| *name != p.module)
            .map(|(name, f)| (name.as_str(), f));
        Ok(Json(matches(
            query,
            nearest(query, others, limit(p.limit)),
            |_| None,
        )))
    }

    /// Find instances in similar surroundings.
    ///
    /// # Errors
    ///
    /// Returns an invalid-parameters error if no netlist is loaded or the instance is unknown.
    #[tool(
        description = "Find cell instances that play a similar role to the given one: same kind of cell with similar neighboring cells and pin usage, ignoring busy nets (power, ground, clocks). Useful to find repeated structures such as other bits of a register or other copies of a circuit.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn similar_instances(
        &self,
        Parameters(p): Parameters<SimilarInstancesParams>,
    ) -> Result<Json<Matches>, ErrorData> {
        let g = &self.design()?.graph;
        let id = instance_id(g, &p.instance)?;
        let max_fanout = p.max_fanout.unwrap_or(DEFAULT_MAX_FANOUT);
        let query = instance_fingerprint(g, id, max_fanout);
        let candidates: Vec<(InstId, Fingerprint)> = g
            .instance_ids()
            .filter(|&other| other != id)
            .map(|other| (other, instance_fingerprint(g, other, max_fanout)))
            .collect();
        let best = nearest(
            &query,
            candidates.iter().map(|(i, f)| (*i, f)),
            limit(p.limit),
        );
        let named: Vec<(&str, Comparison)> = best
            .into_iter()
            .map(|(i, c)| (&*g.instance(i).path, c))
            .collect();
        Ok(Json(matches(&query, named, |path| {
            g.instance_id(path)
                .map(|i| g.instance(i).master.to_string())
        })))
    }

    /// Find names that resemble some text.
    ///
    /// # Errors
    ///
    /// Never fails; returns no matches when nothing resembles the text.
    #[tool(
        description = "Find layout cells, netlist modules, nets and instances whose names resemble the given text, tolerating case, separators, abbreviations and small typos (\"clkgate\" finds \"CLK_GATE_3\"). Use it when you do not know the exact name.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn fuzzy_find(
        &self,
        Parameters(p): Parameters<FuzzyFindParams>,
    ) -> Result<Json<NameMatches>, ErrorData> {
        let matcher = NameMatcher::new(&p.text);
        let k = limit(p.limit);
        let mut found: Vec<NameMatch> = Vec::new();
        let mut collect = |kind: &str, source: &str, names: Vec<&str>| {
            for (name, score) in matcher.best(names, k, MIN_NAME_SCORE) {
                found.push(NameMatch {
                    kind: kind.to_owned(),
                    name: name.to_owned(),
                    source: source.to_owned(),
                    score,
                });
            }
        };
        for (layout_name, layout) in self.layouts.iter() {
            let cells = layout
                .library
                .cells
                .iter()
                .map(|c| c.name.as_str())
                .collect();
            collect("layout cell", layout_name, cells);
        }
        if let Some(design) = self.design.as_deref() {
            let g = &design.graph;
            collect(
                "module",
                "netlist",
                design.module_names.iter().map(String::as_str).collect(),
            );
            collect(
                "net",
                "netlist",
                g.nets().iter().map(|n| &*n.name).collect(),
            );
            collect(
                "instance",
                "netlist",
                g.instances().iter().map(|l| &*l.path).collect(),
            );
        }
        found.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.name.len().cmp(&b.name.len()))
        });
        found.truncate(k);
        Ok(Json(NameMatches { matches: found }))
    }
}

pub(crate) fn limit(requested: Option<usize>) -> usize {
    requested.unwrap_or(DEFAULT_MATCHES).min(MAX_RESULTS)
}

fn find<'a>(
    prints: &'a [(String, Fingerprint)],
    name: &str,
    what: &str,
) -> Result<&'a Fingerprint, ErrorData> {
    prints
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, f)| f)
        .ok_or_else(|| {
            ErrorData::invalid_params(
                format!("no {what} named {name:?}; use fuzzy_find to look up names"),
                None,
            )
        })
}

fn matches<K: AsRef<str>>(
    query: &Fingerprint,
    best: Vec<(K, Comparison)>,
    cell_of: impl Fn(&str) -> Option<String>,
) -> Matches {
    Matches {
        compared_on: query.blocks.iter().map(|b| b.name.to_owned()).collect(),
        matches: best
            .into_iter()
            .map(|(name, c)| Match {
                name: name.as_ref().to_owned(),
                cell: cell_of(name.as_ref()),
                score: round(c.score),
                aspects: c
                    .blocks
                    .into_iter()
                    .map(|(aspect, score)| AspectScore {
                        aspect: aspect.to_owned(),
                        score: round(score),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// Three decimals are plenty for a similarity score.
pub(crate) fn round(x: f32) -> f32 {
    (x * 1000.0).round() / 1000.0
}
