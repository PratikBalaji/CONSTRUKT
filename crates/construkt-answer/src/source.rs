//! Where a fact comes from.

use std::fmt;
use std::path::Path;

use construkt_core::{Layer, Rect};
use construkt_gds::Units;

/// Where to look a fact up: a line of a netlist file, or a place in a
/// layout file.
///
/// Every fact uses this same form, and leaves out what does not apply.
/// [`Display`](fmt::Display) writes it on one line, ready to quote:
///
/// ```text
/// chip.v:120, instance _1_, cell inv_1, net q[0]
/// chip.gds, cell INV, at TOP/INV#e1[3,1], layer 68/20, (1.38, 2.72)..(1.55, 5.44)
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Source {
    /// The file's name. Folders are only included where two netlist files
    /// have the same name.
    pub file: String,
    /// 1-based line, in a netlist.
    pub line: Option<u32>,
    /// The netlist instance's path.
    pub instance: Option<String>,
    /// The cell type.
    pub cell: Option<String>,
    /// Which copy of the cell in the layout, as a path from the top cell.
    pub layout_path: Option<String>,
    /// The layer, in a layout.
    pub layer: Option<Layer>,
    /// The place in a layout, as a box in user units (usually micrometers):
    /// `[x0, y0, x1, y1]`.
    pub bbox: Option<[f64; 4]>,
    /// The net.
    pub net: Option<String>,
}

impl Source {
    /// A source that names only the file at `path`.
    pub(crate) fn file(path: &str) -> Self {
        let name = Path::new(path).file_name();
        Self {
            file: name.map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned()),
            ..Self::default()
        }
    }
}

/// A box in user units.
pub(crate) fn user_box(r: &Rect, units: Units) -> [f64; 4] {
    [r.min().x, r.min().y, r.max().x, r.max().y].map(|v| units.to_user(v))
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        for (what, value) in [
            ("instance", &self.instance),
            ("cell", &self.cell),
            ("at", &self.layout_path),
        ] {
            if let Some(value) = value {
                write!(f, ", {what} {value}")?;
            }
        }
        if let Some(layer) = self.layer {
            write!(f, ", layer {}/{}", layer.layer, layer.datatype)?;
        }
        if let Some([x0, y0, x1, y1]) = self.bbox {
            write!(f, ", ({x0}, {y0})")?;
            if (x0, y0) != (x1, y1) {
                write!(f, "..({x1}, {y1})")?;
            }
        }
        if let Some(net) = &self.net {
            write!(f, ", net {net}")?;
        }
        Ok(())
    }
}
