//! `construkt trace`: follow a net through the metal of a layout.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use construkt_core::{Layer, Point, Rect};
use construkt_gds::Units;
use construkt_graph::Connectivity;
use construkt_index::{Geometry, LayoutIndex};
use construkt_netlist::Format;
use construkt_xref::{
    trace, trace_labeled, trace_net, NetTrace, PinCount, Stack, Start, Trace, TraceLimits,
};

use crate::{load, parse_layer, single_top, to_db, to_user};

/// What to trace.
#[derive(clap::Args)]
pub struct Settings {
    /// The layout and, optionally, its netlist files.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Which layers connect: a built-in layer stack (sky130) or a file that
    /// describes one.
    #[arg(long, value_name = "NAME|FILE")]
    stack: String,
    /// Follow the net that a label in the top cell gives this name.
    #[arg(long, required_unless_present = "at", conflicts_with = "at")]
    net: Option<String>,
    /// Follow whatever is at this point, as X,Y in user units (usually
    /// micrometers). Needs --layer.
    #[arg(long, value_name = "X,Y", value_parser = parse_point, requires = "layer")]
    at: Option<[f64; 2]>,
    /// The metal or via layer to start on, as LAYER/DATATYPE.
    #[arg(long, value_parser = parse_layer, requires = "at")]
    layer: Option<Layer>,
    /// Top cell of the layout. Default: its only top cell.
    #[arg(long)]
    top: Option<String>,
    /// Top module of the netlist. Default: its only top module.
    #[arg(long)]
    netlist_top: Option<String>,
    /// Stop after this many shapes and labels.
    #[arg(long, default_value_t = TraceLimits::default().max_shapes)]
    max_shapes: usize,
    /// Show at most this many lines per list.
    #[arg(long, default_value_t = 20)]
    limit: usize,
}

fn parse_point(s: &str) -> Result<[f64; 2], String> {
    let invalid = || format!("invalid point {s:?}; expected X,Y");
    let (x, y) = s.split_once(',').ok_or_else(invalid)?;
    let number = |v: &str| v.trim().parse::<f64>().map_err(|_| invalid());
    Ok([number(x)?, number(y)?])
}

/// Traces one net and describes it.
pub fn answer(s: &Settings) -> Result<String, String> {
    let (netlists, layouts): (Vec<&PathBuf>, Vec<&PathBuf>) =
        s.files.iter().partition(|p| Format::from_path(p).is_some());
    let [layout] = layouts[..] else {
        return Err(format!(
            "give exactly one layout file (GDSII or OASIS); got {}",
            layouts.len()
        ));
    };
    let stack = Stack::load(&s.stack).map_err(|e| e.to_string())?;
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
    let limits = TraceLimits {
        max_shapes: s.max_shapes,
        max_checks: s.max_shapes.saturating_mul(100),
    };

    let mut out = String::new();
    if let (Some([x, y]), Some(layer)) = (s.at, s.layer) {
        if stack.part_on(layer).or(stack.labeled_by(layer)).is_none() {
            return Err(format!(
                "layer {}/{} is not a metal or via in the layer stack",
                layer.layer, layer.datatype
            ));
        }
        let point = Point::new(to_db(x, index.units()), to_db(y, index.units()));
        let found = trace(&index, &stack, &[Start { point, layer }], limits);
        if found.shapes.is_empty() {
            return Err(format!(
                "no shape on {}/{} at ({x}, {y})",
                layer.layer, layer.datatype
            ));
        }
        let _ = writeln!(
            out,
            "From ({x}, {y}) on {}/{}:",
            layer.layer, layer.datatype
        );
        describe(&mut out, &index, &stack, &found, s.limit);
        return Ok(out);
    }
    let name = s.net.as_deref().ok_or("give --net or --at")?;
    let Some(graph) = &graph else {
        let found = trace_labeled(&index, &stack, &[name], limits).map_err(|e| e.to_string())?;
        let _ = writeln!(out, "Net {name}:");
        describe(&mut out, &index, &stack, &found, s.limit);
        return Ok(out);
    };
    let net = graph
        .net_id(name)
        .ok_or_else(|| format!("no net named {name:?} in the netlist"))?;
    let found = trace_net(&index, graph, net, &stack, limits).map_err(|e| e.to_string())?;
    let _ = writeln!(out, "Net {}:", graph.net(net).name);
    describe(&mut out, &index, &stack, &found.trace, s.limit);
    describe_check(&mut out, graph, &found, s.limit);
    Ok(out)
}

fn describe(out: &mut String, index: &LayoutIndex, stack: &Stack, found: &Trace<'_>, limit: usize) {
    let units = index.units();
    let mut per_part: BTreeMap<usize, usize> = BTreeMap::new();
    for s in &found.shapes {
        *per_part.entry(s.part).or_default() += 1;
    }
    let parts: Vec<String> = per_part
        .iter()
        .map(|(&part, n)| format!("{} {n}", stack.parts()[part].name()))
        .collect();
    let _ = writeln!(
        out,
        "{}{} connected shape(s): {}",
        if found.complete { "" } else { "at least " },
        found.shapes.len(),
        parts.join(", ")
    );
    if !found.complete {
        let _ = writeln!(
            out,
            "stopped early: raise --max-shapes to see the whole net"
        );
    }
    if let Some(b) = found.bounds() {
        let _ = writeln!(out, "within {}", show_rect(&b, units));
    }
    if found.complete && found.pieces > 1 {
        let _ = writeln!(
            out,
            "warning: its labels sit on {} separate pieces that this metal does not join",
            found.pieces
        );
    }
    if found.bare_starts > 0 {
        let _ = writeln!(
            out,
            "{} label(s) with no metal under them",
            found.bare_starts
        );
    }
    let names = found.names();
    if !names.is_empty() {
        let shown: Vec<&str> = names.iter().copied().take(limit).collect();
        let _ = writeln!(out, "labeled: {}", shown.join(", "));
    }

    let pins = found.pins();
    let _ = writeln!(out, "Cell pins reached: {}", pins.len());
    for pin in pins.iter().take(limit) {
        let path = index.instance_path(&pin.placement);
        let _ = writeln!(out, "  {}.{}  {path}", pin.cell, pin.pin);
    }
    more(out, pins.len(), limit);

    let _ = writeln!(out, "Shapes, nearest to the start first:");
    for s in found.shapes.iter().take(limit) {
        let shape = &s.hit.shape;
        let kind = match &shape.geometry {
            Geometry::Wire { width, .. } => format!("wire w={}", to_user(*width, units)),
            _ => "polygon".to_owned(),
        };
        let _ = writeln!(
            out,
            "  {:<6} {:>5}/{:<5} {kind:<14} {}  {}",
            stack.parts()[s.part].name(),
            shape.layer.layer,
            shape.layer.datatype,
            show_rect(&shape.bbox, units),
            index.instance_path(&s.hit.placement)
        );
    }
    more(out, found.shapes.len(), limit);
}

fn describe_check(out: &mut String, graph: &Connectivity, found: &NetTrace<'_>, limit: usize) {
    let pins = &found.pins;
    if !found.trace.complete {
        let _ = writeln!(
            out,
            "Netlist check: skipped, because the trace stopped early"
        );
        return;
    }
    if pins.agrees() {
        let _ = writeln!(
            out,
            "Netlist check: all {} cell pin(s) of the net match by cell type and pin name",
            pins.matched
        );
    } else {
        let _ = writeln!(out, "Netlist check: {} pin(s) match", pins.matched);
        let mut section = |title: &str, list: &[PinCount]| {
            if list.is_empty() {
                return;
            }
            let _ = writeln!(out, "  {title}:");
            for p in list.iter().take(limit) {
                let _ = writeln!(out, "    {}.{}  x{}", p.cell, p.pin, p.count);
            }
        };
        section("in the netlist, not reached", &pins.only_in_netlist);
        section(
            "reached, not on this net in the netlist",
            &pins.only_in_layout,
        );
    }
    if !found.also_named.is_empty() {
        let names: Vec<&str> = found
            .also_named
            .iter()
            .take(limit)
            .map(|&n| &*graph.net(n).name)
            .collect();
        let _ = writeln!(
            out,
            "warning: possible short, the same metal is also labeled as net {}",
            names.join(", ")
        );
    }
}

fn more(out: &mut String, total: usize, limit: usize) {
    if total > limit {
        let _ = writeln!(out, "  ... {} more (raise --limit)", total - limit);
    }
}

fn show_rect(r: &Rect, units: Units) -> String {
    let u = |v| to_user(v, units);
    format!(
        "({}, {})..({}, {})",
        u(r.min().x),
        u(r.min().y),
        u(r.max().x),
        u(r.max().y)
    )
}
