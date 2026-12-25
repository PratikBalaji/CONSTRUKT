//! Answers questions about a chip design with facts that name their source.
//!
//! [`answer`] takes one [`Question`], such as "what is net `n42`?" or "what
//! is at this point?", and gathers what the layout, the netlist and the
//! links between them say about it. The answer is a list of [`Fact`]s. Each
//! is one plain sentence with one [`Source`]: a line of a netlist file, or a
//! place in a layout file. Whoever reads the answer can look there and see
//! the same thing.
//!
//! No sentence is guessed or written by an AI model. An AI agent can build
//! its own answer out of these facts and quote their sources.

mod gather;
mod source;

use std::fmt;

use construkt_core::{Layer, Rect};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::{Links, Stack};

pub use source::Source;

/// What can be asked about. Every part is optional: a question is answered
/// from what is there.
#[derive(Debug, Clone, Copy, Default)]
pub struct Design<'a> {
    /// The layout: the name of its file, and its index.
    pub layout: Option<(&'a str, &'a LayoutIndex)>,
    /// The wiring from the netlist.
    pub graph: Option<&'a Connectivity>,
    /// Which metals the vias join, to tell which net a shape is on.
    pub stack: Option<&'a Stack>,
    /// Which placed cell is which netlist instance.
    pub links: Option<&'a Links>,
}

/// One question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// What is this net connected to, and where does it run?
    Net(String),
    /// What is this netlist instance, what is on its pins, and where is it?
    Instance(String),
    /// How often is this cell type used, and where?
    Cell(String),
    /// What is in this box (or at this point, if it has no size)?
    Place {
        /// The box, in database units of the top cell.
        region: Rect,
        /// Only shapes on these layers. `None` for all, and for the cells too.
        layers: Option<Vec<Layer>>,
    },
    /// How are these two netlist instances connected?
    Connection {
        /// One instance.
        from: String,
        /// The other.
        to: String,
        /// Do not go through nets with more pins than this: power, ground
        /// and clocks connect nearly everything.
        max_fanout: usize,
    },
}

/// One thing that is true about the design, and where to see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    /// The fact, as one sentence.
    pub claim: String,
    /// Where it comes from.
    pub source: Source,
}

/// The answer to a [`Question`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    /// The facts, most important first.
    pub facts: Vec<Fact>,
    /// How many facts there are, listed or not.
    pub total: usize,
    /// `false` if a search stopped at its limit, so there is more to find.
    pub complete: bool,
    /// What could not be told, and what would help.
    pub notes: Vec<String>,
}

/// Why a question could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AskError {
    /// Nothing in the design has this name.
    Unknown {
        /// What was looked for: a net, an instance or a cell.
        kind: &'static str,
        /// The name.
        name: String,
    },
    /// The question needs something that was not given.
    Missing(&'static str),
}

impl fmt::Display for AskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown { kind, name } => write!(f, "no {kind} named {name:?}"),
            Self::Missing(what) => write!(f, "this question needs {what}"),
        }
    }
}

impl std::error::Error for AskError {}

/// Answers `question` with at most `max_facts` facts.
///
/// # Errors
///
/// Fails if the question names something that does not exist, or needs a
/// layout or netlist that `design` does not have.
pub fn answer(
    design: &Design<'_>,
    question: &Question,
    max_facts: usize,
) -> Result<Answer, AskError> {
    gather::answer(design, question, max_facts)
}
