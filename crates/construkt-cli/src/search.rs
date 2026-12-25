//! `construkt search`: likeness, location and wiring in one question.

use std::fmt::Write as _;

use construkt_embed::cell_fingerprints;
use construkt_search::{search, Design, Found, Like, Query, SearchLimits};

use crate::inputs::Inputs;
use crate::{parse_region, show_rect, to_db_rect};

/// What to search for.
#[derive(clap::Args)]
pub struct Settings {
    #[command(flatten)]
    inputs: Inputs,
    /// Best matches first: cells shaped like this layout cell.
    #[arg(long, group = "like")]
    like_cell: Option<String>,
    /// Best matches first: cells wired like this netlist instance. Needs
    /// the netlist and --stack.
    #[arg(long, group = "like")]
    like_instance: Option<String>,
    /// Best matches first: cells whose type or instance name resembles this.
    #[arg(long, group = "like")]
    name: Option<String>,
    /// Only cells touching this region, as x0,y0,x1,y1 in user units
    /// (usually micrometers).
    #[arg(long, value_parser = parse_region, allow_hyphen_values = true)]
    region: Option<[f64; 4]>,
    /// Only cells with a pin on this net. Needs --stack.
    #[arg(long)]
    net: Option<String>,
    /// For --like-instance: ignore nets with more pins than this (power, clocks).
    #[arg(long, default_value_t = 50)]
    max_fanout: usize,
    /// Show at most this many matches.
    #[arg(long, default_value_t = 10)]
    limit: usize,
}

/// Runs one search and describes the results.
pub fn answer(s: &Settings) -> Result<String, String> {
    let loaded = s.inputs.load()?;
    let layout = loaded.layout.as_ref();
    let layout = layout.ok_or("give a layout file (GDSII or OASIS)")?;

    let like = if let Some(cell) = &s.like_cell {
        Some(Like::Cell(cell.clone()))
    } else if let Some(path) = &s.like_instance {
        Some(Like::Instance {
            path: path.clone(),
            max_fanout: s.max_fanout,
        })
    } else {
        s.name.clone().map(Like::Name)
    };
    let query = Query {
        like,
        region: s.region.map(|r| to_db_rect(r, layout.library.units)),
        net: s.net.clone(),
    };
    let fingerprints = cell_fingerprints(&layout.library);
    let design = Design {
        index: &layout.index,
        fingerprints: &fingerprints,
        stack: loaded.stack.as_ref(),
        graph: loaded.graph.as_ref(),
        links: loaded.links.as_ref(),
    };
    let results =
        search(&design, &query, SearchLimits::results(s.limit)).map_err(|e| e.to_string())?;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}{} placed cell(s) fit",
        if results.complete { "" } else { "at least " },
        results.total
    );
    for found in &results.found {
        describe(&mut out, &design, found);
    }
    if results.total > s.limit {
        let _ = writeln!(
            out,
            "  ... {} more (raise --limit)",
            results.total - s.limit
        );
    }
    Ok(out)
}

fn describe(out: &mut String, design: &Design<'_>, found: &Found<'_>) {
    let placed = &found.placed;
    let score = found
        .likeness
        .as_ref()
        .map(|c| format!("{:.3}  ", c.score))
        .unwrap_or_default();
    let instance = design
        .graph
        .zip(found.instance)
        .map(|(graph, id)| format!("  = {}", graph.instance(id).path))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "  {score}{}  {}{instance}",
        placed.cell,
        show_rect(&placed.bbox, design.index.units()),
    );
    let mut why: Vec<String> = Vec::new();
    if !found.pins_on_net.is_empty() {
        why.push(format!("on the net: {}", found.pins_on_net.join(", ")));
    }
    if let Some(likeness) = &found.likeness {
        why.extend(
            likeness
                .blocks
                .iter()
                .map(|(aspect, score)| format!("{aspect} {score:.2}")),
        );
    }
    let path = design.index.instance_path(&placed.placement);
    let _ = writeln!(out, "         {path}  [{}]", why.join("; "));
}
