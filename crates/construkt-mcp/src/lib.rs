//! An [MCP](https://modelcontextprotocol.io) server that lets AI agents
//! query chip layouts through CONSTRUKT.
//!
//! The server is started with a fixed list of layout files. Agents refer to
//! layouts by a short name (the file stem) and can never ask the server to
//! open another path. All tools are read-only and results are capped in size.
//!
//! Tools:
//!
//! | Tool | What it answers |
//! | --- | --- |
//! | `list_layouts` | Which designs are loaded, their top cell, size and layers |
//! | `list_cells` | The blocks (cells) in a design |
//! | `describe_cell` | What one block contains and which blocks it uses |
//! | `query_region` | Which shapes touch a region, with exact geometry and instance paths |
//! | `find_labels` | Where a text label (pin or net name) appears |

mod tools;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use construkt_gds::Library;
use construkt_index::LayoutIndex;
use rmcp::ServiceExt as _;

pub use tools::Server;

/// A design loaded at startup.
#[derive(Debug)]
pub(crate) struct Layout {
    pub path: PathBuf,
    pub library: Library,
    pub index: LayoutIndex,
}

/// Why the server could not start.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// No layout files were given.
    NoLayouts,
    /// A layout could not be read or indexed.
    Layout {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// Two files would get the same name.
    DuplicateName(String),
    /// The MCP transport failed.
    Transport(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLayouts => write!(f, "give at least one layout file"),
            Self::Layout { path, message } => write!(f, "{}: {message}", path.display()),
            Self::DuplicateName(name) => write!(
                f,
                "two layout files are both named {name:?}; rename one of them"
            ),
            Self::Transport(message) => write!(f, "MCP transport error: {message}"),
        }
    }
}

impl std::error::Error for StartError {}

/// Reads and indexes `paths`, using `top` as the top cell where given, or
/// each library's only top cell otherwise.
///
/// # Errors
///
/// Fails if no paths are given, if a file cannot be read or indexed, if a
/// library has several top cells and `top` is not set, or if two files share
/// a name.
pub fn load_layouts(paths: &[PathBuf], top: Option<&str>) -> Result<Server, StartError> {
    if paths.is_empty() {
        return Err(StartError::NoLayouts);
    }
    let mut layouts = BTreeMap::new();
    for path in paths {
        let fail = |message: String| StartError::Layout {
            path: path.clone(),
            message,
        };
        let path = path.canonicalize().map_err(|e| fail(e.to_string()))?;
        let library = construkt_gds::read_file(&path).map_err(|e| fail(e.to_string()))?;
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
                path,
                library,
                index,
            },
        );
    }
    Ok(Server::new(Arc::new(layouts)))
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
