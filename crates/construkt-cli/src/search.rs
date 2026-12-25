//! `construkt search`: likeness, location and wiring in one question.

use std::fmt::Write as _;
use std::path::PathBuf;

use construkt_embed::cell_fingerprints;
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_netlist::Format;
use construkt_search::{search, Design, Found, Like, Query, SearchLimits};
use construkt_xref::{Links, Stack};

use crate::{load, parse_region, show_rect, single_top, to_db_rect};

/// What to search for.
#[derive(clap::Args)]
pub struct Settings {
    /// The layout and, optionally, its netlist files.
    #[arg(required = true)]
    files: Vec<PathBuf>,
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
    /// Which layers connect: a built-in layer stack (sky130) or a file that
    /// describes one.
    #[arg(long, value_name = "NAME|FILE")]
    stack: Option<String>,
    /// Top cell of the layout. Default: its only top cell.
    #[arg(long)]
    top: Option<String>,
    /// Top module of the netlist. Default: its only top module.
    #[arg(long)]
    netlist_top: Option<String>,
    /// For --like-instance: ignore nets with more pins than this (power, clocks).
    #[arg(long, default_value_t = 50)]
    max_fanout: usize,
    /// Show at most this many matches.
    #[arg(long, default_value_t = 10)]
    limit: usize,
}

/// Runs one search and describes the results.
pub fn answer(s: &Settings) -> Result<String, String> {
    let (netlists, layouts): (Vec<&PathBuf>, Vec<&PathBuf>) =
        s.files.iter().partition(|p| Format::from_path(p).is_some());
    let [layout] = layouts[..] else {
        return Err(format!(
            "give exactly one layout file (GDSII or OASIS); got {}",
            layouts.len()
        ));
    };
    let stack = s.stack.as_deref().map(Stack::load).transpose();
    let stack = stack.map_err(|e| e.to_string())?;
    let library = load(layout)?;
    let top = match &s.top {
        Some(name) => name.clone(),
        None => single_top(&library)?,
    };
    let index = LayoutIndex::build(&library, &top).map_err(|e| e.to_string())?;
    let graph = if netlists.is_empty() {
        None
    } else {
        let design = construkt_netlist::read_design(&netlists).map_err(|e| e.to_string())?;
        let top = s.netlist_top.as_deref();
        Some(Connectivity::build(&design, top).map_err(|e| e.to_string())?)
    };
    let links = graph
        .as_ref()
        .zip(stack.as_ref())
        .map(|(graph, stack)| Links::build(&index, graph, stack));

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
        region: s.region.map(|r| to_db_rect(r, library.units)),
        net: s.net.clone(),
    };
    let fingerprints = cell_fingerprints(&library);
    let design = Design {
        index: &index,
        fingerprints: &fingerprints,
        stack: stack.as_ref(),
        graph: graph.as_ref(),
        links: links.as_ref(),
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
