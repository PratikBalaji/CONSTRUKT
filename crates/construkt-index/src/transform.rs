//! Placement transforms: where a cell's shapes land in the coordinates of the chip.

use construkt_core::Point;
use construkt_gds::Transform;

/// A 2-D affine map: `p' = M·p + t`.
///
/// Reference transforms are composed down the hierarchy, so every shape can be
/// placed in top-level ("world") coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    m: [[f64; 2]; 2],
    t: [f64; 2],
}

impl Affine {
    /// The map that changes nothing.
    pub const IDENTITY: Self = Self {
        m: [[1.0, 0.0], [0.0, 1.0]],
        t: [0.0, 0.0],
    };

    /// The map for a GDSII placement at `origin` with `transform`.
    ///
    /// GDSII applies reflection about the x-axis first, then magnification,
    /// then counterclockwise rotation, then the translation to `origin`.
    #[must_use]
    pub fn placement(origin: Point, transform: &Transform) -> Self {
        let (sin, cos) = sin_cos_degrees(transform.angle_degrees);
        let mag = transform.magnification;
        let flip = if transform.reflect_x { -1.0 } else { 1.0 };
        Self {
            m: [
                [mag * cos, -mag * flip * sin],
                [mag * sin, mag * flip * cos],
            ],
            t: [to_f64(origin.x), to_f64(origin.y)],
        }
    }

    /// A pure translation.
    #[must_use]
    pub fn translation(dx: i64, dy: i64) -> Self {
        Self {
            t: [to_f64(dx), to_f64(dy)],
            ..Self::IDENTITY
        }
    }

    /// `self ∘ inner`: apply `inner` first, then `self`.
    #[must_use]
    pub fn compose(&self, inner: &Self) -> Self {
        let a = &self.m;
        let b = &inner.m;
        Self {
            m: [
                [
                    a[0][0] * b[0][0] + a[0][1] * b[1][0],
                    a[0][0] * b[0][1] + a[0][1] * b[1][1],
                ],
                [
                    a[1][0] * b[0][0] + a[1][1] * b[1][0],
                    a[1][0] * b[0][1] + a[1][1] * b[1][1],
                ],
            ],
            t: [
                a[0][0] * inner.t[0] + a[0][1] * inner.t[1] + self.t[0],
                a[1][0] * inner.t[0] + a[1][1] * inner.t[1] + self.t[1],
            ],
        }
    }

    /// Maps a point, rounding to the nearest database unit.
    ///
    /// Placements at multiples of 90° with integer magnification are exact.
    #[must_use]
    pub fn apply(&self, p: Point) -> Point {
        let (x, y) = (to_f64(p.x), to_f64(p.y));
        Point::new(
            round(self.m[0][0] * x + self.m[0][1] * y + self.t[0]),
            round(self.m[1][0] * x + self.m[1][1] * y + self.t[1]),
        )
    }

    /// The box, in exact (unrounded) coordinates, around the image of `b`.
    ///
    /// `b` is `[x0, y0, x1, y1]`. Because the map is affine, the image of a
    /// box is a parallelogram whose corners are the images of the box's
    /// corners, so their bounding box contains the whole image.
    #[must_use]
    pub fn map_box(&self, b: [f64; 4]) -> [f64; 4] {
        let corners = [(b[0], b[1]), (b[2], b[1]), (b[0], b[3]), (b[2], b[3])];
        let mut out = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for (x, y) in corners {
            let px = self.m[0][0] * x + self.m[0][1] * y + self.t[0];
            let py = self.m[1][0] * x + self.m[1][1] * y + self.t[1];
            out = [
                out[0].min(px),
                out[1].min(py),
                out[2].max(px),
                out[3].max(py),
            ];
        }
        out
    }

    /// The map that undoes this one, or `None` if this one squashes the
    /// plane flat (magnification zero) or is not finite.
    #[must_use]
    pub fn inverse(&self) -> Option<Self> {
        let [[a, b], [c, d]] = self.m;
        let det = a * d - b * c;
        if !det.is_normal() {
            return None;
        }
        let matrix = [[d / det, -b / det], [-c / det, a / det]];
        let shift = [
            -(matrix[0][0] * self.t[0] + matrix[0][1] * self.t[1]),
            -(matrix[1][0] * self.t[0] + matrix[1][1] * self.t[1]),
        ];
        let finite = matrix.iter().flatten().chain(&shift).all(|v| v.is_finite());
        finite.then_some(Self {
            m: matrix,
            t: shift,
        })
    }

    /// Returns `true` if the map keeps horizontal and vertical lines
    /// horizontal or vertical (rotation by a multiple of 90°).
    #[must_use]
    pub fn is_manhattan(&self) -> bool {
        let [[a, b], [c, d]] = self.m;
        (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0)
    }

    /// How much the map scales lengths (used for path widths).
    #[must_use]
    pub fn scale(&self) -> f64 {
        (self.m[0][0] * self.m[1][1] - self.m[0][1] * self.m[1][0])
            .abs()
            .sqrt()
    }
}

/// Sine and cosine of an angle in degrees, exact at multiples of 90°.
fn sin_cos_degrees(degrees: f64) -> (f64, f64) {
    let quarter_turns = degrees / 90.0;
    if (quarter_turns - quarter_turns.round()).abs() < 1e-12 {
        // `rem_euclid(4.0)` of an integral value is one of 0, 1, 2, 3.
        #[allow(clippy::cast_possible_truncation)]
        return match quarter_turns.round().rem_euclid(4.0) as i32 {
            0 => (0.0, 1.0),
            1 => (1.0, 0.0),
            2 => (0.0, -1.0),
            _ => (-1.0, 0.0),
        };
    }
    degrees.to_radians().sin_cos()
}

/// Database coordinates come from 32-bit GDSII values, so they are exact in an f64.
#[allow(clippy::cast_precision_loss)]
const fn to_f64(v: i64) -> f64 {
    v as f64
}

/// Rounds to the nearest integer. Results stay far inside the i64 range for
/// any layout built from 32-bit GDSII coordinates.
#[allow(clippy::cast_possible_truncation)]
fn round(v: f64) -> i64 {
    v.round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(angle: f64, reflect: bool, mag: f64) -> Transform {
        Transform {
            angle_degrees: angle,
            reflect_x: reflect,
            magnification: mag,
            ..Transform::IDENTITY
        }
    }

    #[test]
    fn rotations_are_exact() {
        let p = Point::new(3, 1);
        let at = |a| Affine::placement(Point::new(0, 0), &t(a, false, 1.0)).apply(p);
        assert_eq!(at(90.0), Point::new(-1, 3));
        assert_eq!(at(180.0), Point::new(-3, -1));
        assert_eq!(at(270.0), Point::new(1, -3));
        assert_eq!(at(-90.0), Point::new(1, -3));
    }

    #[test]
    fn reflection_happens_before_rotation() {
        // Reflect (3,1) -> (3,-1), then rotate 90° -> (1,3).
        let a = Affine::placement(Point::new(10, 20), &t(90.0, true, 1.0));
        assert_eq!(a.apply(Point::new(3, 1)), Point::new(11, 23));
    }

    #[test]
    fn magnification_scales_points_and_widths() {
        let a = Affine::placement(Point::new(0, 0), &t(0.0, false, 2.5));
        assert_eq!(a.apply(Point::new(4, -2)), Point::new(10, -5));
        assert!((a.scale() - 2.5).abs() < 1e-12);
    }

    #[test]
    fn inverse_undoes_the_map() {
        let a = Affine::placement(Point::new(7, -3), &t(30.0, true, 2.0));
        let b = a.map_box([1.0, 2.0, 1.0, 2.0]);
        let back = a.inverse().unwrap().map_box(b);
        assert!((back[0] - 1.0).abs() < 1e-9 && (back[1] - 2.0).abs() < 1e-9);
        let flat = Affine::placement(Point::new(0, 0), &t(0.0, false, 0.0));
        assert!(flat.inverse().is_none());
    }

    #[test]
    fn mapped_boxes_contain_rotated_corners() {
        let a = Affine::placement(Point::new(0, 0), &t(90.0, false, 1.0));
        assert_eq!(a.map_box([0.0, 0.0, 10.0, 2.0]), [-2.0, 0.0, 0.0, 10.0]);
    }

    #[test]
    fn composition_applies_inner_first() {
        let parent = Affine::placement(Point::new(100, 0), &t(90.0, false, 1.0));
        let child = Affine::translation(5, 0);
        // Child moves (0,0) to (5,0); parent rotates to (0,5) and shifts to (100,5).
        assert_eq!(
            parent.compose(&child).apply(Point::new(0, 0)),
            Point::new(100, 5)
        );
    }
}
