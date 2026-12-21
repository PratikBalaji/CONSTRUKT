//! Can a plain-language description find the right cell? For every cell
//! family in a SkyWater-style library, the library's own one-line
//! description (`definition.json`, such as "2-input NAND.") is used as the
//! question, and every cell of the library, described by CONSTRUKT from
//! its CDL netlist, is a candidate. A hit is a cell of that family in the
//! top 1 or top 5. For comparison, the same questions are run through the
//! built-in fuzzy name matcher, which needs no model.
//!
//! ```text
//! cargo run --release -p construkt-text --example describe_eval -- \
//!     MODEL_DIR libonnxruntime.so sky130_fd_sc_hd/cells
//! ```

// Percentages of a few hundred questions: precision loss cannot matter.
#![allow(clippy::cast_precision_loss)]

use std::path::{Path, PathBuf};

use construkt_embed::{function_name, NameMatcher};
use construkt_text::{design_items, Catalog, TextModel};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [model_dir, runtime, cells] = &args[..] else {
        return Err("usage: describe_eval MODEL_DIR ONNXRUNTIME CELLS_DIR".into());
    };
    let (questions, cdl) = library(cells)?;
    let netlist = construkt_netlist::read_design(&cdl)?;
    let mut modules = netlist.modules;
    modules.sort_by(|a, b| a.name.cmp(&b.name));
    let items = design_items([], &modules);
    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();

    let model = TextModel::load(model_dir, runtime)?;
    let catalog = Catalog::build(&model, items.clone())?;
    let texts: Vec<&str> = questions.iter().map(|(_, q)| q.as_str()).collect();
    let vectors = model.embed(&texts)?;

    let (mut model_hits, mut name_hits) = ([0usize; 2], [0usize; 2]);
    let mut chance = 0.0;
    let mut misses = Vec::new();
    for ((family, question), vector) in questions.iter().zip(&vectors) {
        let size = names.iter().filter(|n| function_name(n) == family).count();
        let p = size as f64 / names.len() as f64;
        chance += p;
        let best: Vec<&str> = catalog
            .nearest(vector, 5)
            .iter()
            .map(|(item, _)| item.name.as_str())
            .collect();
        score(&mut model_hits, family, &best);
        if best.first().is_none_or(|n| function_name(n) != family) && misses.len() < 8 {
            misses.push(format!("{question:?} -> {}", best.first().unwrap_or(&"-")));
        }
        let by_name: Vec<&str> = NameMatcher::new(question)
            .best(names.iter().copied(), 5, 0.0)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        score(&mut name_hits, family, &by_name);
    }
    let pct = |n: usize| 100.0 * n as f64 / questions.len() as f64;
    println!(
        "questions: {}  candidates: {}",
        questions.len(),
        names.len()
    );
    println!(
        "text model:   top-1 {:.1}%  top-5 {:.1}%",
        pct(model_hits[0]),
        pct(model_hits[1])
    );
    println!(
        "fuzzy names:  top-1 {:.1}%  top-5 {:.1}%",
        pct(name_hits[0]),
        pct(name_hits[1])
    );
    println!(
        "random guess: top-1 {:.1}%",
        100.0 * chance / questions.len() as f64
    );
    println!("examples of misses: {misses:?}");
    Ok(())
}

fn score(hits: &mut [usize; 2], family: &str, best: &[&str]) {
    if best.first().is_some_and(|n| function_name(n) == family) {
        hits[0] += 1;
    }
    if best.iter().any(|n| function_name(n) == family) {
        hits[1] += 1;
    }
}

/// (family, description) for each family that has CDL cells, and all CDL files.
type Library = (Vec<(String, String)>, Vec<PathBuf>);

fn library(cells: &Path) -> Result<Library, Box<dyn std::error::Error>> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(cells)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let (mut questions, mut cdl) = (Vec::new(), Vec::new());
    for dir in dirs {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "cdl"))
            .collect();
        let Ok(definition) = std::fs::read(dir.join("definition.json")) else {
            continue;
        };
        let json: serde_json::Value = serde_json::from_slice(&definition)?;
        let (Some(name), Some(description)) = (
            json.get("name").and_then(|v| v.as_str()),
            json.get("description").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        if files.is_empty() || description.trim().is_empty() {
            continue;
        }
        files.sort();
        questions.push((name.to_owned(), description.trim().to_owned()));
        cdl.extend(files);
    }
    Ok((questions, cdl))
}
