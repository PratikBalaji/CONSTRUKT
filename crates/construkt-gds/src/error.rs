//! Error type for reading and writing GDSII.

use std::fmt;
use std::io;

/// Result alias used throughout this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong while reading or writing a GDSII stream.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The underlying reader or writer failed.
    Io(io::Error),
    /// The stream is not valid GDSII.
    Malformed {
        /// Byte offset of the record where the problem was found.
        offset: u64,
        /// What was wrong.
        message: String,
    },
    /// A value cannot be represented in GDSII (for example, too many points in one element).
    Unrepresentable(String),
}

impl Error {
    pub(crate) fn malformed(offset: u64, message: impl Into<String>) -> Self {
        Self::Malformed {
            offset,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Malformed { offset, message } => {
                write!(f, "malformed GDSII at byte {offset}: {message}")
            }
            Self::Unrepresentable(message) => write!(f, "cannot write as GDSII: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Malformed { .. } | Self::Unrepresentable(_) => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
