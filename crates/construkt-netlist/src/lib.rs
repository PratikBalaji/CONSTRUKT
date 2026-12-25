//! Read chip netlists: which pins connect to which wires.
//!
//! A netlist is the "wiring list" of a chip: every block, cell or
//! transistor, and the named wires (nets) joining their pins. This crate
//! reads the two most common text formats into one plain model
//! ([`Netlist`] → [`Module`] → [`Instance`] → [`Connection`]):
//!
//! - **Verilog** gate-level netlists, as written by synthesis and
//!   place-and-route tools ([`parse_verilog`]).
//! - **SPICE** and **CDL** transistor-level netlists ([`parse_spice`]).
//!
//! ```
//! let netlist = construkt_netlist::parse_verilog(
//!     "module top(input a, output y); wire n; inv u1(.A(a), .Y(n)); inv u2(.A(n), .Y(y)); endmodule",
//! )?;
//! let top = netlist.module("top").unwrap();
//! assert_eq!(top.instances.len(), 2);
//! assert_eq!(top.instances[1].connections[0].nets, ["n"]);
//! # Ok::<(), construkt_netlist::Error>(())
//! ```
//!
//! The readers never follow `include` or `.include` directives and never
//! write anything.

mod error;
mod model;
mod spice;
mod verilog;

use std::io::Read as _;
use std::path::Path;

pub use error::{Error, Result};
pub use model::{
    Connection, Direction, Instance, Module, Netlist, Pin, Port, Warning, MAX_WARNINGS,
};
pub use spice::{parse_spice, TOP_LEVEL};
pub use verilog::{parse_verilog, MAX_BUS_WIDTH};

/// The largest netlist file [`read_file`] accepts: 2 GiB.
pub const MAX_FILE_BYTES: u64 = 2 << 30;

/// A netlist file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Structural Verilog.
    Verilog,
    /// SPICE or CDL.
    Spice,
}

impl Format {
    /// Guesses the format from a file extension: `.v`, `.vg`, `.sv`, `.vh`
    /// and `.gv` are Verilog; `.sp`, `.spi`, `.spice`, `.cir`, `.cdl`,
    /// `.ckt`, `.net` and `.subckt` are SPICE.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "v" | "vg" | "sv" | "vh" | "gv" => Some(Self::Verilog),
            "sp" | "spi" | "spice" | "cir" | "cdl" | "ckt" | "net" | "subckt" => Some(Self::Spice),
            _ => None,
        }
    }

    /// Parses `text` in this format.
    ///
    /// # Errors
    ///
    /// See [`parse_verilog`] and [`parse_spice`].
    pub fn parse(self, text: &str) -> Result<Netlist> {
        match self {
            Self::Verilog => parse_verilog(text),
            Self::Spice => parse_spice(text),
        }
    }
}

/// Reads a netlist file, choosing the format from its extension.
///
/// Bytes that are not valid UTF-8 are replaced rather than rejected, since
/// netlists sometimes carry stray characters in comments.
///
/// # Errors
///
/// Fails if the extension is unknown, the file is larger than
/// [`MAX_FILE_BYTES`], it cannot be read, or it does not parse.
pub fn read_file(path: impl AsRef<Path>) -> Result<Netlist> {
    let path = path.as_ref();
    let format = Format::from_path(path).ok_or_else(|| {
        Error::UnknownFormat(
            path.extension()
                .map_or_else(String::new, |e| e.to_string_lossy().into_owned()),
        )
    })?;
    let file = std::fs::File::open(path)?;
    let bytes = file.metadata()?.len();
    if bytes > MAX_FILE_BYTES {
        return Err(Error::TooLarge {
            bytes,
            max: MAX_FILE_BYTES,
        });
    }
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES).read_to_end(&mut data)?;
    format.parse(&String::from_utf8_lossy(&data))
}

/// Reads several netlist files as one design.
///
/// When Verilog and SPICE files are mixed, the Verilog is the design and
/// the SPICE (or CDL) subcircuits are its cell library: they are loaded as
/// black boxes ([`Netlist::into_black_boxes`]), giving each cell its pin
/// names and directions without expanding it into transistors. With only
/// SPICE files, everything is kept down to the transistors.
///
/// # Errors
///
/// Fails with [`Error::InFile`] naming the first file that cannot be read.
pub fn read_design<P: AsRef<Path>>(paths: &[P]) -> Result<Netlist> {
    let formats: Vec<Option<Format>> = paths
        .iter()
        .map(|p| Format::from_path(p.as_ref()))
        .collect();
    let has_verilog = formats.contains(&Some(Format::Verilog));
    let mut design = Netlist::default();
    for ((path, format), name) in paths.iter().zip(formats).zip(short_names(paths)) {
        let path = path.as_ref();
        let mut part = read_file(path).map_err(|e| Error::InFile {
            path: path.to_path_buf(),
            source: Box::new(e),
        })?;
        part.files = vec![name];
        for module in &mut part.modules {
            module.file = Some(0);
        }
        if has_verilog && format == Some(Format::Spice) {
            design.extend(part.into_black_boxes());
        } else {
            design.extend(part);
        }
    }
    Ok(design)
}

/// Each file's name, with as many of its folders as it takes to tell it
/// from the others: `a/top.v` and `b/top.v`, but only `cells.cdl`.
fn short_names<P: AsRef<Path>>(paths: &[P]) -> Vec<String> {
    let parts: Vec<Vec<_>> = paths
        .iter()
        .map(|p| p.as_ref().components().rev().collect())
        .collect();
    let ending = |i: usize, n: usize| &parts[i][..n.min(parts[i].len())];
    (0..parts.len())
        .map(|i| {
            let clear =
                |n: &usize| (0..parts.len()).all(|j| j == i || ending(j, *n) != ending(i, *n));
            let n = (1..=parts[i].len()).find(clear).unwrap_or(1);
            let name: std::path::PathBuf = ending(i, n).iter().rev().collect();
            name.to_string_lossy().into_owned()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::short_names;

    #[test]
    fn file_names_are_as_short_as_is_clear() {
        let names = short_names(&["/x/a/top.v", "/x/b/top.v", "/x/a/cells.cdl", "top.v"]);
        assert_eq!(names, ["a/top.v", "b/top.v", "cells.cdl", "top.v"]);
        assert_eq!(short_names(&["/x/top.v", "/x/top.v"]), ["top.v", "top.v"]);
    }
}
