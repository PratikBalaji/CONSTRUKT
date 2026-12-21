//! `construkt compare`: does the layout match the netlist?

use std::fmt::Write as _;
use std::path::PathBuf;

use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_netlist::Format;
use construkt_xref::{compare, net_labels};

use crate::{load, single_top, to_user};

/// Labels `--net` collects at most; a label inside a heavily repeated cell
/// could otherwise mean billions.
const MAX_LABELS: usize = 100_000;

/// What to compare.
#[derive(clap::Args)]
pub struct Settings {
    /// The layout and its netlist files.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Top cell of the layout. Default: its only top cell.
    #[arg(long)]
    top: Option<String>,
    /// Top module of the netlist. Default: its only top module.
    #[arg(long)]
    netlist_top: Option<String>,
    /// Locate this net's labels in the layout instead of comparing.
    #[arg(long)]
    net: Option<String>,
    /// Show at most this many lines per list.
    #[arg(long, default_value_t = 20)]
    limit: usize,
}

/// Compares one layout with a netlist design, or locates a net in it.
pub fn answer(s: &Settings) -> Result<String, String> {
    let (netlists, layouts): (Vec<&PathBuf>, Vec<&PathBuf>) =
        s.files.iter().partition(|p| Format::from_path(p).is_some());
    let [layout] = layouts[..] else {
        return Err(format!(
            "give exactly one layout file (GDSII or OASIS) and its netlist files; got {} layouts",
            layouts.len()
        ));
    };
    if netlists.is_empty() {
        return Err("give the netlist files too (.v, .sp, .cdl, ...)".to_owned());
    }
    let library = load(layout)?;
    let top = match &s.top {
        Some(name) => name.clone(),
        None => single_top(&library)?,
    };
    let index = LayoutIndex::build(&library, &top).map_err(|e| e.to_string())?;
    let design = construkt_netlist::read_design(&netlists).map_err(|e| e.to_string())?;
    let graph =
        Connectivity::build(&design, s.netlist_top.as_deref()).map_err(|e| e.to_string())?;

    if let Some(name) = &s.net {
        return locate(&index, &graph, name, s.limit);
    }

    let report = compare(&library, &index, &graph);
    let mut out = String::new();
    let netlist_types = report.cells.iter().filter(|c| c.in_netlist > 0).count();
    let _ = writeln!(
        out,
        "Layout {} (top {}) vs netlist (top {})",
        layout.display(),
        index.top(),
        graph.top()
    );
    let _ = writeln!(
        out,
        "Cell types: {} of {} used by the netlist have the same count in the layout",
        report.agreeing(),
        netlist_types
    );
    let mut section = |title: &str, rows: Vec<&construkt_xref::CellCount>| {
        if rows.is_empty() {
            return;
        }
        let _ = writeln!(out, "{title} ({}):", rows.len());
        for c in rows.iter().take(s.limit) {
            let spelled = c
                .layout_name
                .as_ref()
                .map(|n| format!(" (layout: {n})"))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  {:<40} netlist {:>9}  layout {:>9}{spelled}",
                c.name, c.in_netlist, c.in_layout
            );
        }
        if rows.len() > s.limit {
            let _ = writeln!(out, "  ... {} more (raise --limit)", rows.len() - s.limit);
        }
    };
    section("Different counts", report.different_counts().collect());
    section("Only in the netlist", report.netlist_only().collect());
    section(
        "Only in the layout (leaf cells: often filler, tap or decap cells)",
        report.layout_only().collect(),
    );
    let l = &report.labels;
    let _ = writeln!(
        out,
        "Top-cell labels: {} of {} name a netlist net",
        l.naming_a_net, l.top_labels
    );
    if !l.unmatched_examples.is_empty() {
        let shown: Vec<&str> = l
            .unmatched_examples
            .iter()
            .take(s.limit)
            .map(String::as_str)
            .collect();
        let _ = writeln!(out, "  not nets, e.g.: {}", shown.join(", "));
    }
    Ok(out)
}

fn locate(
    index: &LayoutIndex,
    graph: &Connectivity,
    name: &str,
    limit: usize,
) -> Result<String, String> {
    let id = graph
        .net_id(name)
        .ok_or_else(|| format!("no net named {name:?} in the netlist"))?;
    let mut found = net_labels(index, graph, id, true, MAX_LABELS);
    let mut scope = "top cell";
    if found.hits.is_empty() {
        found = net_labels(index, graph, id, false, MAX_LABELS);
        scope = "anywhere";
    }
    let hits = found.hits;
    let at_least = if found.complete { "" } else { "at least " };
    let units = index.units();
    let net = graph.net(id);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Net {} ({} pin(s)): {at_least}{} label(s) in the layout ({scope})",
        net.name,
        net.pins.len(),
        hits.len()
    );
    for hit in hits.iter().take(limit) {
        let p = hit.shape.bbox.min();
        let _ = writeln!(
            out,
            "  {:>5}/{:<5} ({}, {})  {}",
            hit.shape.layer.layer,
            hit.shape.layer.datatype,
            to_user(p.x, units),
            to_user(p.y, units),
            index.instance_path(&hit.placement)
        );
    }
    if hits.len() > limit {
        let _ = writeln!(out, "  ... {} more (raise --limit)", hits.len() - limit);
    }
    Ok(out)
}
