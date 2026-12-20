//! Do look-alike cells find each other? For every cell in a standard-cell
//! library, ranks all other cells by fingerprint similarity and checks
//! whether the closest ones are the same logic function at another drive
//! strength (`nand2_1` should find `nand2_2`, `nand2_4`, ...).
//!
//! The function is read from the cell *name*, which the fingerprints never
//! see, so it is an independent answer key.
//!
//! ```text
//! cargo run --release -p construkt-embed --example families -- layout LIB.gds
//! cargo run --release -p construkt-embed --example families -- netlist CELL.spice...
//! ```
//!
//! Set `FAMILY_DEBUG=nand2_2` to print the five nearest cells, with the
//! similarity of each fingerprint block, for cells whose name contains it.

use std::collections::HashMap;

use construkt_embed::{
    cell_fingerprints, function_name, module_fingerprints, nearest, Fingerprint,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (kind, files) = args
        .split_first()
        .ok_or("usage: families layout|netlist FILE...")?;
    let all: Vec<(String, Fingerprint)> = match kind.as_str() {
        "layout" => {
            let mut out = Vec::new();
            for f in files {
                out.extend(cell_fingerprints(&construkt_gds::read_file(f)?));
            }
            out
        }
        "netlist" => module_fingerprints(&construkt_netlist::read_design(files)?),
        _ => return Err("first argument must be layout or netlist".into()),
    };
    // Only library cells (names with a `__` library prefix) take part.
    let mut cells: Vec<&(String, Fingerprint)> =
        all.iter().filter(|(n, _)| n.contains("__")).collect();
    // Equal scores keep the input order, so fix that order: results then
    // do not depend on the order the files were listed in.
    cells.sort_by(|a, b| a.0.cmp(&b.0));
    let mut family_size: HashMap<&str, usize> = HashMap::new();
    for (name, _) in &cells {
        *family_size.entry(function_name(name)).or_default() += 1;
    }

    let (mut queries, mut top1, mut top5, mut baseline) = (0usize, 0usize, 0usize, 0.0f64);
    let mut misses: Vec<String> = Vec::new();
    for (name, print) in &cells {
        let family = function_name(name);
        let siblings = family_size[family] - 1;
        if siblings == 0 {
            continue;
        }
        queries += 1;
        #[allow(clippy::cast_precision_loss)]
        let chance = siblings as f64 / (cells.len() - 1) as f64;
        baseline += chance;
        let others = cells
            .iter()
            .filter(|(n, _)| n != name)
            .map(|(n, f)| (n.as_str(), f));
        let best = nearest(print, others, 5);
        if std::env::var("FAMILY_DEBUG").is_ok_and(|v| name.contains(&v)) {
            for (n, c) in &best {
                println!("  {name} ~ {n}: {:.3} {:?}", c.score, c.blocks);
            }
        }
        if best
            .first()
            .is_some_and(|(n, _)| function_name(n) == family)
        {
            top1 += 1;
        } else if misses.len() < 10 {
            misses.push(format!(
                "{name} -> {}",
                best.first().map_or("-", |(n, _)| *n)
            ));
        }
        if best.iter().any(|(n, _)| function_name(n) == family) {
            top5 += 1;
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let pct = |n: usize| 100.0 * n as f64 / queries as f64;
    println!("cells: {}  with a sibling: {queries}", cells.len());
    println!("top-1 same function: {top1} ({:.1}%)", pct(top1));
    println!("top-5 contains same function: {top5} ({:.1}%)", pct(top5));
    #[allow(clippy::cast_precision_loss)]
    let chance = 100.0 * baseline / queries as f64;
    println!("random guess, top-1: {chance:.1}%");
    println!("examples of misses: {misses:?}");
    Ok(())
}
