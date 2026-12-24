//! Traces every signal net of a layout, for checking against the netlist
//! and against another tool (`benchmarks/xref/trace.py`).
//!
//! ```sh
//! cargo run --release -p construkt-xref --example trace_all -- STACK LAYOUT NETLIST...
//! ```
//!
//! Standard output gets one JSON line per net that a top-cell label names:
//! its name, where the trace started, the pin check, and every shape as a
//! layer and corner points in database units. Standard error gets a
//! summary, including a second check that needs no names: tracing from
//! every pin of every cell must group the pins exactly as the netlist does.

use std::collections::{BTreeMap, HashSet};
use std::error::Error;
use std::ops::ControlFlow;
use std::path::Path;
use std::time::Instant;

use construkt_core::Point;
use construkt_graph::Connectivity;
use construkt_index::{Geometry, Hit, LayoutIndex};
use construkt_xref::{trace, trace_net, PinCount, Stack, Start, TraceLimits, TracedShape};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [stack, layout, netlists @ ..] = &args[..] else {
        return Err("usage: trace_all STACK LAYOUT NETLIST...".into());
    };
    let stack = Stack::load(stack)?;
    let library = construkt_oasis::read_layout_file(Path::new(layout))?;
    let top = library.top_cells()[0].name.clone();
    let index = LayoutIndex::build(&library, &top)?;
    let graph = Connectivity::build(&construkt_netlist::read_design(netlists)?, None)?;

    labeled_nets(&index, &graph, &stack)?;
    group_all_pins(&index, &graph, &stack);
    Ok(())
}

/// Traces every net that has a top-cell label and prints it.
fn labeled_nets(
    index: &LayoutIndex,
    graph: &Connectivity,
    stack: &Stack,
) -> Result<(), Box<dyn Error>> {
    let mut starts = BTreeMap::new();
    for hit in index.top_labels() {
        if let Some(net) = text(&hit).and_then(|t| graph.net_id(t)) {
            starts.entry(net).or_insert(Start::at_label(&hit));
        }
    }
    let count = |list: &[PinCount]| list.iter().map(|p| p.count).sum::<usize>();
    let mut micros = Vec::with_capacity(starts.len());
    for (net, start) in starts {
        let started = Instant::now();
        let found = trace_net(index, graph, net, stack, TraceLimits::default())?;
        micros.push(started.elapsed().as_micros());
        let line = json!({
            "net": &*graph.net(net).name,
            "at": [start.point.x, start.point.y],
            "metal": stack.labeled_by(start.layer).map(|p| stack.parts()[p].name()),
            "complete": found.trace.complete,
            "pieces": found.trace.pieces,
            "other_names": found.also_named.len(),
            "pins_matched": found.pins.matched,
            "pins_only_in_netlist": count(&found.pins.only_in_netlist),
            "pins_only_in_layout": count(&found.pins.only_in_layout),
            "shapes": found.trace.shapes.iter().map(corners).collect::<Vec<_>>(),
        });
        println!("{line}");
    }
    micros.sort_unstable();
    if let Some(slowest) = micros.last() {
        eprintln!(
            "traced {} labeled nets: median {} us, slowest {slowest} us",
            micros.len(),
            micros[micros.len() / 2]
        );
    }
    Ok(())
}

/// A shape as `[layer, datatype, [x, y], ...]`. Wires are not expected in
/// standard-cell designs, and are given by their bounding box.
fn corners(s: &TracedShape<'_>) -> serde_json::Value {
    let shape = &s.hit.shape;
    let (lo, hi) = (shape.bbox.min(), shape.bbox.max());
    let points = match &shape.geometry {
        Geometry::Polygon(points) => points.clone(),
        _ => vec![lo, Point::new(hi.x, lo.y), hi, Point::new(lo.x, hi.y)],
    };
    json!([
        shape.layer.layer,
        shape.layer.datatype,
        points.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>()
    ])
}

fn text<'h>(hit: &'h Hit<'_>) -> Option<&'h str> {
    match &hit.shape.geometry {
        Geometry::Label { text, .. } => Some(text),
        _ => None,
    }
}

/// The pins of one net, without instance names: how many of each cell
/// type and pin name.
type Group = BTreeMap<(String, String), usize>;

/// Traces from every signal pin of every placed cell, and compares the
/// resulting groups of pins with the netlist's nets.
fn group_all_pins(index: &LayoutIndex, graph: &Connectivity, stack: &Stack) {
    // Pins the netlist connects to anything but power, by cell type.
    let power: HashSet<_> = graph
        .nets()
        .iter()
        .filter(|n| n.pins.len() > 10_000)
        .flat_map(|n| n.pins.iter().map(|&p| graph.pin(p).1.pin.to_string()))
        .collect();
    let signals: HashSet<String> = graph
        .instances()
        .iter()
        .flat_map(|leaf| leaf.pins.iter().map(|p| p.pin.to_string()))
        .filter(|pin| !power.contains(pin))
        .collect();

    let mut want: BTreeMap<Group, usize> = BTreeMap::new();
    for net in graph.nets().iter().filter(|n| n.pins.len() <= 10_000) {
        let mut group = Group::new();
        for &pin in &net.pins {
            let (leaf, pin) = graph.pin(pin);
            *group
                .entry((leaf.master.to_string(), pin.pin.to_string()))
                .or_default() += 1;
        }
        if !group.is_empty() {
            *want.entry(group).or_default() += 1;
        }
    }

    let mut labels: Vec<Hit<'_>> = Vec::new();
    index.find_labels(
        |text| signals.contains(text),
        |hit| {
            if !hit.placement.is_top() && stack.labeled_by(hit.shape.layer).is_some() {
                labels.push(hit);
            }
            ControlFlow::Continue(())
        },
    );
    let mut seen = HashSet::new();
    let mut got: BTreeMap<Group, usize> = BTreeMap::new();
    let mut pins = 0;
    for label in &labels {
        let name = text(label).unwrap_or_default().to_owned();
        if seen.contains(&(label.placement.clone(), name)) {
            continue;
        }
        let start = [Start::at_label(label)];
        let mut group = Group::new();
        for pin in trace(index, stack, &start, TraceLimits::default()).pins() {
            *group
                .entry((pin.cell.to_owned(), pin.pin.clone()))
                .or_default() += 1;
            seen.insert((pin.placement, pin.pin));
            pins += 1;
        }
        *got.entry(group).or_default() += 1;
    }
    let same: usize = want
        .iter()
        .map(|(group, n)| *n.min(got.get(group).unwrap_or(&0)))
        .sum();
    eprintln!(
        "from {pins} cell pins: {} nets traced, {} in the netlist, {same} with the same pins",
        got.values().sum::<usize>(),
        want.values().sum::<usize>(),
    );
    for (group, _) in want.iter().filter(|(g, _)| !got.contains_key(*g)).take(3) {
        eprintln!("  only in the netlist: {group:?}");
    }
    for (group, _) in got.iter().filter(|(g, _)| !want.contains_key(*g)).take(3) {
        eprintln!("  only in the layout: {group:?}");
    }
}
