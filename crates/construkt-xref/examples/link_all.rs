//! Matches netlist instances with placed cells and prints every match, for
//! checking against the placement file (`benchmarks/xref/links.py`).
//!
//! ```sh
//! cargo run --release -p construkt-xref --example link_all -- STACK LAYOUT NETLIST...
//! ```
//!
//! Each line has the instance's path, its cell type, and the box around the
//! matched cell (`x0 y0 x1 y1`, database units), separated by tabs.

use std::error::Error;
use std::path::Path;
use std::time::Instant;

use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::{Links, Stack};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [stack, layout, netlists @ ..] = &args[..] else {
        return Err("usage: link_all STACK LAYOUT NETLIST...".into());
    };
    let stack = Stack::load(stack)?;
    let library = construkt_oasis::read_layout_file(Path::new(layout))?;
    let top = library.top_cells()[0].name.clone();
    let index = LayoutIndex::build(&library, &top)?;
    let graph = Connectivity::build(&construkt_netlist::read_design(netlists)?, None)?;

    let started = Instant::now();
    let links = Links::build(&index, &graph, &stack);
    eprintln!(
        "matched {} of {} wired instances ({} conflicts) in {} ms",
        links.len(),
        links.wired_instances,
        links.conflicts,
        started.elapsed().as_millis()
    );
    for id in graph.instance_ids() {
        let Some(placed) = links.placement(id).and_then(|p| index.placed(p)) else {
            continue;
        };
        let (lo, hi) = (placed.bbox.min(), placed.bbox.max());
        println!(
            "{}\t{}\t{} {} {} {}",
            graph.instance(id).path,
            placed.cell,
            lo.x,
            lo.y,
            hi.x,
            hi.y
        );
    }
    Ok(())
}
