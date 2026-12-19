//! The `construkt` command line tool.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;

use construkt_core::Layer;
use construkt_gds::{Element, Library};

const USAGE: &str = "\
construkt: retrieval over native chip design data

Usage:
  construkt info <file.gds>   Summarize a GDSII layout
  construkt --version         Print the version
  construkt --help            Print this help
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["info", path] => match construkt_gds::read_file(path) {
            Ok(library) => {
                print!("{}", summarize(&library));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {path}: {e}");
                ExitCode::FAILURE
            }
        },
        ["--version" | "-V"] => {
            println!("construkt {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--help" | "-h"] => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[derive(Default)]
struct Counts {
    boundaries: usize,
    paths: usize,
    boxes: usize,
    texts: usize,
    refs: usize,
    arrays: usize,
}

/// Builds the human-readable report printed by `construkt info`.
fn summarize(library: &Library) -> String {
    let mut counts = Counts::default();
    let mut layers: BTreeMap<Layer, usize> = BTreeMap::new();
    for element in library.cells.iter().flat_map(|c| &c.elements) {
        match element {
            Element::Boundary(_) => counts.boundaries += 1,
            Element::Path(_) => counts.paths += 1,
            Element::Box(_) => counts.boxes += 1,
            Element::Text(_) => counts.texts += 1,
            Element::Ref(_) => counts.refs += 1,
            Element::Array(_) => counts.arrays += 1,
        }
        if let Some(layer) = element.layer() {
            *layers.entry(layer).or_default() += 1;
        }
    }

    let tops: Vec<&str> = library
        .top_cells()
        .iter()
        .map(|c| c.name.as_str())
        .collect();

    let mut out = String::new();
    // Writing to a String cannot fail.
    let _ = writeln!(out, "Library:   {}", library.name);
    let _ = writeln!(
        out,
        "Units:     1 database unit = {} m ({} user units)",
        library.units.meters_per_db_unit, library.units.user_units_per_db_unit
    );
    let _ = writeln!(out, "Cells:     {}", library.cells.len());
    let _ = writeln!(out, "Top cells: {}", tops.join(", "));
    let _ = writeln!(
        out,
        "Elements:  {} polygons, {} paths, {} boxes, {} labels, {} references, {} arrays",
        counts.boundaries, counts.paths, counts.boxes, counts.texts, counts.refs, counts.arrays
    );
    let _ = writeln!(out, "Layers:");
    for (layer, n) in &layers {
        let _ = writeln!(out, "  {:>5}/{:<5} {n} shapes", layer.layer, layer.datatype);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use construkt_core::Point;
    use construkt_gds::{Boundary, Cell, Reference, Transform, Units};

    #[test]
    fn summary_lists_cells_and_layers() {
        let mut leaf = Cell::new("LEAF");
        leaf.elements.push(Element::Boundary(Boundary {
            layer: Layer {
                layer: 1,
                datatype: 0,
            },
            points: vec![Point::new(0, 0), Point::new(1, 0), Point::new(1, 1)],
        }));
        let mut top = Cell::new("TOP");
        top.elements.push(Element::Ref(Reference {
            cell: "LEAF".to_owned(),
            origin: Point::new(0, 0),
            transform: Transform::IDENTITY,
        }));
        let mut library = Library::new("demo", Units::default());
        library.cells = vec![leaf, top];

        let report = summarize(&library);
        assert!(report.contains("Cells:     2"));
        assert!(report.contains("Top cells: TOP"));
        assert!(report.contains("1 polygons"));
        assert!(report.contains("1/0"));
    }
}
