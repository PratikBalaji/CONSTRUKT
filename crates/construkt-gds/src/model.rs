//! The in-memory form of a GDSII library.
//!
//! Coordinates stay in the file's integer database units. Use [`Units`] to
//! convert to physical sizes.

use std::collections::HashSet;

use construkt_core::{Layer, Point, Rect};

/// A whole GDSII file: a named collection of cells.
#[derive(Debug, Clone, PartialEq)]
pub struct Library {
    /// Library name from the `LIBNAME` record.
    pub name: String,
    /// Size of one database unit.
    pub units: Units,
    /// Cells in file order.
    pub cells: Vec<Cell>,
}

impl Library {
    /// Creates an empty library with the given name and units.
    #[must_use]
    pub fn new(name: impl Into<String>, units: Units) -> Self {
        Self {
            name: name.into(),
            units,
            cells: Vec::new(),
        }
    }

    /// Finds a cell by name.
    #[must_use]
    pub fn cell(&self, name: &str) -> Option<&Cell> {
        self.cells.iter().find(|c| c.name == name)
    }

    /// Cells that no other cell references: usually the chip's top level.
    #[must_use]
    pub fn top_cells(&self) -> Vec<&Cell> {
        let referenced: HashSet<&str> = self
            .cells
            .iter()
            .flat_map(|c| c.elements.iter())
            .filter_map(Element::referenced_cell)
            .collect();
        self.cells
            .iter()
            .filter(|c| !referenced.contains(c.name.as_str()))
            .collect()
    }
}

/// The physical size of the integer coordinates in a library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Units {
    /// Size of a database unit in user units (often `1e-3`, meaning 1 nm when the user unit is 1 µm).
    pub user_units_per_db_unit: f64,
    /// Size of a database unit in meters (often `1e-9`).
    pub meters_per_db_unit: f64,
}

impl Default for Units {
    /// 1 nm database units with 1 µm user units, the most common setting.
    fn default() -> Self {
        Self {
            user_units_per_db_unit: 1e-3,
            meters_per_db_unit: 1e-9,
        }
    }
}

impl Units {
    /// A length in user units, rounded to the database grid so that it
    /// prints as 1.38 and not 1.3800000000000001.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn to_user(&self, value: i64) -> f64 {
        let step = self.user_units_per_db_unit;
        let decimals = if step > 0.0 && step < 1.0 {
            (-step.log10()).ceil().min(12.0)
        } else {
            0.0
        };
        let scale = 10f64.powf(decimals);
        (value as f64 * step * scale).round() / scale
    }
}

/// A named, reusable block of geometry (a GDSII "structure").
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// Cell name, unique within its library.
    pub name: String,
    /// Shapes, labels and references to other cells.
    pub elements: Vec<Element>,
}

impl Cell {
    /// Creates an empty cell.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            elements: Vec::new(),
        }
    }
}

/// One item inside a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    /// A filled polygon.
    Boundary(Boundary),
    /// A wire with a width, following a center line.
    Path(Path),
    /// An axis-aligned box (rarely used; most tools write boundaries instead).
    Box(BoxElement),
    /// A text label, often naming a pin or net.
    Text(Text),
    /// A single placement of another cell.
    Ref(Reference),
    /// A grid of placements of another cell.
    Array(ArrayRef),
}

impl Element {
    /// The name of the cell this element places, if it is a reference.
    #[must_use]
    pub fn referenced_cell(&self) -> Option<&str> {
        match self {
            Self::Ref(r) => Some(&r.cell),
            Self::Array(a) => Some(&a.cell),
            Self::Boundary(_) | Self::Path(_) | Self::Box(_) | Self::Text(_) => None,
        }
    }

    /// The layer this element is drawn on, if it is a shape or label.
    #[must_use]
    pub fn layer(&self) -> Option<Layer> {
        match self {
            Self::Boundary(b) => Some(b.layer),
            Self::Path(p) => Some(p.layer),
            Self::Box(b) => Some(b.layer),
            Self::Text(t) => Some(t.layer),
            Self::Ref(_) | Self::Array(_) => None,
        }
    }
}

/// A filled polygon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Boundary {
    /// Layer and datatype.
    pub layer: Layer,
    /// Vertices in order. The closing point that GDSII repeats is not included.
    pub points: Vec<Point>,
}

/// How the ends of a [`Path`] are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathEnd {
    /// Ends flush with the first and last points.
    #[default]
    Flush,
    /// Ends rounded with a half-circle.
    Round,
    /// Ends extended by half the width.
    HalfWidth,
    /// Ends extended by explicit distances.
    Custom {
        /// Extension at the start, in database units.
        begin: i32,
        /// Extension at the end, in database units.
        end: i32,
    },
}

/// A wire: a center line with a width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    /// Layer and datatype.
    pub layer: Layer,
    /// Width in database units. Negative means the width is absolute and not scaled by references.
    pub width: i32,
    /// End style.
    pub end: PathEnd,
    /// Center-line points in order.
    pub points: Vec<Point>,
}

/// An axis-aligned box element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoxElement {
    /// Layer and box type.
    pub layer: Layer,
    /// The box.
    pub rect: Rect,
}

/// A text label.
#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    /// Layer and text type.
    pub layer: Layer,
    /// Anchor position.
    pub position: Point,
    /// The label itself.
    pub text: String,
    /// Orientation and scale.
    pub transform: Transform,
}

/// A single placement of another cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    /// Name of the placed cell.
    pub cell: String,
    /// Where the placed cell's origin lands.
    pub origin: Point,
    /// Orientation and scale.
    pub transform: Transform,
}

/// A grid of placements of another cell.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrayRef {
    /// Name of the placed cell.
    pub cell: String,
    /// Number of columns.
    pub columns: u16,
    /// Number of rows.
    pub rows: u16,
    /// Position of the first placement.
    pub origin: Point,
    /// `origin` displaced by `columns` column pitches.
    pub column_end: Point,
    /// `origin` displaced by `rows` row pitches.
    pub row_end: Point,
    /// Orientation and scale applied to every placement.
    pub transform: Transform,
}

impl ArrayRef {
    /// Displacement between neighboring columns.
    #[must_use]
    pub fn column_pitch(&self) -> Point {
        pitch(self.origin, self.column_end, self.columns)
    }

    /// Displacement between neighboring rows.
    #[must_use]
    pub fn row_pitch(&self) -> Point {
        pitch(self.origin, self.row_end, self.rows)
    }
}

fn pitch(origin: Point, end: Point, count: u16) -> Point {
    let n = i64::from(count.max(1));
    Point::new((end.x - origin.x) / n, (end.y - origin.y) / n)
}

/// Orientation and scale of a reference or label.
///
/// Applied in GDSII order: reflect about the x-axis, then magnify, then rotate
/// counterclockwise.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// Mirror about the x-axis before rotating.
    pub reflect_x: bool,
    /// Scale factor.
    pub magnification: f64,
    /// Counterclockwise rotation in degrees.
    pub angle_degrees: f64,
    /// Magnification ignores the parent's magnification.
    pub absolute_magnification: bool,
    /// Angle ignores the parent's rotation.
    pub absolute_angle: bool,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// No reflection, no scaling, no rotation.
    pub const IDENTITY: Self = Self {
        reflect_x: false,
        magnification: 1.0,
        angle_degrees: 0.0,
        absolute_magnification: false,
        absolute_angle: false,
    };

    pub(crate) fn has_magnification(&self) -> bool {
        (self.magnification - 1.0).abs() > f64::EPSILON
    }

    pub(crate) fn has_angle(&self) -> bool {
        self.angle_degrees.abs() > f64::EPSILON
    }

    /// Returns `true` if this transform changes nothing.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        !self.reflect_x
            && !self.has_magnification()
            && !self.has_angle()
            && !self.absolute_magnification
            && !self.absolute_angle
    }
}
