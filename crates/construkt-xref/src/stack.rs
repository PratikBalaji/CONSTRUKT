//! Layer stacks: which layers are metal, and which vias join them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;

use construkt_core::Layer;

/// Largest stack file that is read. Real ones are a few hundred bytes.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// Stacks that ship with CONSTRUKT.
const BUILT_IN: [(&str, &str); 1] = [("sky130", include_str!("../stacks/sky130.txt"))];

/// Which layers of a layout conduct, and how they connect.
///
/// A layout file only holds numbered layers. That shapes on 68/20 and 69/20
/// are two metals, joined wherever a 68/44 shape touches both, is a fact
/// about the manufacturing process, so it has to come from outside. A stack
/// is a short text with one layer per line:
///
/// ```text
/// # comment
/// metal met1  68/20  labels 68/5 68/16
/// via   via   68/44  joins met1 met2
/// metal met2  69/20  labels 69/5 69/16
/// ```
///
/// `metal NAME LAYER... [labels LAYER...]` names a metal, the layers its
/// shapes are drawn on, and the layers whose text labels name its nets.
/// `via NAME LAYER... joins METAL METAL...` names a kind of via. Metals may
/// be named before their own line.
///
/// ```
/// let stack = construkt_xref::Stack::built_in("sky130").unwrap();
/// assert_eq!(stack.parts()[0].name(), "li1");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stack {
    parts: Vec<Part>,
    /// The part each shape layer belongs to.
    by_shape: HashMap<Layer, usize>,
    /// The metal each label layer names nets on.
    by_label: HashMap<Layer, usize>,
}

/// One metal, or one kind of via.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    name: String,
    is_via: bool,
    /// Every layer a shape or label connected to this part can be on: its
    /// own, its labels', and those of the vias or metals next to it.
    around: Vec<Layer>,
}

impl Part {
    /// Its name in the stack, such as `met1`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `true` for a via, `false` for a metal.
    #[must_use]
    pub fn is_via(&self) -> bool {
        self.is_via
    }

    /// Layers to search for whatever connects to a shape of this part.
    pub(crate) fn around(&self) -> &[Layer] {
        &self.around
    }
}

/// Why a stack could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StackError {
    /// The file could not be read.
    File(String),
    /// A line is not a valid layer description.
    Line {
        /// Line number, counting from 1.
        line: usize,
        /// What is wrong with it.
        message: String,
    },
    /// The text describes no metal at all.
    Empty,
}

impl fmt::Display for StackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(message) => write!(f, "layer stack: {message}"),
            Self::Line { line, message } => write!(f, "layer stack, line {line}: {message}"),
            Self::Empty => write!(f, "layer stack: no metal layers in it"),
        }
    }
}

impl std::error::Error for StackError {}

/// One parsed line, before names are resolved.
struct Entry<'t> {
    line: usize,
    name: &'t str,
    shapes: Vec<Layer>,
    kind: EntryKind<'t>,
}

enum EntryKind<'t> {
    Metal { labels: Vec<Layer> },
    Via { joins: Vec<&'t str> },
}

impl Stack {
    /// A stack that ships with CONSTRUKT, by name.
    #[must_use]
    pub fn built_in(name: &str) -> Option<Self> {
        let (_, text) = BUILT_IN.iter().find(|(n, _)| *n == name)?;
        // Tests check that every built-in text is valid.
        Self::parse(text).ok()
    }

    /// Names of the stacks that ship with CONSTRUKT.
    pub fn built_in_names() -> impl Iterator<Item = &'static str> {
        BUILT_IN.iter().map(|(name, _)| *name)
    }

    /// The built-in stack called `name_or_path`, or else the stack in the
    /// file at that path.
    ///
    /// # Errors
    ///
    /// Fails if there is neither, or if the file is not a valid stack.
    pub fn load(name_or_path: &str) -> Result<Self, StackError> {
        if let Some(stack) = Self::built_in(name_or_path) {
            return Ok(stack);
        }
        let known: Vec<&str> = Self::built_in_names().collect();
        let fail = |e: &dyn fmt::Display| {
            StackError::File(format!(
                "{name_or_path}: {e} (give a file, or a built-in stack: {})",
                known.join(", ")
            ))
        };
        let path = Path::new(name_or_path);
        let size = std::fs::metadata(path).map_err(|e| fail(&e))?.len();
        if size > MAX_FILE_BYTES {
            return Err(fail(&"too large for a layer stack"));
        }
        Self::parse(&std::fs::read_to_string(path).map_err(|e| fail(&e))?)
    }

    /// Reads a stack from text. See [`Stack`] for the format.
    ///
    /// # Errors
    ///
    /// Fails, naming the line, if a line is malformed, a name or shape
    /// layer is used twice, or a via joins something that is not a metal.
    pub fn parse(text: &str) -> Result<Self, StackError> {
        let entries: Vec<Entry<'_>> = text
            .lines()
            .enumerate()
            .filter_map(|(i, line)| {
                let words = line.split('#').next().unwrap_or_default();
                let words: Vec<&str> = words.split_whitespace().collect();
                (!words.is_empty()).then(|| parse_line(i + 1, &words))
            })
            .collect::<Result<_, _>>()?;

        let mut stack = Self {
            parts: Vec::with_capacity(entries.len()),
            by_shape: HashMap::new(),
            by_label: HashMap::new(),
        };
        let mut metals: BTreeMap<&str, usize> = BTreeMap::new();
        let mut names: HashSet<&str> = HashSet::new();
        for (i, entry) in entries.iter().enumerate() {
            let fail = |message| StackError::Line {
                line: entry.line,
                message,
            };
            if !names.insert(entry.name) {
                return Err(fail(format!("{:?} is described twice", entry.name)));
            }
            for &layer in &entry.shapes {
                if stack.by_shape.insert(layer, i).is_some() {
                    return Err(fail(format!("layer {} is used twice", show(layer))));
                }
            }
            if let EntryKind::Metal { labels } = &entry.kind {
                metals.insert(entry.name, i);
                for &layer in labels {
                    if stack.by_label.insert(layer, i).is_some() {
                        return Err(fail(format!("label layer {} is used twice", show(layer))));
                    }
                }
            }
        }
        if metals.is_empty() {
            return Err(StackError::Empty);
        }

        let mut around: Vec<Vec<Layer>> = entries
            .iter()
            .map(|e| match &e.kind {
                EntryKind::Metal { labels } => [&e.shapes[..], labels].concat(),
                EntryKind::Via { .. } => Vec::new(),
            })
            .collect();
        for (i, entry) in entries.iter().enumerate() {
            let EntryKind::Via { joins } = &entry.kind else {
                continue;
            };
            for name in joins {
                let &metal = metals.get(name).ok_or_else(|| StackError::Line {
                    line: entry.line,
                    message: format!("{name:?} is not a metal in this stack"),
                })?;
                around[i].extend(&entries[metal].shapes);
                around[metal].extend(&entry.shapes);
            }
        }
        stack.parts = entries
            .iter()
            .zip(around)
            .map(|(entry, mut around)| {
                around.sort_unstable();
                around.dedup();
                Part {
                    name: entry.name.to_owned(),
                    is_via: matches!(entry.kind, EntryKind::Via { .. }),
                    around,
                }
            })
            .collect();
        Ok(stack)
    }

    /// The metals and vias, in the order the text lists them.
    #[must_use]
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// The metal or via drawn on `layer`, as a position in [`Stack::parts`].
    #[must_use]
    pub fn part_on(&self, layer: Layer) -> Option<usize> {
        self.by_shape.get(&layer).copied()
    }

    /// The metal whose nets are named by text on `layer`, as a position in
    /// [`Stack::parts`].
    #[must_use]
    pub fn labeled_by(&self, layer: Layer) -> Option<usize> {
        self.by_label.get(&layer).copied()
    }

    /// The layers a part's own shapes are drawn on.
    pub(crate) fn shape_layers(&self, part: usize) -> Vec<Layer> {
        let on_part = self.by_shape.iter().filter(|(_, &p)| p == part);
        on_part.map(|(&layer, _)| layer).collect()
    }
}

fn parse_line<'t>(line: usize, words: &[&'t str]) -> Result<Entry<'t>, StackError> {
    let fail = |message: String| StackError::Line { line, message };
    let (keyword, separator) = match words[0] {
        "metal" => ("metal", "labels"),
        "via" => ("via", "joins"),
        other => {
            return Err(fail(format!(
                "expected \"metal\" or \"via\", found {other:?}"
            )))
        }
    };
    let name = *words
        .get(1)
        .ok_or_else(|| fail(format!("{keyword} needs a name")))?;
    let rest = &words[2..];
    let split = rest.iter().position(|w| *w == separator);
    let (shapes, extra) = match split {
        Some(at) => (&rest[..at], &rest[at + 1..]),
        None => (rest, &[][..]),
    };
    let layers = |words: &[&str]| -> Result<Vec<Layer>, StackError> {
        words
            .iter()
            .map(|w| parse_layer(w).ok_or_else(|| fail(format!("{w:?} is not a layer like 68/20"))))
            .collect()
    };
    let shapes = layers(shapes)?;
    if shapes.is_empty() {
        return Err(fail(format!("{name:?} needs at least one layer")));
    }
    let kind = if keyword == "metal" {
        EntryKind::Metal {
            labels: layers(extra)?,
        }
    } else {
        if extra.len() < 2 {
            return Err(fail(format!(
                "{name:?} needs the metals it connects: joins METAL METAL"
            )));
        }
        EntryKind::Via {
            joins: extra.to_vec(),
        }
    };
    Ok(Entry {
        line,
        name,
        shapes,
        kind,
    })
}

fn parse_layer(word: &str) -> Option<Layer> {
    let (layer, datatype) = word.split_once('/')?;
    Some(Layer {
        layer: layer.parse().ok()?,
        datatype: datatype.parse().ok()?,
    })
}

fn show(layer: Layer) -> String {
    format!("{}/{}", layer.layer, layer.datatype)
}
