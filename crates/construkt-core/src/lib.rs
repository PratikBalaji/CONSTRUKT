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
    fn touching_rects_intersect() {
        let a = Rect::new(Point::new(0, 0), Point::new(10, 10));
        let b = Rect::new(Point::new(10, 0), Point::new(20, 10));
        assert!(a.intersects(&b));
    }
}
