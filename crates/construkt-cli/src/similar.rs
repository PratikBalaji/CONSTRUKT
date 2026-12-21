//! `construkt similar`: look-alike cells, modules and instances, and
//! fuzzy name search, from the command line.

use std::fmt::Write as _;
use std::path::PathBuf;

use construkt_embed::{
    cell_fingerprints, instance_fingerprint, module_fingerprints, nearest, Comparison, Fingerprint,
    NameMatcher,
};
use construkt_gds::Library;
use construkt_graph::{Connectivity, InstId};
use construkt_netlist::{Format, Netlist};

/// Names scoring below this in `--name` searches are left out.
const MIN_NAME_SCORE: f32 = 0.2;

/// What the user asked to match.
pub enum Question {
    /// Layout cells shaped like this one.
    Cell(String),
    /// Netlist modules built like this one.
    Module(String),
    /// Instances wired like this one.
    Instance(String),
    /// Names that resemble this text.
    Name(String),
    /// Cells, modules and document passages that match this description,
    /// using the optional text model.
    Meaning(String),
}

impl Question {
    /// The question from the command-line flags, of which exactly one is set.
    pub fn from_flags(
        cell: Option<String>,
        module: Option<String>,
        instance: Option<String>,
        name: Option<String>,
        meaning: Option<String>,
    ) -> Result<Self, String> {
        match (cell, module, instance, name, meaning) {
            (Some(c), ..) => Ok(Self::Cell(c)),
            (_, Some(m), ..) => Ok(Self::Module(m)),
            (_, _, Some(i), ..) => Ok(Self::Instance(i)),
            (_, _, _, Some(n), _) => Ok(Self::Name(n)),
            (.., Some(m)) => Ok(Self::Meaning(m)),
            _ => Err("choose --cell, --module, --instance, --name or --meaning".to_owned()),
        }
    }
}

/// Settings shared by every question.
pub struct Settings {
    /// Top module of the netlist design.
    pub top: Option<String>,
    /// Show at most this many matches.
    pub limit: usize,
    /// For instances: nets with more pins than this are ignored as neighbors.
    pub max_fanout: usize,
    /// For `--meaning`: the local text model.
    pub text_model: Option<construkt_mcp::TextModelPaths>,
}

/// The files of a run, split into layouts and one netlist design.
struct Inputs {
    layouts: Vec<(String, Library)>,
    design: Option<Netlist>,
    /// Plain-text documents, only read for `--meaning`.
    documents: Vec<PathBuf>,
}

/// Reads `files` and answers `question` as plain text.
pub fn answer(files: &[PathBuf], question: &Question, s: &Settings) -> Result<String, String> {
    let inputs = read(files)?;
    if let (Some(doc), false) = (
        inputs.documents.first(),
        matches!(question, Question::Meaning(_)),
    ) {
        return Err(format!(
            "{} is a document; documents are only searched with --meaning",
            doc.display()
        ));
    }
    match question {
        Question::Cell(name) => cells(&inputs, name, s.limit),
        Question::Module(name) => modules(netlist(&inputs)?, name, s.limit),
        Question::Instance(path) => {
            let graph = connect(netlist(&inputs)?, s)?;
            instances(&graph, path, s.limit, s.max_fanout)
        }
        Question::Name(text) => Ok(names(&inputs, text, s)),
        Question::Meaning(text) => meaning(&inputs, text, s),
    }
}

fn read(files: &[PathBuf]) -> Result<Inputs, String> {
    let (documents, files): (Vec<&PathBuf>, Vec<&PathBuf>) =
        files.iter().partition(|p| construkt_mcp::is_document(p));
    let (netlists, layouts): (Vec<&PathBuf>, Vec<&PathBuf>) = files
        .into_iter()
        .partition(|p| Format::from_path(p).is_some());
    let layouts = layouts
        .into_iter()
        .map(|path| {
            let library = construkt_oasis::read_layout_file(path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let name = path.file_stem().map_or_else(
                || path.display().to_string(),
                |s| s.to_string_lossy().into(),
            );
            Ok((name, library))
        })
        .collect::<Result<_, String>>()?;
    let design = if netlists.is_empty() {
        None
    } else {
        Some(construkt_netlist::read_design(&netlists).map_err(|e| e.to_string())?)
    };
    Ok(Inputs {
        layouts,
        design,
        documents: documents.into_iter().cloned().collect(),
    })
}

fn netlist(inputs: &Inputs) -> Result<&Netlist, String> {
    inputs
        .design
        .as_ref()
        .ok_or_else(|| "this question needs netlist files (.v, .sp, .cdl, ...)".to_owned())
}

fn connect(design: &Netlist, s: &Settings) -> Result<Connectivity, String> {
    Connectivity::build(design, s.top.as_deref()).map_err(|e| e.to_string())
}

fn cells(inputs: &Inputs, name: &str, limit: usize) -> Result<String, String> {
    if inputs.layouts.is_empty() {
        return Err("--cell needs layout files (GDSII or OASIS)".to_owned());
    }
    // Every cell of every layout, labeled "layout:cell" when there are
    // several. The query is the first cell with that name; only that one
    // entry is left out of the candidates.
    let several = inputs.layouts.len() > 1;
    let mut all: Vec<(String, Fingerprint)> = Vec::new();
    let mut query = None;
    for (layout, library) in &inputs.layouts {
        for (cell, fingerprint) in cell_fingerprints(library) {
            if query.is_none() && cell == name {
                query = Some(fingerprint);
                continue;
            }
            let label = if several {
                format!("{layout}:{cell}")
            } else {
                cell
            };
            all.push((label, fingerprint));
        }
    }
    let query = query.ok_or_else(|| format!("no layout cell named {name:?}; try --name"))?;
    let best = nearest(&query, all.iter().map(|(l, f)| (l.as_str(), f)), limit);
    Ok(report(
        &format!("layout cells shaped like {name}"),
        &query,
        best,
    ))
}

fn modules(design: &Netlist, name: &str, limit: usize) -> Result<String, String> {
    let all = module_fingerprints(design);
    let query = all
        .iter()
        .find(|(m, _)| m == name)
        .map(|(_, f)| f)
        .ok_or_else(|| {
            if design.modules.iter().any(|m| m.name == name) {
                format!("module {name:?} has no instances inside, so there is nothing to compare")
            } else {
                format!("no module named {name:?}; try --name")
            }
        })?;
    let best = nearest(
        query,
        all.iter()
            .filter(|(m, _)| m != name)
            .map(|(m, f)| (m.as_str(), f)),
        limit,
    );
    Ok(report(&format!("modules built like {name}"), query, best))
}

fn instances(
    g: &Connectivity,
    path: &str,
    limit: usize,
    max_fanout: usize,
) -> Result<String, String> {
    let id = g
        .instance_id(path)
        .ok_or_else(|| format!("no instance named {path:?}; try --name"))?;
    let query = instance_fingerprint(g, id, max_fanout);
    let candidates: Vec<(InstId, Fingerprint)> = g
        .instance_ids()
        .filter(|&other| other != id)
        .map(|other| (other, instance_fingerprint(g, other, max_fanout)))
        .collect();
    let best: Vec<(String, Comparison)> =
        nearest(&query, candidates.iter().map(|(i, f)| (*i, f)), limit)
            .into_iter()
            .map(|(i, c)| {
                let leaf = g.instance(i);
                (format!("{} ({})", leaf.path, leaf.master), c)
            })
            .collect();
    Ok(report(
        &format!("instances wired like {path}"),
        &query,
        best,
    ))
}

fn names(inputs: &Inputs, text: &str, s: &Settings) -> String {
    let matcher = NameMatcher::new(text);
    let mut found: Vec<(f32, String, String)> = Vec::new();
    let mut collect = |kind: String, names: Vec<&str>| {
        for (name, score) in matcher.best(names, s.limit, MIN_NAME_SCORE) {
            found.push((score, kind.clone(), name.to_owned()));
        }
    };
    for (layout, library) in &inputs.layouts {
        let cells = library.cells.iter().map(|c| c.name.as_str()).collect();
        collect(format!("cell in {layout}"), cells);
    }
    // Nets and instances need the design flattened from one top module. A
    // plain cell library has many modules and no single top, so module
    // names are still searched and the rest is skipped with a note.
    let mut note = None;
    if let Some(design) = &inputs.design {
        collect(
            "module".to_owned(),
            design.modules.iter().map(|m| m.name.as_str()).collect(),
        );
        match connect(design, s) {
            Ok(graph) => {
                collect(
                    "net".to_owned(),
                    graph.nets().iter().map(|n| n.name.as_str()).collect(),
                );
                collect(
                    "instance".to_owned(),
                    graph.instances().iter().map(|l| l.path.as_str()).collect(),
                );
            }
            Err(e) => note = Some(format!("note: nets and instances not searched: {e}")),
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.2.len().cmp(&b.2.len())));
    found.truncate(s.limit);

    let mut out = String::new();
    let _ = writeln!(out, "{} name(s) resembling {text:?}", found.len());
    for (score, kind, name) in &found {
        let _ = writeln!(out, "  {score:.3}  {kind:<14} {name}");
    }
    if let Some(note) = note {
        let _ = writeln!(out, "{note}");
    }
    out
}

#[cfg(feature = "text-model")]
fn meaning(inputs: &Inputs, text: &str, s: &Settings) -> Result<String, String> {
    use construkt_text::{design_items, docs, Catalog, TextModel};

    let paths = s
        .text_model
        .as_ref()
        .ok_or("--meaning needs a local text model: pass --text-model DIR")?;
    let model = TextModel::load(&paths.model_dir, &paths.onnxruntime).map_err(|e| e.to_string())?;
    let modules = inputs.design.as_ref().map_or(&[][..], |d| &d.modules[..]);
    let mut items = design_items(
        inputs
            .layouts
            .iter()
            .map(|(name, lib)| (name.as_str(), lib)),
        modules,
    );
    for path in &inputs.documents {
        items.extend(docs::read_document(path).map_err(|e| e.to_string())?);
    }
    let catalog = Catalog::build(&model, items).map_err(|e| e.to_string())?;
    let best = catalog
        .search(&model, text, s.limit)
        .map_err(|e| e.to_string())?;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "closest in meaning to {text:?} ({} searched)",
        catalog.len()
    );
    for (item, score) in best {
        let place = item
            .line
            .map_or_else(|| item.source.clone(), |l| format!("{}:{l}", item.source));
        let _ = writeln!(
            out,
            "  {score:.3}  {:<12} {}  [{place}]",
            item.kind, item.name
        );
    }
    Ok(out)
}

#[cfg(not(feature = "text-model"))]
fn meaning(_inputs: &Inputs, _text: &str, s: &Settings) -> Result<String, String> {
    if s.text_model.is_none() {
        return Err("--meaning needs a local text model: pass --text-model DIR".to_owned());
    }
    Err(
        "this construkt was built without the text model; reinstall with \
         --features text-model"
            .to_owned(),
    )
}

/// Formats matches with their overall score and a per-aspect breakdown.
fn report<K: AsRef<str>>(title: &str, query: &Fingerprint, best: Vec<(K, Comparison)>) -> String {
    let aspects: Vec<&str> = query.blocks.iter().map(|b| b.name).collect();
    let mut out = String::new();
    let _ = writeln!(out, "{title} (compared on: {})", aspects.join(", "));
    if best.is_empty() {
        let _ = writeln!(out, "  nothing else to compare against");
    }
    for (name, c) in best {
        let parts: Vec<String> = c
            .blocks
            .iter()
            .map(|(aspect, score)| format!("{aspect} {score:.2}"))
            .collect();
        let _ = writeln!(
            out,
            "  {:.3}  {}  [{}]",
            c.score,
            name.as_ref(),
            parts.join(", ")
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../construkt-mcp/tests/fixtures")
            .join(name)
    }

    fn ask(question: &Question) -> Result<String, String> {
        let settings = Settings {
            top: None,
            limit: 10,
            max_fanout: 50,
            text_model: None,
        };
        answer(&[fixture("counter.v")], question, &settings)
    }

    #[test]
    fn finds_look_alike_instances_and_names() {
        let wired = ask(&Question::Instance("q_reg_0_".into())).unwrap();
        let first = wired.lines().nth(1).unwrap();
        assert!(
            first.contains("q_reg_1_ (sky130_fd_sc_hd__dfrtp_1)"),
            "{wired}"
        );

        let names = ask(&Question::Name("qreg 1".into())).unwrap();
        assert!(
            names.lines().nth(1).unwrap().ends_with("q_reg_1_"),
            "{names}"
        );
    }

    #[test]
    fn names_in_a_library_without_one_top() {
        let settings = Settings {
            top: None,
            limit: 10,
            max_fanout: 50,
            text_model: None,
        };
        // Two independent cells: no single top module.
        let dir = std::env::temp_dir().join(format!("construkt-similar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lib = dir.join("lib.cdl");
        std::fs::write(
            &lib,
            ".SUBCKT inv_1 A Y\nM1 Y A 0 0 nfet\n.ENDS\n.SUBCKT buf_1 A X\nM1 X A 0 0 nfet\n.ENDS\n",
        )
        .unwrap();
        let found = answer(&[lib], &Question::Name("inv 1".into()), &settings).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(found.contains("module         inv_1"), "{found}");
        assert!(
            found.contains("note: nets and instances not searched"),
            "{found}"
        );
    }

    #[test]
    fn documents_and_meaning_need_the_text_model() {
        let err = ask(&Question::Meaning("reset".into())).unwrap_err();
        assert!(err.contains("--text-model"), "{err}");
        let settings = Settings {
            top: None,
            limit: 10,
            max_fanout: 50,
            text_model: None,
        };
        let readme = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../README.md");
        let err = answer(&[readme], &Question::Name("x".into()), &settings).unwrap_err();
        assert!(err.contains("only searched with --meaning"), "{err}");
    }

    #[test]
    fn explains_what_is_missing() {
        let err = ask(&Question::Cell("INV".into())).unwrap_err();
        assert!(err.contains("GDSII"), "{err}");
        let err = ask(&Question::Module("nope".into())).unwrap_err();
        assert!(err.contains("try --name"), "{err}");
        let alone = ask(&Question::Module("counter".into())).unwrap();
        assert!(alone.contains("nothing else to compare against"), "{alone}");
    }
}
