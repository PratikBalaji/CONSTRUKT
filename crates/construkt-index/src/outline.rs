//! The exact area a placed shape covers, for testing shapes against shapes.
//!
//! Everything here is in half database units (all coordinates doubled), so
//! the edges of a wire with an odd width land on whole numbers too.

use construkt_core::{Point, Rect};

use crate::geometry::{
    disk_intersects_polygon, disk_intersects_rect, disks_intersect, polygon_intersects_rect,
    polygons_intersect,
};
use crate::shape::{wire_segments, WireEnd};
use crate::{Geometry, Shape};

/// The area a shape covers, ready to be tested against other shapes.
///
/// Unlike the region queries, which use a generous box for slanted wire
/// segments, an outline follows them closely: corners are mitered and
/// rounded to half a database unit. Every other shape is exact.
///
/// ```
/// use construkt_core::{Layer, Point};
/// use construkt_gds::{Boundary, Cell, Element, Library, Units};
/// use construkt_index::{LayoutIndex, Outline};
///
/// let layer = Layer { layer: 1, datatype: 0 };
/// let triangle = |points: [(i64, i64); 3]| {
///     Element::Boundary(Boundary {
///         layer,
///         points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
///     })
/// };
/// let mut cell = Cell::new("TOP");
/// // Two triangles whose bounding boxes overlap, but which never meet.
/// cell.elements.push(triangle([(0, 0), (10, 0), (0, 10)]));
/// cell.elements.push(triangle([(10, 10), (10, 2), (2, 10)]));
/// let mut library = Library::new("demo", Units::default());
/// library.cells.push(cell);
/// let index = LayoutIndex::build(&library, "TOP")?;
/// let hits = index.query(index.bounds().unwrap(), None);
/// let outlines: Vec<Outline> = hits.iter().map(|h| Outline::of(&h.shape)).collect();
/// assert!(!outlines[0].touches(&outlines[1]));
/// # Ok::<(), construkt_index::IndexError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Outline {
    pieces: Vec<Piece>,
}

#[derive(Debug, Clone)]
enum Piece {
    Rect(Rect),
    Polygon(Vec<Point>),
    Disk { center: Point, radius: i64 },
}

impl Outline {
    /// The outline of a placed shape. A label is a single point.
    #[must_use]
    pub fn of(shape: &Shape) -> Self {
        let pieces = match &shape.geometry {
            Geometry::Polygon(points) => {
                let points = doubled(points);
                vec![as_rect(&points).map_or(Piece::Polygon(points), Piece::Rect)]
            }
            Geometry::Wire {
                points, width, end, ..
            } => wire_pieces(&doubled(points), *width, *end),
            Geometry::Label { position, .. } => {
                let p = double(*position);
                vec![Piece::Rect(Rect::new(p, p))]
            }
        };
        Self { pieces }
    }

    /// Do the two areas overlap or touch? A shared edge or corner counts.
    #[must_use]
    pub fn touches(&self, other: &Self) -> bool {
        self.pieces
            .iter()
            .any(|a| other.pieces.iter().any(|b| a.touches(b)))
    }

    /// Is the point, in database units, inside the area or on its edge?
    #[must_use]
    pub fn contains_point(&self, point: Point) -> bool {
        let p = double(point);
        let point = Piece::Rect(Rect::new(p, p));
        self.pieces.iter().any(|piece| piece.touches(&point))
    }

    /// Boxes, in database units, that together contain the outline: one per
    /// wire segment, or one for a polygon. Searching each of them finds
    /// every shape that may touch this one, without searching the empty
    /// corners of a long bent wire.
    pub fn boxes(&self) -> impl Iterator<Item = Rect> + '_ {
        self.pieces.iter().filter_map(|piece| {
            let b = piece.bbox()?;
            // One extra unit: queries compare odd-width wires rounded down.
            Some(
                Rect::new(
                    Point::new(b.min().x.div_euclid(2), b.min().y.div_euclid(2)),
                    Point::new((b.max().x + 1).div_euclid(2), (b.max().y + 1).div_euclid(2)),
                )
                .expand(1),
            )
        })
    }
}

impl Piece {
    fn bbox(&self) -> Option<Rect> {
        match self {
            Self::Rect(r) => Some(*r),
            Self::Polygon(points) => Rect::bounding(points),
            Self::Disk { center, radius } => Some(Rect::new(*center, *center).expand(*radius)),
        }
    }

    fn touches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Rect(a), Self::Rect(b)) => a.intersects(b),
            (Self::Polygon(p), Self::Rect(r)) | (Self::Rect(r), Self::Polygon(p)) => {
                polygon_intersects_rect(p, r)
            }
            (Self::Polygon(a), Self::Polygon(b)) => polygons_intersect(a, b),
            (Self::Disk { center, radius }, Self::Rect(r))
            | (Self::Rect(r), Self::Disk { center, radius }) => {
                disk_intersects_rect(*center, 2 * radius, r)
            }
            (Self::Disk { center, radius }, Self::Polygon(p))
            | (Self::Polygon(p), Self::Disk { center, radius }) => {
                disk_intersects_polygon(*center, *radius, p)
            }
            (
                Self::Disk {
                    center: a,
                    radius: ra,
                },
                Self::Disk {
                    center: b,
                    radius: rb,
                },
            ) => disks_intersect(*a, *ra, *b, *rb),
        }
    }
}

fn double(p: Point) -> Point {
    Point::new(2 * p.x, 2 * p.y)
}

fn doubled(points: &[Point]) -> Vec<Point> {
    points.iter().map(|&p| double(p)).collect()
}

/// The polygon as a rectangle, if it is one with sides along x and y.
fn as_rect(points: &[Point]) -> Option<Rect> {
    let [a, b, c, d] = points else { return None };
    let across_first = a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x;
    let up_first = a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y;
    (across_first || up_first).then(|| Rect::new(*a, *c))
}

/// The pieces of a wire. `points` are doubled already, `width` and `end`
/// are not, so `width` is half the doubled width.
fn wire_pieces(points: &[Point], width: i64, end: WireEnd) -> Vec<Piece> {
    let end = match end {
        WireEnd::Extend(begin, end) => WireEnd::Extend(2 * begin, 2 * end),
        other => other,
    };
    let mut pieces: Vec<Piece> = if points
        .windows(2)
        .all(|w| w[0].x == w[1].x || w[0].y == w[1].y)
    {
        wire_segments(points, 2 * width, end)
            .into_iter()
            .map(Piece::Rect)
            .collect()
    } else {
        mitered(points, width, end)
            .into_iter()
            .map(|corners| Piece::Polygon(corners.to_vec()))
            .collect()
    };
    if end == WireEnd::Round {
        let caps = [points.first(), points.last()].into_iter().flatten();
        pieces.extend(caps.map(|&center| Piece::Disk {
            center,
            radius: width,
        }));
    }
    pieces
}

/// One four-cornered polygon per segment of a wire with slanted parts.
///
/// Segments meet in a mitered corner, or, where the wire turns back on
/// itself by more than 90° and a miter would stick out far, each continues
/// past the corner by half its width.
fn mitered(points: &[Point], half: i64, end: WireEnd) -> Vec<[Point; 4]> {
    let mut points = points.to_vec();
    points.dedup();
    let half = to_f64(half);
    let (begin, finish) = match end {
        WireEnd::Flush | WireEnd::Round => (0.0, 0.0),
        WireEnd::HalfWidth => (half, half),
        WireEnd::Extend(begin, end) => (to_f64(begin), to_f64(end)),
    };
    let directions: Vec<[f64; 2]> = points
        .windows(2)
        .map(|w| {
            let (dx, dy) = (to_f64(w[1].x - w[0].x), to_f64(w[1].y - w[0].y));
            let length = dx.hypot(dy);
            [dx / length, dy / length]
        })
        .collect();
    // Left and right corners where segment `i` meets a cut `beyond` past
    // its end point `p` (backwards if negative).
    let square = |i: usize, p: Point, beyond: f64| {
        let [dx, dy] = directions[i];
        [half, -half].map(|side| offset(p, beyond * dx - side * dy, beyond * dy + side * dx))
    };
    // The same, where segments `i` and `i + 1` share a mitered corner.
    let miter = |i: usize, p: Point| {
        let ([ax, ay], [bx, by]) = (directions[i], directions[i + 1]);
        let cos = ax * bx + ay * by;
        (cos > -1e-9).then(|| {
            [half, -half].map(|side| {
                let k = side / (1.0 + cos);
                offset(p, -k * (ay + by), k * (ax + bx))
            })
        })
    };
    let last = directions.len() - 1;
    (0..=last)
        .map(|i| {
            let (a, b) = (points[i], points[i + 1]);
            let [al, ar] = if i == 0 {
                square(i, a, -begin)
            } else {
                miter(i - 1, a).unwrap_or_else(|| square(i, a, -half))
            };
            let [bl, br] = if i == last {
                square(i, b, finish)
            } else {
                miter(i, b).unwrap_or_else(|| square(i, b, half))
            };
            [al, ar, br, bl]
        })
        .collect()
}

// Coordinates stay below 2^50 (see `BuildLimits::max_coordinate`), so both
// conversions are exact up to the rounding asked for.
#[allow(clippy::cast_precision_loss)]
fn to_f64(v: i64) -> f64 {
    v as f64
}

#[allow(clippy::cast_possible_truncation)]
fn offset(p: Point, dx: f64, dy: f64) -> Point {
    Point::new(p.x + dx.round() as i64, p.y + dy.round() as i64)
}
