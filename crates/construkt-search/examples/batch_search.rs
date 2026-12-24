//! Answers many searches in one run, for checking against another source
//! (`benchmarks/search/check.py`).
//!
//! ```sh
//! cargo run --release -p construkt-search --example batch_search -- \
//!     STACK LAYOUT NETLIST... < questions.tsv
//! ```
//!
//! Each input line is a cell type to rank by, a net, and a region
//! (`x0 y0 x1 y1`, database units), separated by tabs; `-` leaves a
//! condition out. Each output line is a JSON list with, for every cell that
//! fits, its type, box, netlist instance and score, best first.

use std::error::Error;
use std::io::BufRead as _;
use std::path::Path;
use std::time::Instant;

use construkt_core::{Point, Rect};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_search::{search, Design, Like, Query, SearchLimits};
use construkt_xref::{Links, Stack};
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [stack, layout, netlists @ ..] = &args[..] else {
        return Err("usage: batch_search STACK LAYOUT NETLIST... < QUESTIONS".into());
    };
    let stack = Stack::load(stack)?;
    let library = construkt_oasis::read_layout_file(Path::new(layout))?;
    let top = library.top_cells()[0].name.clone();
    let index = LayoutIndex::build(&library, &top)?;
    let graph = Connectivity::build(&construkt_netlist::read_design(netlists)?, None)?;
    let links = Links::build(&index, &graph, &stack);
    let fingerprints = construkt_embed::cell_fingerprints(&library);
    let design = Design {
        index: &index,
        fingerprints: &fingerprints,
        stack: Some(&stack),
        graph: Some(&graph),
        links: Some(&links),
    };

    let mut micros = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let fields: Vec<&str> = line.split('\t').collect();
        let [cell, net, region] = fields[..] else {
            return Err(format!("expected three fields: {line:?}").into());
        };
        let given = |field: &str| (field != "-").then(|| field.to_owned());
        let query = Query {
            like: given(cell).map(Like::Cell),
            net: given(net),
            region: given(region).map(|r| parse_region(&r)).transpose()?,
        };
        let started = Instant::now();
        let results = search(&design, &query, SearchLimits::results(usize::MAX))?;
        micros.push(started.elapsed().as_micros());
        let cells: Vec<_> = results
            .found
            .iter()
            .map(|f| {
                let (lo, hi) = (f.placed.bbox.min(), f.placed.bbox.max());
                json!([
                    f.placed.cell,
                    [lo.x, lo.y, hi.x, hi.y],
                    f.instance.map(|id| &*graph.instance(id).path),
                    f.likeness.as_ref().map(|c| c.score)
                ])
            })
            .collect();
        println!("{}", json!(cells));
    }
    micros.sort_unstable();
    if let Some(slowest) = micros.last() {
        eprintln!(
            "{} searches: median {} us, slowest {slowest} us",
            micros.len(),
            micros[micros.len() / 2]
        );
    }
    Ok(())
}

fn parse_region(text: &str) -> Result<Rect, Box<dyn Error>> {
    let numbers: Vec<i64> = text.split(' ').map(str::parse).collect::<Result<_, _>>()?;
    let [x0, y0, x1, y1] = numbers[..] else {
        return Err(format!("expected four numbers: {text:?}").into());
    };
    Ok(Rect::new(Point::new(x0, y0), Point::new(x1, y1)))
}
