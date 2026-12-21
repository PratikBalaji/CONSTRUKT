//! Search by meaning with the optional local text model (feature
//! `text-model`).

use std::collections::BTreeMap;

use construkt_text::{Catalog, Item, TextModel};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{schemars, tool, tool_router, ErrorData};
use serde::{Deserialize, Serialize};

use crate::tools::{Server, MAX_RESULTS};
use crate::Layout;

/// Results returned when the agent does not say.
const DEFAULT_MATCHES: usize = 10;
/// Passage text is cut to about this many bytes in results.
const SNIPPET: usize = 400;

/// The text model and everything it has read.
#[derive(Debug)]
pub(crate) struct Meaning {
    pub model: TextModel,
    pub catalog: Catalog,
}

impl Meaning {
    /// Embeds a description of every layout cell and netlist module, and
    /// every passage of every document.
    pub fn build(
        model: TextModel,
        layouts: &BTreeMap<String, Layout>,
        modules: &[construkt_netlist::Module],
        documents: Vec<Item>,
    ) -> Result<Self, construkt_text::Error> {
        let mut items = construkt_text::design_items(
            layouts.iter().map(|(name, l)| (name.as_str(), &l.library)),
            modules,
        );
        items.extend(documents);
        let catalog = Catalog::build(&model, items)?;
        Ok(Self { model, catalog })
    }
}

/// Parameters for `search_by_meaning`.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchByMeaningParams {
    /// What you are looking for, in plain words, such as "flip-flop with
    /// asynchronous reset" or "how is the PLL configured".
    pub text: String,
    /// Only this kind of result: "layout cell", "module" or "document".
    #[serde(default)]
    pub kind: Option<String>,
    /// Maximum number of matches (default 10, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Results of `search_by_meaning`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct MeaningMatches {
    /// Items searched in total.
    pub searched: usize,
    /// Best matches first.
    pub matches: Vec<MeaningMatch>,
}

/// One result of `search_by_meaning`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct MeaningMatch {
    /// "layout cell", "module" or "document".
    pub kind: String,
    /// Cell or module name, or the document's file name.
    pub name: String,
    /// The layout or file it comes from.
    pub source: String,
    /// For a document passage, the line it starts on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// Similarity from 0 to 1: how close in meaning, not a proof.
    pub score: f32,
    /// The text that was matched (cut if long).
    pub text: String,
}

#[tool_router(router = meaning_router, vis = "pub(crate)")]
impl Server {
    /// Search layout cells, netlist modules and documents by meaning.
    ///
    /// # Errors
    ///
    /// Fails if the text model cannot run.
    #[tool(
        description = "Search layout cells, netlist modules and the documents given at startup (specs, datasheets, notes) by meaning, using a local text model: \"register that clears on reset\" finds a cell described as a D flip-flop with reset. Use it when you know what something does but not what it is called. Scores are leads; confirm with the exact tools.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    pub fn search_by_meaning(
        &self,
        Parameters(p): Parameters<SearchByMeaningParams>,
    ) -> Result<Json<MeaningMatches>, ErrorData> {
        let Some(meaning) = &self.meaning else {
            return Err(ErrorData::invalid_request(
                "no text model was loaded; start construkt mcp with --text-model",
                None,
            ));
        };
        let limit = p.limit.unwrap_or(DEFAULT_MATCHES).min(MAX_RESULTS);
        let query = meaning
            .model
            .embed(&[p.text.as_str()])
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let Some(query) = query.first() else {
            return Ok(Json(MeaningMatches {
                searched: 0,
                matches: Vec::new(),
            }));
        };
        let kind = p.kind.as_deref().map(str::to_ascii_lowercase);
        let all = meaning.catalog.nearest(query, meaning.catalog.len());
        let matches = all
            .into_iter()
            .filter(|(item, _)| kind.as_deref().is_none_or(|k| item.kind == k))
            .take(limit)
            .map(|(item, score)| MeaningMatch {
                kind: item.kind.clone(),
                name: item.name.clone(),
                source: item.source.clone(),
                line: item.line,
                score: (score.clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
                text: snippet(&item.text),
            })
            .collect();
        Ok(Json(MeaningMatches {
            searched: meaning.catalog.len(),
            matches,
        }))
    }
}

fn snippet(text: &str) -> String {
    if text.len() <= SNIPPET {
        return text.to_owned();
    }
    let mut end = SNIPPET;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}
