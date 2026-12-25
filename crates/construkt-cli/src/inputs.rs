//! The design files that `search` and `ask` work on.

use std::path::PathBuf;

use construkt_gds::Library;
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_netlist::Format;
use construkt_xref::{Links, Stack};

use crate::{load, single_top};

/// Which files to read, and how.
#[derive(clap::Args)]
pub struct Inputs {
    /// The layout (GDSII or OASIS) and its netlist files (Verilog, SPICE, CDL).
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// Which layers connect: a built-in layer stack (sky130) or a file that
    /// describes one.
    #[arg(long, value_name = "NAME|FILE")]
    stack: Option<String>,
    /// Top cell of the layout. Default: its only top cell.
    #[arg(long)]
    top: Option<String>,
    /// Top module of the netlist. Default: its only top module.
    #[arg(long)]
    netlist_top: Option<String>,
}

/// A layout that was read and indexed.
pub struct Layout {
    pub file: String,
    pub library: Library,
    pub index: LayoutIndex,
}

/// Everything read from the files.
pub struct Loaded {
    pub layout: Option<Layout>,
    pub graph: Option<Connectivity>,
    pub stack: Option<Stack>,
    pub links: Option<Links>,
}

impl Inputs {
    /// Reads the files and links the layout with the netlist.
    pub fn load(&self) -> Result<Loaded, String> {
        let (netlists, layouts): (Vec<&PathBuf>, Vec<&PathBuf>) = self
            .files
            .iter()
            .partition(|p| Format::from_path(p).is_some());
        let stack = self.stack.as_deref().map(Stack::load).transpose();
        let stack = stack.map_err(|e| e.to_string())?;
        let layout = match layouts[..] {
            [] => None,
            [file] => {
                let library = load(file)?;
                let top = match &self.top {
                    Some(name) => name.clone(),
                    None => single_top(&library)?,
                };
                Some(Layout {
                    file: file.to_string_lossy().into_owned(),
                    index: LayoutIndex::build(&library, &top).map_err(|e| e.to_string())?,
                    library,
                })
            }
            _ => return Err(format!("give one layout file; got {}", layouts.len())),
        };
        let graph = if netlists.is_empty() {
            None
        } else {
            let design = construkt_netlist::read_design(&netlists).map_err(|e| e.to_string())?;
            let top = self.netlist_top.as_deref();
            Some(Connectivity::build(&design, top).map_err(|e| e.to_string())?)
        };
        let links = match (&layout, &graph, &stack) {
            (Some(layout), Some(graph), Some(stack)) => {
                Some(Links::build(&layout.index, graph, stack))
            }
            _ => None,
        };
        Ok(Loaded {
            layout,
            graph,
            stack,
            links,
        })
    }
}
