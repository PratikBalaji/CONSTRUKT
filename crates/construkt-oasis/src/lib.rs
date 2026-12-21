//! OASIS layout reader for CONSTRUKT.
//!
//! OASIS (SEMI P39) is the compact successor to GDSII: the same cells,
//! layers, shapes and placements, stored with variable-length numbers,
//! "repeat this shape on a grid" records and optional compression, so
//! files are often 10 times smaller. This crate reads it into the same
//! [`Library`] model as the GDSII reader, so the geometry index, the
//! agent tools and everything else work unchanged.
//!
//! What is kept and how:
//!
//! - Rectangles, polygons, paths, trapezoids and text labels, on their
//!   layers. Trapezoids become polygons; rectangles become boxes.
//! - Placements, with mirroring, rotation and magnification. A regular
//!   grid of placements becomes one array element, like a GDSII `AREF`.
//! - Repeated shapes are written out one by one, within a limit
//!   ([`Limits::max_elements`]).
//! - Compressed blocks (`CBLOCK`) are expanded, within a limit
//!   ([`Limits::max_inflated_bytes`]).
//! - Circles become polygons with corners on the circle, close enough that
//!   no edge strays more than half a database unit inside it.
//! - Properties, layer names and extension records are read and skipped.
//!   The optional end-of-file checksum is not verified.
//!
//! ```
//! // The smallest valid file: header, START, an empty cell, END.
//! let mut file = b"%SEMI-OASIS\r\n".to_vec();
//! file.extend([1, 3, b'1', b'.', b'0', 0, 0xe8, 7, 1]); // START: 1.0, 1000 per µm
//! file.extend([14, 3, b'T', b'O', b'P']); // CELL "TOP"
//! file.extend([2]); // END
//! file.resize(file.len() + 255, 0); // END is padded to 256 bytes
//! let library = construkt_oasis::read(&file).unwrap();
//! assert_eq!(library.cells[0].name, "TOP");
//! assert!((library.units.user_units_per_db_unit - 1e-3).abs() < 1e-15);
//! ```

mod bytes;
mod parse;

use std::fmt;
use std::path::Path;

pub use construkt_gds::Library;

/// The first bytes of every OASIS file.
pub const MAGIC: &[u8] = b"%SEMI-OASIS\r\n";
/// The largest OASIS file CONSTRUKT will read (8 GiB).
pub const MAX_FILE_BYTES: u64 = 8 << 30;

/// Caps that stop a small, hostile file from using unbounded memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Elements in all cells together, after repeated shapes are written
    /// out one by one. Default 50 million.
    pub max_elements: u64,
    /// Points in one polygon or path. Default 10 million.
    pub max_points: u64,
    /// Bytes produced by all compressed blocks together. Default 16 GiB.
    pub max_inflated_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_elements: 50_000_000,
            max_points: 10_000_000,
            max_inflated_bytes: 16 << 30,
        }
    }
}

/// Why an OASIS file could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file could not be read from disk.
    Io(std::io::Error),
    /// The data is not valid OASIS.
    Malformed {
        /// Byte offset of the problem (for data inside a compressed block,
        /// the offset of the block).
        offset: u64,
        /// What was wrong.
        message: String,
    },
    /// A limit in [`Limits`] or [`MAX_FILE_BYTES`] was exceeded.
    LimitExceeded(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Malformed { offset, message } => {
                write!(f, "malformed OASIS at byte {offset}: {message}")
            }
            Self::LimitExceeded(message) => write!(f, "OASIS file too large: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// Whether `data` starts like an OASIS file.
#[must_use]
pub fn is_oasis(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

/// Reads an OASIS file held in memory, with default [`Limits`]. The
/// library is named `"OASIS"` (the format has no library name).
///
/// # Errors
///
/// Fails if the data is not valid OASIS or exceeds a limit.
pub fn read(data: &[u8]) -> Result<Library, Error> {
    read_with_limits(data, "OASIS", Limits::default())
}

/// Reads an OASIS file held in memory, naming the library `name`.
///
/// # Errors
///
/// Fails if the data is not valid OASIS or exceeds a limit.
pub fn read_with_limits(data: &[u8], name: &str, limits: Limits) -> Result<Library, Error> {
    if !is_oasis(data) {
        return Err(Error::Malformed {
            offset: 0,
            message: "not an OASIS file (missing %SEMI-OASIS header)".to_owned(),
        });
    }
    let mut bytes = bytes::Bytes::new(&data[MAGIC.len()..], MAGIC.len() as u64, false);
    let mut parser = parse::Parser::new(limits);
    parser.run(&mut bytes, false)?;
    parser.finish(name.to_owned())
}

/// Reads an OASIS file from disk. The library is named after the file.
///
/// # Errors
///
/// Fails if the file cannot be read, is larger than [`MAX_FILE_BYTES`],
/// or is not valid OASIS.
pub fn read_file(path: impl AsRef<Path>) -> Result<Library, Error> {
    let path = path.as_ref();
    let size = std::fs::metadata(path)?.len();
    if size > MAX_FILE_BYTES {
        return Err(Error::LimitExceeded(format!(
            "{} is {size} bytes; the limit is {MAX_FILE_BYTES}",
            path.display()
        )));
    }
    let data = std::fs::read(path)?;
    let name = path
        .file_stem()
        .map_or_else(|| "OASIS".to_owned(), |s| s.to_string_lossy().into_owned());
    read_with_limits(&data, &name, Limits::default())
}

/// Reads a layout file in either format, GDSII or OASIS, telling them
/// apart by their first bytes rather than by the file name.
///
/// # Errors
///
/// Fails if the file cannot be read or is not a valid layout. The error
/// message names the format that was tried.
pub fn read_layout_file(path: impl AsRef<Path>) -> Result<Library, String> {
    use std::io::Read as _;
    let path = path.as_ref();
    let mut head = [0u8; 13];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| e.to_string())?;
    if is_oasis(&head[..n]) {
        read_file(path).map_err(|e| e.to_string())
    } else {
        construkt_gds::read_file(path).map_err(|e| e.to_string())
    }
}
