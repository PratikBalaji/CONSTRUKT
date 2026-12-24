//! Placing one shape in world coordinates, and the box it can reach.

use construkt_core::{Point, Rect};
use construkt_gds::{Element, PathEnd};

use crate::transform::Affine;
use crate::{Geometry, Shape};

/// Places one shape in world coordinates. Returns `None` if any coordinate
/// or width would exceed `max_coordinate`, which also keeps all later integer
/// arithmetic far from overflow.
pub(crate) fn place_shape(
    element: &Element,
    to_world: &Affine,
    index: usize,
    max_coordinate: i64,
) -> Option<Shape> {
    // `unsigned_abs` cannot overflow, unlike `abs` on `i64::MIN`, which a
    // huge magnification can produce when a coordinate saturates.
    let limit = max_coordinate.unsigned_abs();
    let in_range = |p: &Point| p.x.unsigned_abs() <= limit && p.y.unsigned_abs() <= limit;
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
            let end = scaled_end(p.end, to_world);
            let ends_fit = match end {
                WireEnd::Extend(begin, end) => {
                    begin.unsigned_abs() <= limit && end.unsigned_abs() <= limit
                }
                WireEnd::Flush | WireEnd::Round | WireEnd::HalfWidth => true,
            };
            if width > max_coordinate || !ends_fit || !points.iter().all(in_range) {
                return None;
            }
            let segments = wire_segments(&points, width, end);
            (
                p.layer,
                Geometry::Wire {
                    points,
                    width,
                    segments,
                    end,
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
    let fits = match &geometry {
        Geometry::Polygon(points) => points.iter().all(in_range),
        Geometry::Wire { .. } => true,
        Geometry::Label { position, .. } => in_range(position),
    };
    if !fits {
        return None;
    }
    let bbox = match &geometry {
        Geometry::Polygon(points) => Rect::bounding(points)?,
        Geometry::Wire {
            points,
            width,
            segments,
            end,
        } => {
            let mut corners: Vec<Point> =
                segments.iter().flat_map(|s| [s.min(), s.max()]).collect();
            if *end == WireEnd::Round {
                // The caps' boxes. Rounding the radius down loses nothing,
                // for the same reason as in `wire_segments`.
                let caps = [points.first(), points.last()].into_iter().flatten();
                corners.extend(caps.flat_map(|&c| {
                    let cap = Rect::new(c, c).expand(width / 2);
                    [cap.min(), cap.max()]
                }));
            }
            Rect::bounding(&corners)?
        }
        Geometry::Label { position, .. } => Rect::new(*position, *position),
    };
    Some(Shape {
        layer,
        geometry,
        bbox,
        element: index,
    })
}

/// What [`reach`] found out about one shape.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Reach {
    /// A box in the cell's own coordinates. Once placed with any transform
    /// `A`, the shape lies inside the box around `A(reach)` grown by
    /// [`SLACK`] world units plus `absolute_width`.
    pub(crate) bbox: Rect,
    /// Width of a wire whose width does not scale (a negative GDSII width), else 0.
    pub(crate) absolute_width: i64,
    /// Width of a wire whose width scales with magnification, else 0.
    pub(crate) scaled_width: i64,
    /// For a wire, the width plus the height of `bbox`, else 0. See
    /// [`crate::LayoutIndex`]'s search for why tilted placements need it.
    pub(crate) span: i64,
}

/// World units that rounding can add to a placed shape beyond its mapped
/// reach box: half a unit for each rounded point, width and end extension,
/// with room to spare.
pub(crate) const SLACK: i64 = 4;

/// The reach of a shape that is not a reference, or `None` for a
/// reference or an empty shape.
///
/// For a wire the box is grown on all sides by its half width or its
/// longest end extension, whichever is larger (by [`corner_reach`] if it
/// has slanted parts). That covers the wire's
/// rectangles under any rotation, because rotating a grown box never
/// shrinks how far it reaches along x or y.
pub(crate) fn reach(element: &Element) -> Option<Reach> {
    let points = |ps: &[Point]| Rect::bounding(ps);
    let (bbox, absolute_width, scaled_width) = match element {
        Element::Boundary(b) => (points(&b.points)?, 0, 0),
        Element::Box(b) => (b.rect, 0, 0),
        Element::Text(t) => (Rect::new(t.position, t.position), 0, 0),
        Element::Path(p) => {
            let width = i64::from(p.width).unsigned_abs();
            let width = i64::try_from(width).unwrap_or(i64::MAX);
            let extension = match p.end {
                PathEnd::Custom { begin, end } => i64::from(begin)
                    .unsigned_abs()
                    .max(i64::from(end).unsigned_abs()),
                PathEnd::Flush | PathEnd::Round | PathEnd::HalfWidth => 0,
            };
            let extension = i64::try_from(extension).unwrap_or(i64::MAX);
            let box_ = points(&p.points)?;
            if p.width < 0 {
                // Absolute widths are covered by growing the query instead.
                (grow(box_, extension), width, 0)
            } else {
                let half = width / 2 + 1;
                let slanted = p
                    .points
                    .windows(2)
                    .any(|w| w[0].x != w[1].x && w[0].y != w[1].y);
                let margin = if slanted {
                    corner_reach(half, extension.max(half))
                } else {
                    extension.max(half)
                };
                (grow(box_, margin), 0, width)
            }
        }
        Element::Ref(_) | Element::Array(_) => return None,
    };
    let span = if matches!(element, Element::Path(_)) {
        let (lo, hi) = (bbox.min(), bbox.max());
        hi.x.saturating_sub(lo.x)
            .saturating_add(hi.y.saturating_sub(lo.y))
    } else {
        0
    };
    Some(Reach {
        bbox,
        absolute_width,
        scaled_width,
        span,
    })
}

/// [`Rect::expand`] that saturates instead of overflowing.
pub(crate) fn grow(r: Rect, margin: i64) -> Rect {
    let (lo, hi) = (r.min(), r.max());
    Rect::new(
        Point::new(lo.x.saturating_sub(margin), lo.y.saturating_sub(margin)),
        Point::new(hi.x.saturating_add(margin), hi.y.saturating_add(margin)),
    )
}

/// Width in world units. A negative GDSII width is absolute and is not scaled.
fn scaled_width(width: i32, to_world: &Affine) -> i64 {
    let w = i64::from(width);
    if w < 0 {
        return -w;
    }
    scaled_length(w, to_world)
}

/// A length in world units. Lengths come from 32-bit values; a huge
/// magnification saturates the result, which the range checks then reject.
fn scaled_length(length: i64, to_world: &Affine) -> i64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let scaled = (length as f64 * to_world.scale()).round() as i64;
    scaled
}

/// How a placed wire ends, in database units of the top cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireEnd {
    /// Ends exactly at the first and last point.
    Flush,
    /// Ends in a half disk.
    Round,
    /// Extends past the first and last point by half the width.
    HalfWidth,
    /// Extends past the first and last point by these lengths.
    Extend(i64, i64),
}

/// The end style with any custom extensions scaled like the width, so a
/// magnified cell's wires keep their shape.
fn scaled_end(end: PathEnd, to_world: &Affine) -> WireEnd {
    match end {
        PathEnd::Flush => WireEnd::Flush,
        PathEnd::Round => WireEnd::Round,
        PathEnd::HalfWidth => WireEnd::HalfWidth,
        PathEnd::Custom { begin, end } => WireEnd::Extend(
            scaled_length(i64::from(begin), to_world),
            scaled_length(i64::from(end), to_world),
        ),
    }
}

/// How far a corner of a wire can lie from the center-line point it belongs
/// to, whatever the wire's direction: `half` to the side and `extension` ahead.
fn corner_reach(half: i64, extension: i64) -> i64 {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let reach = (half as f64).hypot(extension as f64).ceil() as i64;
    reach
}

/// The box around the slanted segment `ab` with square-cut ends, `ext_a`
/// and `ext_b` past its points. Where the extension is `half` it also covers
/// a mitered corner of up to 90°, whose tip lies on the side of that shape.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn slanted_box(a: Point, b: Point, half: i64, ext_a: i64, ext_b: i64) -> Rect {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let length = dx.hypot(dy);
    let (dx, dy) = (dx / length, dy / length);
    let half = half as f64;
    let (side_x, side_y) = (half * dy.abs(), half * dx.abs());
    let end = |p: Point, ahead: f64| {
        let (x, y) = (ahead * dx, ahead * dy);
        Rect::new(
            Point::new(
                p.x + (x - side_x).floor() as i64,
                p.y + (y - side_y).floor() as i64,
            ),
            Point::new(
                p.x + (x + side_x).ceil() as i64,
                p.y + (y + side_y).ceil() as i64,
            ),
        )
    };
    end(a, -(ext_a as f64)).union(&end(b, ext_b as f64))
}

/// The rectangles a wire covers.
///
/// Horizontal and vertical segments are exact: each is widened by half the
/// width on both sides and extended at corners (GDSII joins are square) and at
/// the ends according to the end style. Round ends stop flush here; their
/// half disks are tested separately. Diagonal segments use a conservative
/// box (see [`slanted_box`]).
///
/// For an odd width the true edge lies half a unit beyond `width / 2`. Query
/// regions have integer corners and touching counts as a hit, so a region
/// reaches the true edge exactly when it reaches the rounded-down one: the
/// rectangles answer queries exactly without half units.
pub(crate) fn wire_segments(points: &[Point], width: i64, end: WireEnd) -> Vec<Rect> {
    let half = width / 2;
    let (begin_ext, end_ext) = match end {
        WireEnd::Flush | WireEnd::Round => (0, 0),
        WireEnd::HalfWidth => (half, half),
        WireEnd::Extend(begin, end) => (begin, end),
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
                slanted_box(a, b, half, ext_a, ext_b)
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
        let segs = wire_segments(&[p(0, 0), p(100, 0), p(100, 50)], 10, WireEnd::Flush);
        assert_eq!(segs[0], Rect::new(p(0, -5), p(105, 5)));
        assert_eq!(segs[1], Rect::new(p(95, -5), p(105, 50)));
    }

    #[test]
    fn half_width_ends_extend() {
        let p = |x, y| Point::new(x, y);
        let segs = wire_segments(&[p(0, 0), p(0, 100)], 20, WireEnd::HalfWidth);
        assert_eq!(segs[0], Rect::new(p(-10, -10), p(10, 110)));
    }
}
