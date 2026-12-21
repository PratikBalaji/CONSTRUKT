//! Optional local text model for CONSTRUKT: search designs and documents
//! by meaning instead of by exact name.
//!
//! The built-in fingerprints in `construkt-embed` compare designs by their
//! structure. This crate adds a small AI *text* model (a sentence
//! embedding model such as `all-MiniLM-L6-v2`) that turns any text into a
//! list of numbers, so that "flip-flop with asynchronous reset" lands near
//! a cell described as "D flip-flop, reset active low", even though they
//! share few words.
//!
//! Everything stays on your computer:
//!
//! - Nothing is downloaded, at build time or run time. You point CONSTRUKT
//!   at a model folder and at an [ONNX Runtime](https://onnxruntime.ai)
//!   library you installed yourself.
//! - The model only turns text into numbers. It never writes text, and
//!   CONSTRUKT never calls a hosted AI service.
//!
//! ```no_run
//! use construkt_text::{Catalog, Item, TextModel};
//!
//! let model = TextModel::load("models/all-MiniLM-L6-v2".as_ref(), "/usr/lib/libonnxruntime.so".as_ref())?;
//! let items = vec![
//!     Item::new("module", "dfrtp_1", "cells.cdl", "D flip-flop with reset"),
//!     Item::new("module", "nand2_1", "cells.cdl", "two-input NAND gate"),
//! ];
//! let catalog = Catalog::build(&model, items)?;
//! let best = catalog.search(&model, "register that clears on reset", 1)?;
//! assert_eq!(best[0].0.name, "dfrtp_1");
//! # Ok::<(), construkt_text::Error>(())
//! ```

pub mod docs;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use fastembed::{
    InitOptionsUserDefined, Pooling, TextEmbedding, TokenizerFiles, UserDefinedEmbeddingModel,
};

/// The largest model or tokenizer file CONSTRUKT will read (4 GiB).
pub const MAX_MODEL_BYTES: u64 = 4 << 30;
/// Texts are embedded this many at a time.
const BATCH: usize = 64;

/// Why a model could not be loaded or used.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A file the model needs is not in its folder.
    MissingFile(PathBuf),
    /// A file could not be read.
    Read {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// A file is larger than [`MAX_MODEL_BYTES`] or [`docs::MAX_DOC_BYTES`].
    TooLarge {
        /// The file.
        path: PathBuf,
        /// Its size.
        bytes: u64,
    },
    /// The ONNX Runtime library could not be loaded.
    Runtime(String),
    /// The model could not be loaded or run.
    Model(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFile(path) => write!(f, "missing model file {}", path.display()),
            Self::Read { path, source } => write!(f, "{}: {source}", path.display()),
            Self::TooLarge { path, bytes } => {
                write!(f, "{}: file too large ({bytes} bytes)", path.display())
            }
            Self::Runtime(message) => write!(f, "ONNX Runtime: {message}"),
            Self::Model(message) => write!(f, "text model: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A sentence embedding model loaded from local files.
pub struct TextModel {
    // The runtime needs exclusive access while it runs.
    inner: Mutex<TextEmbedding>,
}

impl fmt::Debug for TextModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextModel").finish_non_exhaustive()
    }
}

impl TextModel {
    /// Loads a model from `model_dir`, running it with the ONNX Runtime
    /// shared library at `onnxruntime` (`libonnxruntime.so`,
    /// `libonnxruntime.dylib` or `onnxruntime.dll`, version 1.24 or newer).
    ///
    /// The folder is laid out like a Hugging Face model repository:
    /// `model.onnx` (or `onnx/model.onnx`), `tokenizer.json`, `config.json`,
    /// `special_tokens_map.json` and `tokenizer_config.json`. If
    /// `1_Pooling/config.json` asks for the first token, that pooling is
    /// used; otherwise token vectors are averaged.
    ///
    /// # Errors
    ///
    /// Fails if a file is missing, unreadable or too large, if the runtime
    /// library cannot be loaded, or if the model is not a valid ONNX
    /// embedding model.
    pub fn load(model_dir: &Path, onnxruntime: &Path) -> Result<Self, Error> {
        let model_file = ["model.onnx", "onnx/model.onnx"]
            .iter()
            .map(|f| model_dir.join(f))
            .find(|p| p.is_file())
            .ok_or_else(|| Error::MissingFile(model_dir.join("model.onnx")))?;
        let read = |name: &str| read_capped(&model_dir.join(name), MAX_MODEL_BYTES);
        let tokenizer = TokenizerFiles {
            tokenizer_file: read("tokenizer.json")?,
            config_file: read("config.json")?,
            special_tokens_map_file: read("special_tokens_map.json")?,
            tokenizer_config_file: read("tokenizer_config.json")?,
        };
        let mut model =
            UserDefinedEmbeddingModel::new(read_capped(&model_file, MAX_MODEL_BYTES)?, tokenizer);
        model.pooling = Some(pooling(model_dir));

        let environment = ort::init_from(onnxruntime)
            .map_err(|e| Error::Runtime(format!("{}: {e}", onnxruntime.display())))?
            .build()
            .map_err(|e| Error::Runtime(e.to_string()))?;
        let options = InitOptionsUserDefined::new().with_environment(environment);
        let inner = TextEmbedding::try_new_from_user_defined(model, options)
            .map_err(|e| Error::Model(e.to_string()))?;
        Ok(Self {
            inner: Mutex::new(inner),
        })
    }

    /// Turns each text into a vector of length 1, so that the dot product
    /// of two vectors is their cosine similarity.
    ///
    /// # Errors
    ///
    /// Fails if the model cannot run.
    pub fn embed(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, Error> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        // A panic while the model ran leaves no broken state of ours behind.
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut vectors = inner
            .embed(texts, Some(BATCH))
            .map_err(|e| Error::Model(e.to_string()))?;
        for v in &mut vectors {
            normalize(v);
        }
        Ok(vectors)
    }
}

/// Mean pooling unless the model's sentence-transformers settings ask for
/// the first ([CLS]) token.
fn pooling(model_dir: &Path) -> Pooling {
    let settings = std::fs::read(model_dir.join("1_Pooling/config.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let cls = settings
        .as_ref()
        .and_then(|s| s.get("pooling_mode_cls_token"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if cls {
        Pooling::Cls
    } else {
        Pooling::Mean
    }
}

pub(crate) fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, Error> {
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Error::MissingFile(path.to_path_buf())
        } else {
            Error::Read {
                path: path.to_path_buf(),
                source: e,
            }
        }
    })?;
    if meta.len() > max {
        return Err(Error::TooLarge {
            path: path.to_path_buf(),
            bytes: meta.len(),
        });
    }
    std::fs::read(path).map_err(|e| Error::Read {
        path: path.to_path_buf(),
        source: e,
    })
}

fn normalize(v: &mut [f32]) {
    let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length.is_finite() && length > 0.0 {
        for x in v {
            *x /= length;
        }
    }
}

/// Something that can be found by meaning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What it is: `"layout cell"`, `"module"`, `"document"`, ...
    pub kind: String,
    /// Its name, or for a document passage, the file name.
    pub name: String,
    /// The layout or file it comes from.
    pub source: String,
    /// For a document passage, its first line (1-based).
    pub line: Option<usize>,
    /// The text the model reads.
    pub text: String,
}

impl Item {
    /// An item with no line number.
    pub fn new(
        kind: impl Into<String>,
        name: impl Into<String>,
        source: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            name: name.into(),
            source: source.into(),
            line: None,
            text: text.into(),
        }
    }
}

/// One item per layout cell and per netlist module, each with a short
/// plain-text description (see `construkt_embed::describe_cell` and
/// `describe_module`). `layouts` pairs each layout's name with its library.
#[must_use]
pub fn design_items<'a>(
    layouts: impl IntoIterator<Item = (&'a str, &'a construkt_gds::Library)>,
    modules: &[construkt_netlist::Module],
) -> Vec<Item> {
    let mut items = Vec::new();
    for (name, library) in layouts {
        for cell in &library.cells {
            items.push(Item::new(
                "layout cell",
                cell.name.clone(),
                name,
                construkt_embed::describe_cell(library, &cell.name),
            ));
        }
    }
    for module in modules {
        items.push(Item::new(
            "module",
            module.name.clone(),
            "netlist",
            construkt_embed::describe_module(module),
        ));
    }
    items
}

/// Items with their vectors, ready to search.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    items: Vec<Item>,
    vectors: Vec<Vec<f32>>,
}

impl Catalog {
    /// Embeds the text of every item.
    ///
    /// # Errors
    ///
    /// Fails if the model cannot run.
    pub fn build(model: &TextModel, items: Vec<Item>) -> Result<Self, Error> {
        let texts: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        let vectors = model.embed(&texts)?;
        Ok(Self { items, vectors })
    }

    /// How many items there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether there are no items.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The `k` items closest in meaning to `query`, best first, with a
    /// similarity from -1 to 1 (in practice 0 to 1).
    ///
    /// # Errors
    ///
    /// Fails if the model cannot run.
    pub fn search(
        &self,
        model: &TextModel,
        query: &str,
        k: usize,
    ) -> Result<Vec<(&Item, f32)>, Error> {
        let Some(q) = model.embed(&[query])?.pop() else {
            return Ok(Vec::new());
        };
        Ok(self.nearest(&q, k))
    }

    /// The `k` items whose vectors are closest to `query`, best first.
    #[must_use]
    pub fn nearest(&self, query: &[f32], k: usize) -> Vec<(&Item, f32)> {
        let mut scored: Vec<(&Item, f32)> = self
            .items
            .iter()
            .zip(&self.vectors)
            .map(|(item, v)| (item, dot(query, v)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored.truncate(k);
        scored
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_ranks_by_dot_product() {
        let catalog = Catalog {
            items: vec![
                Item::new("module", "a", "f", "a"),
                Item::new("module", "b", "f", "b"),
            ],
            vectors: vec![vec![1.0, 0.0], vec![0.6, 0.8]],
        };
        let best = catalog.nearest(&[0.0, 1.0], 2);
        assert_eq!(best[0].0.name, "b");
        assert!((best[0].1 - 0.8).abs() < 1e-6);
    }

    #[test]
    fn missing_model_files_are_named() {
        let dir = std::env::temp_dir().join("construkt-text-missing");
        let err = TextModel::load(&dir, Path::new("/nonexistent/libonnxruntime.so")).unwrap_err();
        assert!(err.to_string().contains("model.onnx"), "{err}");
    }

    #[test]
    fn normalizes_safely() {
        let mut v = vec![3.0, 4.0];
        normalize(&mut v);
        assert_eq!(v, vec![0.6, 0.8]);
        let mut zero = vec![0.0, 0.0];
        normalize(&mut zero);
        assert_eq!(zero, vec![0.0, 0.0]);
    }
}
