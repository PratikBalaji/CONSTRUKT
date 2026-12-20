//! Prints every leaf pin of a design as `instance<TAB>pin<TAB>net`, for
//! comparing CONSTRUKT's connectivity with another tool's.
//!
//! `cargo run --release -p construkt-graph --example dump_pins -- [--top NAME] FILE...`

use std::io::{BufWriter, Write as _};

use construkt_graph::Connectivity;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let top = match args.iter().position(|a| a == "--top") {
        Some(i) if i + 1 < args.len() => {
            let name = args.remove(i + 1);
            args.remove(i);
            Some(name)
        }
        _ => None,
    };
    let netlist = construkt_netlist::read_design(&args)?;
    let graph = Connectivity::build(&netlist, top.as_deref())?;
    let mut out = BufWriter::new(std::io::stdout().lock());
    for leaf in graph.instances() {
        for pin in &leaf.pins {
            writeln!(
                out,
                "{}\t{}\t{}",
                leaf.path,
                pin.pin,
                graph.net(pin.net).name
            )?;
        }
    }
    Ok(())
}
