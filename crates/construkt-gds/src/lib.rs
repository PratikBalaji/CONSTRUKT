//! Read and write GDSII chip layout files.
//!
//! GDSII is the long-standing binary format for chip layouts. This crate
//! reads it into a plain, typed model ([`Library`] → [`Cell`] → [`Element`])
//! without losing precision: coordinates stay in the file's integer database
//! units and the cell hierarchy is kept, not flattened.
//!
//! ```
//! use construkt_core::{Layer, Point};
//! use construkt_gds::{Boundary, Cell, Element, Library, Units};
//!
//! let mut cell = Cell::new("INV");
//! cell.elements.push(Element::Boundary(Boundary {
//!     layer: Layer { layer: 68, datatype: 20 },
//!     points: vec![Point::new(0, 0), Point::new(100, 0), Point::new(100, 50)],
//! }));
//! let mut library = Library::new("demo", Units::default());
//! library.cells.push(cell);
//!
//! let bytes = construkt_gds::write(&library, Vec::new())?;
//! let read_back = construkt_gds::read(bytes.as_slice())?;
//! assert_eq!(read_back, library);
//! # Ok::<(), construkt_gds::Error>(())
//! ```

mod error;
mod model;
mod read;
mod record;
mod write;

use std::fs::File;
use std::io::{BufReader, BufWriter};

pub use error::{Error, Result};
pub use model::{
    ArrayRef, Boundary, BoxElement, Cell, Element, Library, Path, PathEnd, Reference, Text,
    Transform, Units,
};
pub use read::read;
pub use write::write;

/// Reads a GDSII file from disk.
///
/// # Errors
///
/// See [`read()`]. Also fails if the file cannot be opened.
pub fn read_file(path: impl AsRef<std::path::Path>) -> Result<Library> {
    read(BufReader::new(File::open(path)?))
}

/// Writes a library to a GDSII file on disk, replacing it if it exists.
///
/// # Errors
///
/// See [`write()`]. Also fails if the file cannot be created.
pub fn write_file(library: &Library, path: impl AsRef<std::path::Path>) -> Result<()> {
    use std::io::Write as _;
    let mut out = write(library, BufWriter::new(File::create(path)?))?;
    out.flush()?;
    Ok(())
}
