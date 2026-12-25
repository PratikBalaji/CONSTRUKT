//! The `construkt` command line tool.

mod ask;
mod compare;
mod inputs;
mod netlist;
mod search;
mod similar;
mod trace;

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
    /// Summarize a layout (GDSII or OASIS): cells, top cells, element and layer counts.
    Info {
        /// Layout file to read: GDSII or OASIS.
        file: PathBuf,
    },
    /// Find the shapes that touch a region.
    Query {
        /// Layout file to read: GDSII or OASIS.
        file: PathBuf,
        /// Region as x0,y0,x1,y1 in user units (usually micrometers).
        #[arg(long, value_parser = parse_region)]
        region: [f64; 4],
        /// Only these layers, as LAYER/DATATYPE (repeatable). Default: all layers.
        #[arg(long = "layer", value_parser = parse_layer)]
        layers: Vec<Layer>,
        /// Top cell to index. Default: the library's only top cell.
        #[arg(long)]
        top: Option<String>,
        /// Show at most this many results.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Print results as JSON (coordinates in database units) for scripts.
        #[arg(long)]
        json: bool,
    },
    /// Explore a netlist: what is on a net, what a cell connects to, and
    /// how two cells are linked.
    ///
    /// Give Verilog (.v) and/or SPICE (.sp, .spice, .cdl) files. With both,
    /// the Verilog is the design and the SPICE files are its cell library
    /// (pin names and directions). With no question, prints a summary.
    Netlist {
        /// Netlist files to read.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Top module. Default: the only module nothing else instantiates.
        #[arg(long)]
        top: Option<String>,
        /// List every pin on this net.
        #[arg(long, group = "question")]
        net: Option<String>,
        /// List the pins and nets of this instance (hierarchical path).
        #[arg(long, group = "question")]
        instance: Option<String>,
        /// Find nets and instances whose names contain this text.
        #[arg(long, group = "question")]
        find: Option<String>,
        /// Show the shortest chain of nets between two instances.
        #[arg(long, group = "question", num_args = 2, value_names = ["FROM", "TO"])]
        trace: Option<Vec<String>>,
        /// For --trace: do not cross nets with more pins than this (power, clocks).
        #[arg(long, default_value_t = 50)]
        max_fanout: usize,
        /// Show at most this many results.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Find look-alikes: layout cells with the same layer mix, modules
    /// built from the same parts, instances wired the same way, or names
    /// that resemble some text.
    ///
    /// Give layouts (GDSII, OASIS) and/or netlists. Matching uses built-in design
    /// fingerprints: no AI model and no network. Each match shows an
    /// overall score from 0 to 1 and which aspects agreed.
    Similar {
        /// Files to search: layouts (GDSII, OASIS) and/or netlists.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Layout cells shaped like this cell.
        #[arg(long, group = "question", required_unless_present_any = ["module", "instance", "name", "meaning"])]
        cell: Option<String>,
        /// Netlist modules built like this module.
        #[arg(long, group = "question")]
        module: Option<String>,
        /// Instances wired like this instance (hierarchical path).
        #[arg(long, group = "question")]
        instance: Option<String>,
        /// Cells, modules, nets and instances whose names resemble this text.
        #[arg(long, group = "question")]
        name: Option<String>,
        /// Cells, modules and document passages that match this plain-language
        /// description. Needs --text-model.
        #[arg(long, group = "question", requires = "text_model")]
        meaning: Option<String>,
        /// Top module of the netlist design. Default: its only top module.
        #[arg(long)]
        top: Option<String>,
        /// For --instance: ignore nets with more pins than this (power, clocks).
        #[arg(long, default_value_t = 50)]
        max_fanout: usize,
        /// Show at most this many matches.
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[command(flatten)]
        text: TextModelArgs,
    },
    /// Check a layout against its netlist: count every cell type on both
    /// sides and see which top-level labels name nets. With --net, show
    /// where that net's labels sit in the layout.
    ///
    /// Give one layout (GDSII or OASIS) and the netlist files (Verilog,
    /// SPICE, CDL).
    Compare(compare::Settings),
    /// Follow a net through the metal of a layout: every shape it runs
    /// through, across layers, and every cell pin it reaches.
    ///
    /// Needs a layer stack, which says which metals the vias join. With
    /// netlist files too, checks the pins against the netlist.
    Trace(trace::Settings),
    /// Find placed cells by likeness, location and wiring together: "cells
    /// like this one, in this area, on this net".
    ///
    /// Location and wiring decide what is in the answer; likeness decides
    /// the order. Give at least one condition. With netlist files and a
    /// layer stack, results also show which netlist instance each cell is.
    Search(search::Settings),
    /// Ask one question and get facts that each name their source: a line of
    /// the netlist, or a cell, layer and position in the layout.
    ///
    /// Give any layout and netlist files. With both and a layer stack, the
    /// answer combines them.
    Ask(ask::Settings),
    /// Run an MCP server so AI agents can query these designs.
    ///
    /// Give layouts (GDSII, OASIS) and/or netlists (Verilog, SPICE). The agent can
    /// only see the files listed here. Speaks MCP over standard
    /// input/output; add it to your agent's MCP configuration.
    Mcp {
        /// Files to serve. Agents refer to layouts by file name without extension;
        /// all netlist files together form one design.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Top cell to index in every layout. Default: each layout's only top cell.
        #[arg(long)]
        top: Option<String>,
        /// Top module of the netlist design. Default: its only top module.
        #[arg(long)]
        netlist_top: Option<String>,
        /// Which layers connect, for following nets through metal: a built-in
        /// layer stack (sky130) or a file that describes one.
        #[arg(long, value_name = "NAME|FILE")]
        stack: Option<String>,
        #[command(flatten)]
        text: TextModelArgs,
    },
}

/// Where to find the optional local text model.
#[derive(clap::Args)]
struct TextModelArgs {
    /// Folder of a local sentence embedding model (model.onnx, tokenizer.json,
    /// ...) for searching by meaning. Needs a build with --features text-model.
    #[arg(long, value_name = "DIR")]
    text_model: Option<PathBuf>,
    /// ONNX Runtime library to run the text model with. Default: the
    /// `ORT_DYLIB_PATH` environment variable.
    #[arg(long, value_name = "FILE", requires = "text_model")]
    onnxruntime: Option<PathBuf>,
}

impl TextModelArgs {
    fn paths(self) -> Result<Option<construkt_mcp::TextModelPaths>, String> {
        let Some(model_dir) = self.text_model else {
            return Ok(None);
        };
        let onnxruntime = self
            .onnxruntime
            .or_else(|| std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from))
            .ok_or("--text-model needs the ONNX Runtime library: pass --onnxruntime FILE or set ORT_DYLIB_PATH")?;
        Ok(Some(construkt_mcp::TextModelPaths {
            model_dir,
            onnxruntime,
        }))
    }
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
        Command::Netlist {
            files,
            top,
            net,
            instance,
            find,
            trace,
            max_fanout,
            limit,
        } => {
            let design = construkt_netlist::read_design(&files).map_err(|e| e.to_string())?;
            let graph = construkt_graph::Connectivity::build(&design, top.as_deref())
                .map_err(|e| e.to_string())?;
            let question = match (net, instance, find, trace) {
                (Some(n), ..) => netlist::Question::Net(n),
                (_, Some(i), ..) => netlist::Question::Instance(i),
                (_, _, Some(f), _) => netlist::Question::Find(f),
                (_, _, _, Some(t)) => match <[String; 2]>::try_from(t) {
                    Ok([from, to]) => netlist::Question::Trace(from, to),
                    Err(_) => return Err("--trace needs two instance paths".to_owned()),
                },
                _ => netlist::Question::Summary,
            };
            let mut out = netlist::answer(&graph, &question, limit, max_fanout)?;
            if !design.warnings.is_empty() {
                let _ = writeln!(
                    out,
                    "note: {} construct(s) skipped while reading, first: line {}: {}",
                    design.warnings.len(),
                    design.warnings[0].line,
                    design.warnings[0].message
                );
            }
            Ok(out)
        }
        Command::Similar {
            files,
            cell,
            module,
            instance,
            name,
            meaning,
            top,
            max_fanout,
            limit,
            text,
        } => {
            let question = similar::Question::from_flags(cell, module, instance, name, meaning)?;
            let settings = similar::Settings {
                top,
                limit,
                max_fanout,
                text_model: text.paths()?,
            };
            similar::answer(&files, &question, &settings)
        }
        Command::Compare(settings) => compare::answer(&settings),
        Command::Trace(settings) => trace::answer(&settings),
        Command::Ask(settings) => ask::answer(&settings),
        Command::Search(settings) => search::answer(&settings),
        Command::Mcp {
            files,
            top,
            netlist_top,
            stack,
            text,
        } => {
            let options = construkt_mcp::Options {
                layout_top: top,
                netlist_top,
                stack,
                text_model: text.paths()?,
            };
            serve(&files, &options)
        }
    }
}

fn serve(files: &[PathBuf], options: &construkt_mcp::Options) -> Result<String, String> {
    let server = construkt_mcp::load(files, options).map_err(|e| e.to_string())?;
    // Status goes to stderr: stdout carries the MCP protocol.
    eprintln!("construkt: serving {} file(s) over MCP", files.len());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime
        .block_on(construkt_mcp::serve_stdio(server))
        .map_err(|e| e.to_string())?;
    Ok(String::new())
}

fn load(file: &PathBuf) -> Result<Library, String> {
    construkt_oasis::read_layout_file(file).map_err(|e| format!("{}: {e}", file.display()))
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

/// A box in user units.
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
            index.instance_path(&hit.placement),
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
                "instance_path": index.instance_path(&hit.placement),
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
