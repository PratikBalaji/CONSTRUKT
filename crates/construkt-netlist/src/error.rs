//! Error type for reading netlists.

use std::fmt;
use std::io;

/// Result alias used throughout this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong while reading a netlist.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file could not be read.
    Io(io::Error),
    /// The text is not a netlist this crate understands.
    Syntax {
        /// 1-based line where the problem was found.
        line: usize,
        /// What was wrong.
        message: String,
    },
    /// The file is larger than the reader accepts.
    TooLarge {
        /// Size of the file in bytes.
        bytes: u64,
        /// The largest accepted size in bytes.
        max: u64,
    },
    /// The file extension does not say which netlist format it is.
    UnknownFormat(String),
    /// Reading one of several files failed.
    InFile {
        /// The file.
        path: std::path::PathBuf,
        /// What went wrong.
        source: Box<Error>,
    },
}

impl Error {
    pub(crate) fn syntax(line: usize, message: impl Into<String>) -> Self {
        Self::Syntax {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Syntax { line, message } => write!(f, "line {line}: {message}"),
            Self::TooLarge { bytes, max } => {
                write!(f, "file is {bytes} bytes; the limit is {max} bytes")
            }
            Self::UnknownFormat(ext) => write!(
                f,
                "cannot tell the netlist format from {ext:?}; use .v/.vg/.sv for Verilog or \
                 .sp/.spice/.cir/.cdl/.ckt/.net for SPICE"
            ),
            Self::InFile { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::InFile { source, .. } => Some(source.as_ref()),
            Self::Syntax { .. } | Self::TooLarge { .. } | Self::UnknownFormat(_) => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
