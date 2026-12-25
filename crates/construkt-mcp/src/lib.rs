//! An [MCP](https://modelcontextprotocol.io) server that lets AI agents
//! query chip designs through CONSTRUKT.
//!
//! The server is started with a fixed list of layout (GDSII, OASIS) and netlist
//! (Verilog, SPICE) files. Agents refer to layouts by a short name (the file
//! stem) and can never ask the server to open another path. All netlist
//! files together form one design. All tools are read-only and results are
//! capped in size.
//!
//! The tool to start with:
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `gather_facts` | Everything known about one net, instance, cell, place or connection, each fact with its source |
//!
//! Layout tools:
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `list_layouts` | Which designs are loaded, their top cell, size and layers |
//! | `list_cells` | The blocks (cells) in a design |
//! | `describe_cell` | What one block contains and which blocks it uses |
//! | `query_region` | Which shapes touch a region, with exact geometry and instance paths |
//! | `find_labels` | Where a text label (pin or net name) appears |
//!
//! Netlist tools:
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `netlist_summary` | The design's top module, size, pins and most used cells |
//! | `describe_net` | Every pin on a net, and which ones drive it |
//! | `describe_instance` | A cell's pins and the net on each |
//! | `find_nets` / `find_instances` | Nets or cells whose name contains some text |
//! | `trace_connection` | The shortest chain of nets linking two cells |
//!
//! Tools that link the two:
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `compare_layout_netlist` | Do both sides hold the same cells and net names? |
//! | `locate_net` | Where a net is labeled in the layout |
//! | `trace_metal` | Every shape and cell pin on a net, followed through metal and vias |
//! | `search_design` | Placed cells by likeness, location and wiring together |
//!
//! Similarity tools (the catalog):
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `similar_cells` | Layout cells that look like a given cell |
//! | `similar_modules` | Netlist modules or subcircuits built like a given one |
//! | `similar_instances` | Cells in the netlist that sit in similar surroundings |
//! | `fuzzy_find` | Cells, modules, nets and instances whose names resemble some text |
//!
//! With the optional `text-model` feature and a local model folder
//! ([`Options::text_model`]), one more tool is offered:
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `search_by_meaning` | Cells, modules and document passages that match a plain-language description |

mod answer_tools;
#[cfg(feature = "text-model")]
mod meaning_tools;
mod netlist_tools;
mod search_tools;
mod similarity_tools;
mod tools;
mod xref_tools;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use construkt_embed::Fingerprint;
use construkt_gds::Library;
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_netlist::{Format, Warning};
use construkt_xref::Stack;
use rmcp::ServiceExt as _;

pub use tools::Server;

/// A design loaded at startup.
#[derive(Debug)]
pub(crate) struct Layout {
    pub path: PathBuf,
    pub library: Library,
    pub index: LayoutIndex,
    /// One similarity fingerprint per cell, in library order.
    pub fingerprints: Vec<(String, Fingerprint)>,
}

/// The netlist design loaded at startup: all netlist files, joined.
#[derive(Debug)]
pub(crate) struct Design {
    pub files: Vec<String>,
    pub graph: Connectivity,
    pub warnings: Vec<Warning>,
    /// Names of all module definitions, for fuzzy search.
    pub module_names: Vec<String>,
    /// One similarity fingerprint per module that has contents.
    pub module_fingerprints: Vec<(String, Fingerprint)>,
}

/// Choices for [`load`].
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Top cell to index in every layout. Default: each layout's only top cell.
    pub layout_top: Option<String>,
    /// Top module of the netlist design. Default: its only top module.
    pub netlist_top: Option<String>,
    /// The layer stack for `trace_metal`: a built-in one, such as `sky130`,
    /// or the path of a file (see [`construkt_xref::Stack`]).
    pub stack: Option<String>,
    /// A local text model for `search_by_meaning`. Needs the `text-model`
    /// feature. Documents (`.md`, `.txt`, `.rst`) can only be served with
    /// a text model.
    pub text_model: Option<TextModelPaths>,
}

/// Where to find a local text model.
#[derive(Debug, Clone)]
pub struct TextModelPaths {
    /// Folder with `model.onnx`, `tokenizer.json` and the other model files.
    pub model_dir: PathBuf,
    /// The ONNX Runtime shared library (`libonnxruntime.so` and so on).
    pub onnxruntime: PathBuf,
}

/// Why the server could not start.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// No files were given.
    NoFiles,
    /// A layout could not be read or indexed.
    Layout {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// The layer stack could not be read.
    Stack(construkt_xref::StackError),
    /// The netlist files could not be read or connected.
    Netlist(String),
    /// Two files would get the same name.
    DuplicateName(String),
    /// The text model could not be loaded or run, or is not available.
    TextModel(String),
    /// The MCP transport failed.
    Transport(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFiles => write!(f, "give at least one layout or netlist file"),
            Self::Stack(e) => write!(f, "{e}"),
            Self::Netlist(message) => write!(f, "netlist: {message}"),
            Self::Layout { path, message } => write!(f, "{}: {message}", path.display()),
            Self::DuplicateName(name) => write!(
                f,
                "two layout files are both named {name:?}; rename one of them"
            ),
            Self::TextModel(message) => write!(f, "text model: {message}"),
            Self::Transport(message) => write!(f, "MCP transport error: {message}"),
        }
    }
}

impl std::error::Error for StartError {}

/// Loads `paths`: layouts (GDSII or OASIS) are indexed one by one, netlist files
/// (recognized by extension, see [`Format::from_path`]) are joined into one
/// design, and documents (`.md`, `.txt`, `.rst`) are read for the text
/// model.
///
/// # Errors
///
/// Fails if no paths are given, if a file cannot be read, indexed or
/// connected, if a top cell or module is ambiguous and not chosen in
/// `options`, if two layouts share a name, or if documents or a text model
/// are given but the text model is unavailable or cannot load.
pub fn load(paths: &[PathBuf], options: &Options) -> Result<Server, StartError> {
    if paths.is_empty() {
        return Err(StartError::NoFiles);
    }
    let (documents, paths): (Vec<&PathBuf>, Vec<&PathBuf>) =
        paths.iter().partition(|p| is_document(p));
    let (netlists, layouts): (Vec<&PathBuf>, Vec<&PathBuf>) = paths
        .into_iter()
        .partition(|p| Format::from_path(p).is_some());
    if !documents.is_empty() && options.text_model.is_none() {
        return Err(StartError::TextModel(format!(
            "{} is a document; documents are searched with a text model (--text-model)",
            documents[0].display()
        )));
    }
    let stack = options.stack.as_deref().map(Stack::load).transpose();
    let stack = stack.map_err(StartError::Stack)?;
    let layouts = load_layouts(&layouts, options.layout_top.as_deref())?;
    let (design, modules) = if netlists.is_empty() {
        (None, Vec::new())
    } else {
        let (design, modules) = load_design(&netlists, options.netlist_top.as_deref())?;
        (Some(Arc::new(design)), modules)
    };
    let server = Server::new(Arc::new(layouts), design, stack);
    match &options.text_model {
        None => Ok(server),
        Some(paths) => with_text_model(server, paths, &modules, &documents),
    }
}

#[cfg(feature = "text-model")]
fn with_text_model(
    server: Server,
    paths: &TextModelPaths,
    modules: &[construkt_netlist::Module],
    documents: &[&PathBuf],
) -> Result<Server, StartError> {
    let fail = |e: construkt_text::Error| StartError::TextModel(e.to_string());
    let model =
        construkt_text::TextModel::load(&paths.model_dir, &paths.onnxruntime).map_err(fail)?;
    let mut passages = Vec::new();
    for path in documents {
        passages.extend(construkt_text::docs::read_document(path).map_err(fail)?);
    }
    let meaning =
        meaning_tools::Meaning::build(model, &server.layouts, modules, passages).map_err(fail)?;
    Ok(server.with_meaning(meaning))
}

#[cfg(not(feature = "text-model"))]
fn with_text_model(
    _server: Server,
    _paths: &TextModelPaths,
    _modules: &[construkt_netlist::Module],
    _documents: &[&PathBuf],
) -> Result<Server, StartError> {
    Err(StartError::TextModel(
        "this build has no text model support; reinstall with --features text-model".to_owned(),
    ))
}

/// Whether `path` is a plain-text document (`.md`, `.markdown`, `.txt` or
/// `.rst`), which is searched with the text model rather than parsed.
#[must_use]
pub fn is_document(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["md", "markdown", "txt", "rst"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

fn load_layouts(
    paths: &[&PathBuf],
    top: Option<&str>,
) -> Result<BTreeMap<String, Layout>, StartError> {
    let mut layouts = BTreeMap::new();
    for &path in paths {
        let fail = |message: String| StartError::Layout {
            path: path.clone(),
            message,
        };
        let path = path.canonicalize().map_err(|e| fail(e.to_string()))?;
        let library = construkt_oasis::read_layout_file(&path).map_err(fail)?;
        let top_name = match top {
            Some(t) => t.to_owned(),
            None => only_top(&library).map_err(fail)?,
        };
        let index = LayoutIndex::build(&library, &top_name).map_err(|e| fail(e.to_string()))?;
        let name = layout_name(&path);
        if layouts.contains_key(&name) {
            return Err(StartError::DuplicateName(name));
        }
        layouts.insert(
            name,
            Layout {
                fingerprints: construkt_embed::cell_fingerprints(&library),
                path,
                library,
                index,
            },
        );
    }
    Ok(layouts)
}

/// The design, plus its module definitions for describing to a text model.
fn load_design(
    paths: &[&PathBuf],
    top: Option<&str>,
) -> Result<(Design, Vec<construkt_netlist::Module>), StartError> {
    let netlist =
        construkt_netlist::read_design(paths).map_err(|e| StartError::Netlist(e.to_string()))?;
    let graph = Connectivity::build(&netlist, top).map_err(|e| {
        let hint = if matches!(e, construkt_graph::GraphError::AmbiguousTop(_)) {
            " (use --netlist-top)"
        } else {
            ""
        };
        StartError::Netlist(format!("{e}{hint}"))
    })?;
    let design = Design {
        files: paths
            .iter()
            .filter_map(|p| p.file_name())
            .map(|f| f.to_string_lossy().into_owned())
            .collect(),
        graph,
        module_names: netlist.modules.iter().map(|m| m.name.clone()).collect(),
        module_fingerprints: construkt_embed::module_fingerprints(&netlist),
        warnings: netlist.warnings,
    };
    Ok((design, netlist.modules))
}

/// Serves `server` over standard input and output until the client disconnects.
///
/// # Errors
///
/// Fails if the transport cannot be set up or breaks.
pub async fn serve_stdio(server: Server) -> Result<(), StartError> {
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| StartError::Transport(e.to_string()))?;
    running
        .waiting()
        .await
        .map_err(|e| StartError::Transport(e.to_string()))?;
    Ok(())
}

fn only_top(library: &Library) -> Result<String, String> {
    match library.top_cells()[..] {
        [only] => Ok(only.name.clone()),
        [] => Err("the library has no top cell".to_owned()),
        ref many => Err(format!(
            "the library has several top cells ({}); choose one with --top",
            many.iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn layout_name(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "layout".to_owned(), |s| s.to_string_lossy().into_owned())
}
