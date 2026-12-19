//! The `construkt` command line tool.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;

use clap::{Parser, Subcommand};
use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Element, Library, Units};
use construkt_index::{Geometry, LayoutIndex};

/// Retrieval over native chip design data.
#[derive(Parser)]
#[command(name = "construkt", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Summarize a GDSII layout: cells, top cells, element and layer counts.
    Info {
        /// GDSII file to read.
        file: PathBuf,
    },
    /// Find the shapes that touch a region.
    Query {
        /// GDSII file to read.
        file: PathBuf,
        /// Region as x0,y0,x1,y1 in user units (usually micrometers).
        #[arg(long, value_parser = parse_region)]
        region: [f64; 4],
        /// Only these layers, as LAYER/DATATYPE (repeatable). Default: all layers.
        #[arg(long = "layer", value_parser = parse_layer)]
        layers: Vec<Layer>,
        /// Top cell to flatten. Default: the library's only top cell.
        #[arg(long)]
        top: Option<String>,
        /// Show at most this many results.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Print results as JSON (coordinates in database units) for scripts.
        #[arg(long)]
        json: bool,
    },
    /// Run an MCP server so AI agents can query these layouts.
    ///
    /// The agent can only see the files listed here. Speaks MCP over
    /// standard input/output; add it to your agent's MCP configuration.
    Mcp {
        /// GDSII files to serve. Agents refer to them by file name without extension.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Top cell to flatten in every file. Default: each file's only top cell.
        #[arg(long)]
        top: Option<String>,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<String, String> {
    match cli.command {
        Command::Info { file } => Ok(summarize(&load(&file)?)),
        Command::Query {
            file,
            region,
            layers,
            top,
            limit,
            json,
        } => {
            let library = load(&file)?;
            let top = match top {
                Some(name) => name,
                None => single_top(&library)?,
            };
            let index = LayoutIndex::build(&library, &top).map_err(|e| e.to_string())?;
            let region = to_db_rect(region, library.units);
            let layers = (!layers.is_empty()).then_some(layers.as_slice());
            if json {
                Ok(json_hits(&index, region, layers, limit))
            } else {
                Ok(report_hits(&index, region, layers, limit))
            }
        }
        Command::Mcp { files, top } => {
            let server =
                construkt_mcp::load_layouts(&files, top.as_deref()).map_err(|e| e.to_string())?;
            // Status goes to stderr: stdout carries the MCP protocol.
            eprintln!("construkt: serving {} layout(s) over MCP", files.len());
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            runtime
                .block_on(construkt_mcp::serve_stdio(server))
                .map_err(|e| e.to_string())?;
            Ok(String::new())
        }
    }
}

fn load(file: &PathBuf) -> Result<Library, String> {
    construkt_gds::read_file(file).map_err(|e| format!("{}: {e}", file.display()))
}

fn single_top(library: &Library) -> Result<String, String> {
    match library.top_cells()[..] {
        [only] => Ok(only.name.clone()),
        [] => Err("the library has no top cell".to_owned()),
        ref many => Err(format!(
            "the library has {} top cells ({}); choose one with --top",
            many.len(),
            many.iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn parse_layer(s: &str) -> Result<Layer, String> {
    let (layer, datatype) = s.split_once('/').unwrap_or((s, "0"));
    let num = |v: &str| u16::from_str(v.trim()).map_err(|_| format!("invalid layer {s:?}"));
    Ok(Layer {
        layer: num(layer)?,
        datatype: num(datatype)?,
    })
}

fn parse_region(s: &str) -> Result<[f64; 4], String> {
    let values: Vec<f64> = s
        .split(',')
        .map(|v| f64::from_str(v.trim()))
        .collect::<Result<_, _>>()
        .map_err(|_| format!("invalid region {s:?}; expected x0,y0,x1,y1"))?;
    <[f64; 4]>::try_from(values).map_err(|_| format!("region {s:?} needs exactly 4 numbers"))
}

/// User units to database units, rounded to the nearest unit.
#[allow(clippy::cast_possible_truncation)]
fn to_db(value: f64, units: Units) -> i64 {
    (value / units.user_units_per_db_unit).round() as i64
}

/// Formats database units as user units, with just enough decimals for one
/// database unit (3 decimals for 1 nm in µm) and no trailing zeros.
fn to_user(value: i64, units: Units) -> String {
    let step = units.user_units_per_db_unit.abs();
    // Small, positive and finite for any real unit setting; clamp the rest.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let decimals = if step > 0.0 && step < 1.0 {
        (-step.log10()).ceil().min(12.0) as usize
    } else {
        0
    };
    #[allow(clippy::cast_precision_loss)]
    let text = format!("{:.decimals$}", value as f64 * step);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

fn to_db_rect([x0, y0, x1, y1]: [f64; 4], units: Units) -> Rect {
    Rect::new(
        Point::new(to_db(x0, units), to_db(y0, units)),
        Point::new(to_db(x1, units), to_db(y1, units)),
    )
}

fn report_hits(
    index: &LayoutIndex,
    region: Rect,
    layers: Option<&[Layer]>,
    limit: usize,
) -> String {
    let units = index.units();
    let hits = index.query(region, layers);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} shape(s) in top cell {} touch the region",
        hits.len(),
        index.top()
    );
    for hit in hits.iter().take(limit) {
        let (lo, hi) = (hit.shape.bbox.min(), hit.shape.bbox.max());
        let kind = match &hit.shape.geometry {
            Geometry::Polygon(_) => "polygon".to_owned(),
            Geometry::Wire { width, .. } => format!("wire w={}", to_user(*width, units)),
            Geometry::Label { text, .. } => format!("label {text:?}"),
        };
        let _ = writeln!(
            out,
            "  {:>5}/{:<5} {kind:<16} ({}, {})..({}, {})  {}",
            hit.shape.layer.layer,
            hit.shape.layer.datatype,
            to_user(lo.x, units),
            to_user(lo.y, units),
            to_user(hi.x, units),
            to_user(hi.y, units),
            index.instance_path(hit.placement),
        );
    }
    if hits.len() > limit {
        let _ = writeln!(out, "  ... {} more (raise --limit)", hits.len() - limit);
    }
    out
}

/// Machine-readable query results: exact database-unit coordinates.
fn json_hits(index: &LayoutIndex, region: Rect, layers: Option<&[Layer]>, limit: usize) -> String {
    let hits = index.query(region, layers);
    let shapes: Vec<serde_json::Value> = hits
        .iter()
        .take(limit)
        .map(|hit| {
            let (lo, hi) = (hit.shape.bbox.min(), hit.shape.bbox.max());
            let (kind, text) = match &hit.shape.geometry {
                Geometry::Polygon(_) => ("polygon", None),
                Geometry::Wire { .. } => ("wire", None),
                Geometry::Label { text, .. } => ("label", Some(text.as_str())),
            };
            serde_json::json!({
                "layer": [hit.shape.layer.layer, hit.shape.layer.datatype],
                "kind": kind,
                "bbox": [lo.x, lo.y, hi.x, hi.y],
                "text": text,
                "cell": hit.cell,
                "instance_path": index.instance_path(hit.placement),
            })
        })
        .collect();
    let out = serde_json::json!({
        "top": index.top(),
        "region": [region.min().x, region.min().y, region.max().x, region.max().y],
        "total": hits.len(),
        "shapes": shapes,
    });
    format!("{out}\n")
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
    let _ = writeln!(
        out,
        "Layers (shapes defined per cell, before expanding references):"
    );
    for (layer, n) in &layers {
        let _ = writeln!(out, "  {:>5}/{:<5} {n}", layer.layer, layer.datatype);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use construkt_gds::{Boundary, Cell, Reference, Transform};

    fn demo() -> Library {
        let mut leaf = Cell::new("LEAF");
        leaf.elements.push(Element::Boundary(Boundary {
            layer: Layer {
                layer: 1,
                datatype: 0,
            },
            points: vec![
                Point::new(0, 0),
                Point::new(1000, 0),
                Point::new(1000, 1000),
            ],
        }));
        let mut top = Cell::new("TOP");
        top.elements.push(Element::Ref(Reference {
            cell: "LEAF".to_owned(),
            origin: Point::new(0, 0),
            transform: Transform::IDENTITY,
        }));
        let mut library = Library::new("demo", Units::default());
        library.cells = vec![leaf, top];
        library
    }

    #[test]
    fn summary_lists_cells_and_layers() {
        let report = summarize(&demo());
        assert!(report.contains("Cells:     2"));
        assert!(report.contains("Top cells: TOP"));
        assert!(report.contains("1 polygons"));
        assert!(report.contains("1/0"));
    }

    #[test]
    fn query_report_uses_user_units() {
        let library = demo();
        let index = LayoutIndex::build(&library, "TOP").unwrap();
        let region = to_db_rect([0.9, 0.1, 2.0, 0.2], library.units);
        let report = report_hits(&index, region, None, 10);
        assert!(report.starts_with("1 shape(s)"), "{report}");
        assert!(report.contains("(0, 0)..(1, 1)"), "{report}");
        assert!(report.contains("TOP/LEAF#e0"), "{report}");
    }

    #[test]
    fn json_report_is_machine_readable() {
        let library = demo();
        let index = LayoutIndex::build(&library, "TOP").unwrap();
        let region = Rect::new(Point::new(900, 100), Point::new(2000, 200));
        let out: serde_json::Value =
            serde_json::from_str(&json_hits(&index, region, None, 10)).unwrap();
        assert_eq!(out["total"], 1);
        assert_eq!(
            out["shapes"][0]["bbox"],
            serde_json::json!([0, 0, 1000, 1000])
        );
        assert_eq!(out["shapes"][0]["instance_path"], "TOP/LEAF#e0");
    }

    #[test]
    fn parses_layers_and_regions() {
        assert_eq!(
            parse_layer("68/20").unwrap(),
            Layer {
                layer: 68,
                datatype: 20
            }
        );
        assert_eq!(parse_layer("5").unwrap().datatype, 0);
        assert!(parse_layer("x/1").is_err());
        let region = parse_region("0,0,1.5,2").unwrap();
        assert_eq!(
            region.map(f64::to_bits),
            [0.0, 0.0, 1.5, 2.0].map(f64::to_bits)
        );
        assert!(parse_region("0,0,1").is_err());
    }

    #[test]
    fn formats_user_units_without_float_noise() {
        let units = Units::default();
        assert_eq!(to_user(1380, units), "1.38");
        assert_eq!(to_user(-5, units), "-0.005");
        assert_eq!(to_user(2000, units), "2");
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
