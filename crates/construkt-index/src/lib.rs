//! A spatial index over chip layout geometry.
//!
//! [`LayoutIndex::build`] places every shape of a cell hierarchy in top-level
//! coordinates and sorts it into an R-tree per layer. [`LayoutIndex::query`]
//! then answers "which shapes on these layers touch this region?" quickly
//! *and* exactly: the R-tree narrows the search by bounding box, and an exact
//! integer geometry test removes boxes that overlap the region while the
//! shape itself does not.
//!
//! Every hit says where it came from (cell, element and instance path), so
//! answers can cite the source.
//!
//! ```
//! use construkt_core::{Layer, Point, Rect};
//! use construkt_gds::{Boundary, Cell, Element, Library, Units};
//! use construkt_index::LayoutIndex;
//!
//! let metal1 = Layer { layer: 68, datatype: 20 };
//! let mut cell = Cell::new("TOP");
//! cell.elements.push(Element::Boundary(Boundary {
//!     layer: metal1,
//!     points: vec![Point::new(0, 0), Point::new(100, 0), Point::new(100, 20), Point::new(0, 20)],
//! }));
//! let mut library = Library::new("demo", Units::default());
//! library.cells.push(cell);
//!
//! let index = LayoutIndex::build(&library, "TOP")?;
//! let region = Rect::new(Point::new(90, 10), Point::new(200, 200));
//! let hits = index.query(region, Some(&[metal1]));
//! assert_eq!(hits.len(), 1);
//! assert_eq!(hits[0].cell, "TOP");
//! # Ok::<(), construkt_index::IndexError>(())
//! ```

mod geometry;
mod transform;

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Element, Library, PathEnd, Units};
use rstar::{RTree, RTreeObject, AABB};

pub use transform::Affine;

/// Why an index could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IndexError {
    /// The requested top cell does not exist.
    UnknownCell(String),
    /// A reference names a cell that does not exist.
    MissingReference {
        /// The cell containing the reference.
        parent: String,
        /// The missing cell.
        missing: String,
    },
    /// A cell places itself, directly or through other cells.
    Cycle(Vec<String>),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownCell(name) => write!(f, "no cell named {name:?}"),
            Self::MissingReference { parent, missing } => {
                write!(f, "cell {parent:?} references missing cell {missing:?}")
            }
            Self::Cycle(path) => write!(f, "cell hierarchy loops: {}", path.join(" -> ")),
        }
    }
}

impl std::error::Error for IndexError {}

/// A shape in top-level coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// A filled polygon (from a GDSII boundary or box).
    Polygon(Vec<Point>),
    /// A wire, already expanded into the rectangles it covers.
    Wire {
        /// Center-line points.
        points: Vec<Point>,
        /// Width in database units.
        width: i64,
        /// Covered area, one rectangle (or conservative box) per segment.
        segments: Vec<Rect>,
    },
    /// A text label at a point.
    Label {
        /// Anchor position.
        position: Point,
        /// The text.
        text: String,
    },
}

/// One placed shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// Layer and datatype.
    pub layer: Layer,
    /// Geometry in top-level coordinates.
    pub geometry: Geometry,
    /// Bounding box in top-level coordinates.
    pub bbox: Rect,
    /// Which placement of which cell produced this shape.
    pub placement: PlacementId,
    /// Index of the source element inside its cell.
    pub element: usize,
}

impl Shape {
    fn intersects(&self, region: &Rect) -> bool {
        if !self.bbox.intersects(region) {
            return false;
        }
        match &self.geometry {
            Geometry::Polygon(points) => geometry::polygon_intersects_rect(points, region),
            Geometry::Wire { segments, .. } => segments.iter().any(|s| s.intersects(region)),
            Geometry::Label { position, .. } => region.contains_point(*position),
        }
    }
}

/// Identifies one placement of a cell in the flattened hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlacementId(usize);

#[derive(Debug, Clone)]
struct Placement {
    cell: usize,
    parent: Option<PlacementId>,
    /// The element in the parent cell that created this placement, and the array position if any.
    via: Option<(usize, Option<(u16, u16)>)>,
}

/// A query result.
#[derive(Debug, Clone, Copy)]
pub struct Hit<'a> {
    /// The shape.
    pub shape: &'a Shape,
    /// Name of the cell that defines the shape.
    pub cell: &'a str,
    /// Id of the placement, for [`LayoutIndex::instance_path`].
    pub placement: PlacementId,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    envelope: AABB<[i64; 2]>,
    shape: usize,
}

impl RTreeObject for Entry {
    type Envelope = AABB<[i64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

fn aabb(r: &Rect) -> AABB<[i64; 2]> {
    AABB::from_corners([r.min().x, r.min().y], [r.max().x, r.max().y])
}

/// A spatial index over a flattened cell hierarchy.
#[derive(Debug)]
pub struct LayoutIndex {
    cells: Vec<String>,
    placements: Vec<Placement>,
    shapes: Vec<Shape>,
    trees: BTreeMap<Layer, RTree<Entry>>,
    units: Units,
    top: String,
}

impl LayoutIndex {
    /// Flattens `top` and everything it places, and indexes every shape.
    ///
    /// Labels are indexed too, on their own layers, because they usually name
    /// pins and nets.
    ///
    /// # Errors
    ///
    /// Fails if `top` or a referenced cell does not exist, or if the hierarchy loops.
    pub fn build(library: &Library, top: &str) -> Result<Self, IndexError> {
        let by_name: HashMap<&str, usize> = library
            .cells
            .iter()
            .enumerate()
            .map(|(i, c)| (c.name.as_str(), i))
            .collect();
        let root = *by_name
            .get(top)
            .ok_or_else(|| IndexError::UnknownCell(top.to_owned()))?;

        let mut builder = Builder {
            library,
            by_name,
            placements: Vec::new(),
            shapes: Vec::new(),
            stack: Vec::new(),
        };
        builder.place(root, None, None, Affine::IDENTITY)?;

        let mut per_layer: BTreeMap<Layer, Vec<Entry>> = BTreeMap::new();
        for (i, shape) in builder.shapes.iter().enumerate() {
            per_layer.entry(shape.layer).or_default().push(Entry {
                envelope: aabb(&shape.bbox),
                shape: i,
            });
        }
        let trees = per_layer
            .into_iter()
            .map(|(layer, entries)| (layer, RTree::bulk_load(entries)))
            .collect();

        Ok(Self {
            cells: library.cells.iter().map(|c| c.name.clone()).collect(),
            placements: builder.placements,
            shapes: builder.shapes,
            trees,
            units: library.units,
            top: top.to_owned(),
        })
    }

    /// Shapes on the given layers (all layers if `None`) that touch `region`.
    ///
    /// Results are exact, not just bounding-box overlaps, and sorted by layer
    /// and then by position for stable output.
    #[must_use]
    pub fn query(&self, region: Rect, layers: Option<&[Layer]>) -> Vec<Hit<'_>> {
        let envelope = aabb(&region);
        let mut hits: Vec<Hit<'_>> = self
            .trees
            .iter()
            .filter(|(layer, _)| layers.is_none_or(|ls| ls.contains(layer)))
            .flat_map(|(_, tree)| tree.locate_in_envelope_intersecting(envelope))
            .map(|entry| &self.shapes[entry.shape])
            .filter(|shape| shape.intersects(&region))
            .map(|shape| self.hit(shape))
            .collect();
        hits.sort_by_key(|h| (h.shape.layer, h.shape.bbox.min().x, h.shape.bbox.min().y));
        hits
    }

    fn hit<'a>(&'a self, shape: &'a Shape) -> Hit<'a> {
        let placement = &self.placements[shape.placement.0];
        Hit {
            shape,
            cell: &self.cells[placement.cell],
            placement: shape.placement,
        }
    }

    /// A readable path from the top cell to a placement, e.g. `TOP/INV#e1[2,0]`.
    ///
    /// Each step is the placed cell's name, the index of the reference element
    /// in its parent (`#e1`), and for arrays the column and row.
    #[must_use]
    pub fn instance_path(&self, id: PlacementId) -> String {
        let mut steps = Vec::new();
        let mut current = Some(id);
        while let Some(PlacementId(i)) = current {
            let p = &self.placements[i];
            let name = &self.cells[p.cell];
            steps.push(match p.via {
                None => name.clone(),
                Some((element, None)) => format!("{name}#e{element}"),
                Some((element, Some((c, r)))) => format!("{name}#e{element}[{c},{r}]"),
            });
            current = p.parent;
        }
        steps.reverse();
        steps.join("/")
    }

    /// Number of shapes on each layer.
    pub fn layers(&self) -> impl Iterator<Item = (Layer, usize)> + '_ {
        self.trees.iter().map(|(l, t)| (*l, t.size()))
    }

    /// Total number of indexed shapes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    /// Returns `true` if nothing was indexed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// Bounding box of everything indexed.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let corners: Vec<Point> = self
            .shapes
            .iter()
            .flat_map(|s| [s.bbox.min(), s.bbox.max()])
            .collect();
        Rect::bounding(&corners)
    }

    /// Units of the source library.
    #[must_use]
    pub fn units(&self) -> Units {
        self.units
    }

    /// Name of the top cell.
    #[must_use]
    pub fn top(&self) -> &str {
        &self.top
    }
}

struct Builder<'a> {
    library: &'a Library,
    by_name: HashMap<&'a str, usize>,
    placements: Vec<Placement>,
    shapes: Vec<Shape>,
    /// Cells currently being expanded, to detect loops.
    stack: Vec<usize>,
}

impl Builder<'_> {
    fn place(
        &mut self,
        cell: usize,
        parent: Option<PlacementId>,
        via: Option<(usize, Option<(u16, u16)>)>,
        to_world: Affine,
    ) -> Result<(), IndexError> {
        if let Some(start) = self.stack.iter().position(|&c| c == cell) {
            let mut path: Vec<String> = self.stack[start..]
                .iter()
                .map(|&c| self.library.cells[c].name.clone())
                .collect();
            path.push(self.library.cells[cell].name.clone());
            return Err(IndexError::Cycle(path));
        }
        self.stack.push(cell);

        let id = PlacementId(self.placements.len());
        self.placements.push(Placement { cell, parent, via });

        let library = self.library;
        let source = &library.cells[cell];
        for (index, element) in source.elements.iter().enumerate() {
            match element {
                Element::Ref(r) => {
                    let child = self.lookup(&source.name, &r.cell)?;
                    let local = Affine::placement(r.origin, &r.transform);
                    self.place(
                        child,
                        Some(id),
                        Some((index, None)),
                        to_world.compose(&local),
                    )?;
                }
                Element::Array(a) => {
                    let child = self.lookup(&source.name, &a.cell)?;
                    let (col, row) = (a.column_pitch(), a.row_pitch());
                    for c in 0..a.columns {
                        for r in 0..a.rows {
                            let (ci, ri) = (i64::from(c), i64::from(r));
                            let shift = Affine::translation(
                                ci * col.x + ri * row.x,
                                ci * col.y + ri * row.y,
                            );
                            let local = shift.compose(&Affine::placement(a.origin, &a.transform));
                            self.place(
                                child,
                                Some(id),
                                Some((index, Some((c, r)))),
                                to_world.compose(&local),
                            )?;
                        }
                    }
                }
                shape => {
                    if let Some(shape) = place_shape(shape, &to_world, id, index) {
                        self.shapes.push(shape);
                    }
                }
            }
        }

        self.stack.pop();
        Ok(())
    }

    fn lookup(&self, parent: &str, name: &str) -> Result<usize, IndexError> {
        self.by_name
            .get(name)
            .copied()
            .ok_or_else(|| IndexError::MissingReference {
                parent: parent.to_owned(),
                missing: name.to_owned(),
            })
    }
}

fn place_shape(
    element: &Element,
    to_world: &Affine,
    placement: PlacementId,
    index: usize,
) -> Option<Shape> {
    let (layer, geometry) = match element {
        Element::Boundary(b) => (
            b.layer,
            Geometry::Polygon(b.points.iter().map(|&p| to_world.apply(p)).collect()),
        ),
        Element::Box(b) => {
            let (lo, hi) = (b.rect.min(), b.rect.max());
            let corners = [lo, Point::new(hi.x, lo.y), hi, Point::new(lo.x, hi.y)];
            (
                b.layer,
                Geometry::Polygon(corners.iter().map(|&p| to_world.apply(p)).collect()),
            )
        }
        Element::Path(p) => {
            let points: Vec<Point> = p.points.iter().map(|&q| to_world.apply(q)).collect();
            let width = scaled_width(p.width, to_world);
            let segments = wire_segments(&points, width, p.end);
            (
                p.layer,
                Geometry::Wire {
                    points,
                    width,
                    segments,
                },
            )
        }
        Element::Text(t) => (
            t.layer,
            Geometry::Label {
                position: to_world.apply(t.position),
                text: t.text.clone(),
            },
        ),
        Element::Ref(_) | Element::Array(_) => return None,
    };
    let bbox = match &geometry {
        Geometry::Polygon(points) => Rect::bounding(points)?,
        Geometry::Wire { segments, .. } => {
            let corners: Vec<Point> = segments.iter().flat_map(|s| [s.min(), s.max()]).collect();
            Rect::bounding(&corners)?
        }
        Geometry::Label { position, .. } => Rect::new(*position, *position),
    };
    Some(Shape {
        layer,
        geometry,
        bbox,
        placement,
        element: index,
    })
}

/// Width in world units. A negative GDSII width is absolute and is not scaled.
fn scaled_width(width: i32, to_world: &Affine) -> i64 {
    let w = i64::from(width);
    if w < 0 {
        return -w;
    }
    // Widths come from 32-bit values; the scaled result is far inside i64.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let scaled = (w as f64 * to_world.scale()).round() as i64;
    scaled
}

/// The rectangles a wire covers.
///
/// Horizontal and vertical segments are exact: each is widened by half the
/// width on both sides and extended at corners (GDSII joins are square) and at
/// the ends according to the end style. Diagonal segments use a conservative
/// box widened by half the width.
fn wire_segments(points: &[Point], width: i64, end: PathEnd) -> Vec<Rect> {
    let half = width / 2;
    let (begin_ext, end_ext) = match end {
        PathEnd::Flush => (0, 0),
        PathEnd::Round | PathEnd::HalfWidth => (half, half),
        PathEnd::Custom { begin, end } => (i64::from(begin), i64::from(end)),
    };
    let last = points.len().saturating_sub(2);
    points
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let (a, b) = (w[0], w[1]);
            let ext_a = if i == 0 { begin_ext } else { half };
            let ext_b = if i == last { end_ext } else { half };
            if a.y == b.y {
                let (lo, hi, ext_lo, ext_hi) = if a.x <= b.x {
                    (a.x, b.x, ext_a, ext_b)
                } else {
                    (b.x, a.x, ext_b, ext_a)
                };
                Rect::new(
                    Point::new(lo - ext_lo, a.y - half),
                    Point::new(hi + ext_hi, a.y + half),
                )
            } else if a.x == b.x {
                let (lo, hi, ext_lo, ext_hi) = if a.y <= b.y {
                    (a.y, b.y, ext_a, ext_b)
                } else {
                    (b.y, a.y, ext_b, ext_a)
                };
                Rect::new(
                    Point::new(a.x - half, lo - ext_lo),
                    Point::new(a.x + half, hi + ext_hi),
                )
            } else {
                Rect::new(a, b).expand(half.max(ext_a).max(ext_b))
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_wire_ends_at_its_points_and_fills_corners() {
        let p = |x, y| Point::new(x, y);
        let segs = wire_segments(&[p(0, 0), p(100, 0), p(100, 50)], 10, PathEnd::Flush);
        assert_eq!(segs[0], Rect::new(p(0, -5), p(105, 5)));
        assert_eq!(segs[1], Rect::new(p(95, -5), p(105, 50)));
    }

    #[test]
    fn half_width_ends_extend() {
        let p = |x, y| Point::new(x, y);
        let segs = wire_segments(&[p(0, 0), p(0, 100)], 20, PathEnd::HalfWidth);
        assert_eq!(segs[0], Rect::new(p(-10, -10), p(10, 110)));
    }
}
