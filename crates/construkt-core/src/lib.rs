//! Core types shared across CONSTRUKT.
//!
//! Coordinates are kept in native database units (integers), never rasterized,
//! so geometry stays exact from the source file through to retrieval.

/// A point in database units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Point {
    /// Horizontal position in database units.
    pub x: i64,
    /// Vertical position in database units.
    pub y: i64,
}

impl Point {
    /// Creates a point from its coordinates.
    #[must_use]
    pub const fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned bounding box in database units.
///
/// The invariant `min.x <= max.x && min.y <= max.y` is upheld by [`Rect::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    min: Point,
    max: Point,
}

impl Rect {
    /// Creates the smallest rectangle containing both corners, in any order.
    #[must_use]
    pub fn new(a: Point, b: Point) -> Self {
        Self {
            min: Point::new(a.x.min(b.x), a.y.min(b.y)),
            max: Point::new(a.x.max(b.x), a.y.max(b.y)),
        }
    }

    /// The lower-left corner.
    #[must_use]
    pub const fn min(&self) -> Point {
        self.min
    }

    /// The upper-right corner.
    #[must_use]
    pub const fn max(&self) -> Point {
        self.max
    }

    /// Horizontal span in database units.
    #[must_use]
    pub const fn width(&self) -> u64 {
        self.max.x.abs_diff(self.min.x)
    }

    /// Vertical span in database units.
    #[must_use]
    pub const fn height(&self) -> u64 {
        self.max.y.abs_diff(self.min.y)
    }

    /// Area in square database units.
    #[must_use]
    pub const fn area(&self) -> u128 {
        self.width() as u128 * self.height() as u128
    }

    /// The smallest rectangle containing both rectangles.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        Self {
            min: Point::new(self.min.x.min(other.min.x), self.min.y.min(other.min.y)),
            max: Point::new(self.max.x.max(other.max.x), self.max.y.max(other.max.y)),
        }
    }

    /// The smallest rectangle containing every point, or `None` if there are none.
    #[must_use]
    pub fn bounding<'a>(points: impl IntoIterator<Item = &'a Point>) -> Option<Self> {
        let mut iter = points.into_iter();
        let first = *iter.next()?;
        let (min, max) = iter.fold((first, first), |(lo, hi), p| {
            (
                Point::new(lo.x.min(p.x), lo.y.min(p.y)),
                Point::new(hi.x.max(p.x), hi.y.max(p.y)),
            )
        });
        Some(Self { min, max })
    }

    /// Returns `true` if the point lies inside or on the edge of the rectangle.
    #[must_use]
    pub const fn contains_point(&self, p: Point) -> bool {
        self.min.x <= p.x && p.x <= self.max.x && self.min.y <= p.y && p.y <= self.max.y
    }

    /// Grows the rectangle by `margin` on every side (shrinks it if negative).
    #[must_use]
    pub const fn expand(&self, margin: i64) -> Self {
        Self {
            min: Point::new(self.min.x - margin, self.min.y - margin),
            max: Point::new(self.max.x + margin, self.max.y + margin),
        }
    }

    /// Returns `true` if the two rectangles overlap or touch.
    #[must_use]
    pub const fn intersects(&self, other: &Rect) -> bool {
        self.min.x <= other.max.x
            && other.min.x <= self.max.x
            && self.min.y <= other.max.y
            && other.min.y <= self.max.y
    }
}

/// A GDSII-style layer/datatype pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Layer {
    /// Layer number, e.g. a metal level.
    pub layer: u16,
    /// Datatype, used to distinguish purposes on the same layer.
    pub datatype: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_spans_and_area_cover_the_full_coordinate_range() {
        let r = Rect::new(
            Point::new(i64::MIN, i64::MIN),
            Point::new(i64::MAX, i64::MAX),
        );
        assert_eq!(r.width(), u64::MAX);
        assert_eq!(r.height(), u64::MAX);
        assert_eq!(r.area(), u128::from(u64::MAX).pow(2));
        assert_eq!(Rect::new(Point::new(2, 2), Point::new(2, 5)).area(), 0);
    }

    #[test]
    fn rectangle_union_bounds_both_inputs() {
        let a = Rect::new(Point::new(-3, 2), Point::new(1, 6));
        let b = Rect::new(Point::new(4, -5), Point::new(7, -2));
        assert_eq!(a.union(&b), Rect::new(Point::new(-3, -5), Point::new(7, 6)));
        assert_eq!(a.union(&b), b.union(&a));
        assert_eq!(a.union(&a), a);
    }

    #[test]
    fn rect_normalizes_corners() {
        let r = Rect::new(Point::new(10, 0), Point::new(0, 10));
        assert_eq!(r.min(), Point::new(0, 0));
        assert_eq!(r.max(), Point::new(10, 10));
    }

    #[test]
    fn rects_intersect() {
        let a = Rect::new(Point::new(0, 0), Point::new(10, 10));
        let b = Rect::new(Point::new(5, 5), Point::new(15, 15));
        let c = Rect::new(Point::new(20, 20), Point::new(30, 30));
        assert!(a.intersects(&b));
        assert!(!a.intersects(&c));
    }

    #[test]
    fn bounding_box_of_points() {
        let pts = [Point::new(3, -1), Point::new(-2, 4), Point::new(0, 0)];
        let r = Rect::bounding(&pts).unwrap();
        assert_eq!(r, Rect::new(Point::new(-2, -1), Point::new(3, 4)));
        assert_eq!(Rect::bounding(&[]), None);
    }

    #[test]
    fn contains_and_expand() {
        let r = Rect::new(Point::new(0, 0), Point::new(10, 10));
        assert!(r.contains_point(Point::new(10, 5)));
        assert!(!r.contains_point(Point::new(11, 5)));
        assert_eq!(
            r.expand(2),
            Rect::new(Point::new(-2, -2), Point::new(12, 12))
        );
    }

    #[test]
    fn touching_rects_intersect() {
        let a = Rect::new(Point::new(0, 0), Point::new(10, 10));
        let b = Rect::new(Point::new(10, 0), Point::new(20, 10));
        assert!(a.intersects(&b));
    }
}
