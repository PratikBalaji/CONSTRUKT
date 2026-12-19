//! Builds the connectivity graph of netlist files and prints statistics.
//!
//! `cargo run --release -p construkt-graph --example stats -- FILE...`

use std::time::Instant;

use construkt_graph::{Connectivity, Direction};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let start = Instant::now();
    let netlist = construkt_netlist::read_design(&paths)?;
    let parse_ms = start.elapsed().as_millis();
    let start = Instant::now();
    let graph = Connectivity::build(&netlist, None)?;
    let build_ms = start.elapsed().as_millis();

    let pins = graph.instances().iter().flat_map(|l| &l.pins);
    let known = pins
        .clone()
        .filter(|p| p.direction != Direction::Unknown)
        .count();
    println!("top: {}", graph.top());
    println!("instances: {}", graph.instances().len());
    println!("nets: {}", graph.nets().len());
    println!("pins: {} ({known} with known direction)", pins.count());
    if let Some(net) = graph.nets().iter().max_by_key(|n| n.pins.len()) {
        println!("largest net: {} ({} pins)", net.name, net.pins.len());
    }
    println!("warnings: {}", netlist.warnings.len());
    println!("parse_ms: {parse_ms}");
    println!("build_ms: {build_ms}");
    Ok(())
}
