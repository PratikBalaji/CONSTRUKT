//! Exact intersection tests on integer geometry.
//!
//! Everything here uses integer arithmetic (widened to `i128` where products
//! appear), so results never depend on floating-point rounding.

use construkt_core::{Point, Rect};

/// Sign of the cross product `(b - a) × (c - a)`: positive if `c` is left of `a→b`.
fn orientation(a: Point, b: Point, c: Point) -> i128 {
    let (abx, aby) = (i128::from(b.x - a.x), i128::from(b.y - a.y));
    let (acx, acy) = (i128::from(c.x - a.x), i128::from(c.y - a.y));
    (abx * acy - aby * acx).signum()
}

fn on_segment(a: Point, b: Point, p: Point) -> bool {
    p.x >= a.x.min(b.x) && p.x <= a.x.max(b.x) && p.y >= a.y.min(b.y) && p.y <= a.y.max(b.y)
}

/// Do closed segments `p1p2` and `q1q2` share at least one point?
pub(crate) fn segments_intersect(p1: Point, p2: Point, q1: Point, q2: Point) -> bool {
    let d1 = orientation(q1, q2, p1);
    let d2 = orientation(q1, q2, p2);
    let d3 = orientation(p1, p2, q1);
    let d4 = orientation(p1, p2, q2);
    if d1 * d2 < 0 && d3 * d4 < 0 {
        return true;
    }
    (d1 == 0 && on_segment(q1, q2, p1))
        || (d2 == 0 && on_segment(q1, q2, p2))
        || (d3 == 0 && on_segment(p1, p2, q1))
        || (d4 == 0 && on_segment(p1, p2, q2))
}

/// Is `p` inside the polygon or on its boundary?
pub(crate) fn polygon_contains(polygon: &[Point], p: Point) -> bool {
    let n = polygon.len();
    let mut winding = 0i32;
    for i in 0..n {
        let (a, b) = (polygon[i], polygon[(i + 1) % n]);
        if orientation(a, b, p) == 0 && on_segment(a, b, p) {
            return true;
        }
        if a.y <= p.y {
            if b.y > p.y && orientation(a, b, p) > 0 {
                winding += 1;
            }
        } else if b.y <= p.y && orientation(a, b, p) < 0 {
            winding -= 1;
        }
    }
    winding != 0
}

/// Does the closed disk of diameter `diameter` centered on `center` share at
/// least one point with the closed rectangle? Exact for odd diameters too:
/// the test compares doubled distances, so no half units are lost.
pub(crate) fn disk_intersects_rect(center: Point, diameter: i64, rect: &Rect) -> bool {
    let gap = |c: i64, lo: i64, hi: i64| i128::from((lo - c).max(c - hi).max(0));
    let dx = gap(center.x, rect.min().x, rect.max().x);
    let dy = gap(center.y, rect.min().y, rect.max().y);
    let d = i128::from(diameter);
    4 * (dx * dx + dy * dy) <= d * d
}

fn rect_corners(r: &Rect) -> [Point; 4] {
    let (lo, hi) = (r.min(), r.max());
    [lo, Point::new(hi.x, lo.y), hi, Point::new(lo.x, hi.y)]
}

/// Does the closed polygon share at least one point with the closed rectangle?
pub(crate) fn polygon_intersects_rect(polygon: &[Point], rect: &Rect) -> bool {
    if polygon.is_empty() {
        return false;
    }
    // A polygon vertex inside the rectangle, or the rectangle inside the polygon.
    if polygon.iter().any(|&p| rect.contains_point(p)) || polygon_contains(polygon, rect.min()) {
        return true;
    }
    // Otherwise they can only meet where edges cross.
    let corners = rect_corners(rect);
    let n = polygon.len();
    (0..n).any(|i| {
        let (a, b) = (polygon[i], polygon[(i + 1) % n]);
        (0..4).any(|j| segments_intersect(a, b, corners[j], corners[(j + 1) % 4]))
    })
}

/// Do two closed polygons share at least one point?
///
/// Either some pair of edges meets, or one polygon lies inside the other.
pub(crate) fn polygons_intersect(a: &[Point], b: &[Point]) -> bool {
    let (Some(a_box), Some(b_box)) = (Rect::bounding(a), Rect::bounding(b)) else {
        return false;
    };
    // Only edges near the other polygon can meet one of its edges.
    let b_near: Vec<(Point, Point)> = edges(b)
        .filter(|&(p, q)| Rect::new(p, q).intersects(&a_box))
        .collect();
    let edges_meet = edges(a)
        .filter(|&(p, q)| Rect::new(p, q).intersects(&b_box))
        .any(|(p, q)| b_near.iter().any(|&(r, s)| segments_intersect(p, q, r, s)));
    edges_meet || polygon_contains(a, b[0]) || polygon_contains(b, a[0])
}

/// Does the closed disk share at least one point with the closed polygon?
pub(crate) fn disk_intersects_polygon(center: Point, radius: i64, polygon: &[Point]) -> bool {
    polygon_contains(polygon, center)
        || edges(polygon).any(|(a, b)| segment_within(a, b, center, radius))
}

/// Do two closed disks share at least one point?
pub(crate) fn disks_intersect(a: Point, a_radius: i64, b: Point, b_radius: i64) -> bool {
    let reach = i128::from(a_radius) + i128::from(b_radius);
    distance_squared(a, b) <= reach * reach
}

/// The polygon's edges, including the closing one.
fn edges(polygon: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    let next = polygon.iter().cycle().skip(1);
    polygon.iter().zip(next).map(|(&a, &b)| (a, b))
}

fn distance_squared(a: Point, b: Point) -> i128 {
    let (dx, dy) = (i128::from(b.x - a.x), i128::from(b.y - a.y));
    dx * dx + dy * dy
}

/// Is any point of the segment `ab` at most `radius` from `p`?
fn segment_within(a: Point, b: Point, p: Point, radius: i64) -> bool {
    let radius_squared = i128::from(radius) * i128::from(radius);
    if distance_squared(a, p) <= radius_squared || distance_squared(b, p) <= radius_squared {
        return true;
    }
    let (abx, aby) = (i128::from(b.x - a.x), i128::from(b.y - a.y));
    let (apx, apy) = (i128::from(p.x - a.x), i128::from(p.y - a.y));
    let length_squared = abx * abx + aby * aby;
    let along = abx * apx + aby * apy;
    if along <= 0 || along >= length_squared {
        return false; // The nearest point is an end, checked above.
    }
    // The distance to the line is |cross| / length.
    let cross = abx * apy - aby * apx;
    match (
        cross.checked_mul(cross),
        radius_squared.checked_mul(length_squared),
    ) {
        (Some(lhs), Some(rhs)) => lhs <= rhs,
        // Only for coordinates far beyond a real chip's. There, doubles
        // decide, which can be off by one part in 10^15.
        #[allow(clippy::cast_precision_loss)]
        _ => (cross as f64).abs() <= radius as f64 * (length_squared as f64).sqrt(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(v: &[(i64, i64)]) -> Vec<Point> {
        v.iter().map(|&(x, y)| Point::new(x, y)).collect()
    }

    fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
        Rect::new(Point::new(x0, y0), Point::new(x1, y1))
    }

    /// An L shape whose bounding box covers (5..10, 5..10), but the polygon does not.
    fn l_shape() -> Vec<Point> {
        pts(&[(0, 0), (10, 0), (10, 4), (4, 4), (4, 10), (0, 10)])
    }

    #[test]
    fn disk_against_rects() {
        let c = Point::new(0, 0);
        // Diameter 10: radius 5 reaches (5, 0) and (3, 4) but not (4, 4).
        assert!(disk_intersects_rect(c, 10, &rect(5, 0, 9, 9)));
        assert!(disk_intersects_rect(c, 10, &rect(3, 4, 9, 9)));
        assert!(!disk_intersects_rect(c, 10, &rect(4, 4, 9, 9)));
        assert!(!disk_intersects_rect(c, 10, &rect(6, -1, 9, 1)));
        // Odd diameter 5: radius 2.5 reaches (2, 1) (2²+1² = 5 ≤ 6.25) but not (2, 2).
        assert!(disk_intersects_rect(c, 5, &rect(2, 1, 9, 9)));
        assert!(!disk_intersects_rect(c, 5, &rect(2, 2, 9, 9)));
        // A rectangle around the center always hits.
        assert!(disk_intersects_rect(c, 0, &rect(-1, -1, 1, 1)));
    }

    #[test]
    fn l_shape_notch_is_empty() {
        let l = l_shape();
        assert!(!polygon_intersects_rect(&l, &rect(5, 5, 9, 9)));
        assert!(polygon_intersects_rect(&l, &rect(5, 3, 9, 9)));
        assert!(
            polygon_intersects_rect(&l, &rect(4, 4, 9, 9)),
            "touching a corner counts"
        );
    }

    #[test]
    fn rect_inside_polygon() {
        let big = pts(&[(0, 0), (100, 0), (100, 100), (0, 100)]);
        assert!(polygon_intersects_rect(&big, &rect(40, 40, 60, 60)));
    }

    #[test]
    fn edge_crossing_without_contained_vertices() {
        // A thin diagonal sliver crossing a box with no vertex inside it.
        let sliver = pts(&[(-10, -9), (20, 21), (20, 19), (-10, -11)]);
        assert!(polygon_intersects_rect(&sliver, &rect(0, 0, 10, 10)));
    }

    #[test]
    fn point_in_polygon_handles_boundary() {
        let l = l_shape();
        assert!(polygon_contains(&l, Point::new(2, 2)));
        assert!(polygon_contains(&l, Point::new(4, 7)), "on an edge");
        assert!(!polygon_contains(&l, Point::new(7, 7)));
    }

    #[test]
    fn collinear_segments() {
        let p = |x, y| Point::new(x, y);
        assert!(segments_intersect(p(0, 0), p(10, 0), p(10, 0), p(20, 0)));
        assert!(!segments_intersect(p(0, 0), p(9, 0), p(10, 0), p(20, 0)));
    }
}
