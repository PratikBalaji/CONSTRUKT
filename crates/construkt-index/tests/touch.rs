//! Shape against shape: which placed shapes overlap or touch.

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Boundary, Cell, Element, Library, Path, PathEnd, Units};
use construkt_index::{Hit, LayoutIndex, Outline};

const LAYER: Layer = Layer {
    layer: 1,
    datatype: 0,
};

fn points(ps: &[(i64, i64)]) -> Vec<Point> {
    ps.iter().map(|&(x, y)| Point::new(x, y)).collect()
}

fn polygon(ps: &[(i64, i64)]) -> Element {
    Element::Boundary(Boundary {
        layer: LAYER,
        points: points(ps),
    })
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Element {
    polygon(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

fn wire(width: i32, end: PathEnd, ps: &[(i64, i64)]) -> Element {
    Element::Path(Path {
        layer: LAYER,
        width,
        end,
        points: points(ps),
    })
}

/// Do the two shapes touch? Also checks that the order does not matter and
/// that searching the outline's boxes would have found the other shape.
fn touch(a: Element, b: Element) -> bool {
    let mut cell = Cell::new("TOP");
    cell.elements = vec![a, b];
    let mut library = Library::new("touch", Units::default());
    library.cells.push(cell);
    let index = LayoutIndex::build(&library, "TOP").unwrap();
    let everywhere = Rect::new(Point::new(-100_000, -100_000), Point::new(100_000, 100_000));
    let mut hits: Vec<Hit<'_>> = index.query(everywhere, None);
    hits.sort_by_key(|h| h.shape.element);
    let [a, b] = &hits[..] else {
        panic!("expected two shapes, got {}", hits.len())
    };
    let answer = a.shape.touches(&b.shape);
    assert_eq!(answer, b.shape.touches(&a.shape), "order must not matter");
    if answer {
        for (from, to) in [(a, b), (b, a)] {
            assert!(
                Outline::of(&from.shape)
                    .boxes()
                    .any(|region| to.shape.intersects(&region)),
                "a search around one shape must find the other"
            );
        }
    }
    answer
}

#[test]
fn shared_edges_and_corners_count_but_gaps_do_not() {
    assert!(touch(rect(0, 0, 10, 10), rect(10, 0, 20, 10)), "edge");
    assert!(touch(rect(0, 0, 10, 10), rect(10, 10, 20, 20)), "corner");
    assert!(!touch(rect(0, 0, 10, 10), rect(11, 0, 20, 10)), "one unit");
}

#[test]
fn overlapping_boxes_are_not_enough() {
    // A square in the empty corner of an L.
    let l = polygon(&[(0, 0), (100, 0), (100, 10), (10, 10), (10, 100), (0, 100)]);
    assert!(!touch(l.clone(), rect(20, 20, 90, 90)));
    assert!(touch(l, rect(10, 20, 90, 90)));
}

#[test]
fn a_shape_inside_another_touches_unless_it_sits_in_a_hole() {
    let triangle = polygon(&[(45, 45), (55, 45), (50, 55)]);
    assert!(touch(rect(0, 0, 100, 100), triangle.clone()));
    // A frame, drawn as one outline that walks in along a cut and back out.
    let frame = polygon(&[
        (0, 0),
        (100, 0),
        (100, 100),
        (0, 100),
        (0, 0),
        (20, 20),
        (20, 80),
        (80, 80),
        (80, 20),
        (20, 20),
    ]);
    assert!(!touch(frame.clone(), triangle));
    assert!(touch(frame, polygon(&[(45, 45), (55, 45), (50, 85)])));
}

#[test]
fn odd_width_wires_meet_at_half_units() {
    // Width 5 around y = 0 and y = 5: both edges are at y = 2.5.
    let first = wire(5, PathEnd::Flush, &[(0, 0), (100, 0)]);
    let second = |y| wire(5, PathEnd::Flush, &[(0, y), (100, y)]);
    assert!(touch(first.clone(), second(5)));
    assert!(!touch(first, second(6)));
}

#[test]
fn slanted_wires_are_followed_closely() {
    let diagonal = wire(10, PathEnd::Flush, &[(0, 0), (1000, 1000)]);
    // Well inside the segment's bounding box, far from the wire.
    assert!(!touch(diagonal.clone(), rect(600, 0, 1000, 400)));
    // The wire's edge crosses y = 400 at x = 400 + 5√2, about 407.07.
    assert!(touch(diagonal.clone(), rect(407, 300, 500, 400)));
    assert!(!touch(diagonal, rect(408, 300, 500, 400)));
}

#[test]
fn slanted_corners_are_mitered() {
    // Up at 45°, then down at 45°: the outer corner is a sharp tip at
    // y = 100 + 10√2, about 114.14.
    let roof = wire(20, PathEnd::Flush, &[(0, 0), (100, 100), (200, 0)]);
    assert!(touch(roof.clone(), rect(50, 114, 150, 200)));
    assert!(!touch(roof, rect(50, 115, 150, 200)));
    // A square end at 45° reaches as far, in the wire's direction.
    let square = wire(20, PathEnd::HalfWidth, &[(0, 0), (100, 100)]);
    assert!(touch(square.clone(), rect(114, 50, 200, 150)));
    assert!(!touch(square, rect(115, 50, 200, 150)));
    // Turning back sharply does not grow a spike.
    let hairpin = wire(20, PathEnd::Flush, &[(0, 0), (1000, 10), (0, 20)]);
    assert!(!touch(hairpin, rect(1020, -100, 1100, 100)));
}

#[test]
fn round_ends_are_disks() {
    let round = |x, y| wire(20, PathEnd::Round, &[(x, y), (x + 100, y)]);
    // The caps' centers are 12, 16 apart: exactly two radii.
    assert!(touch(round(0, 0), round(112, 16)));
    assert!(!touch(round(0, 0), round(113, 16)));
    // Disk against a slanted edge, and against a rectangle's corner.
    let slanted = |x| polygon(&[(x, 0), (x + 50, 50), (x + 50, -50)]);
    assert!(touch(round(0, 0), slanted(110)));
    assert!(!touch(round(0, 0), slanted(111)));
    assert!(touch(round(0, 0), rect(106, 8, 120, 20)));
    assert!(!touch(round(0, 0), rect(107, 8, 120, 20)));
    // A disk's edge against the middle of a slanted side.
    let side = |x| polygon(&[(x, 100), (x + 200, -100), (x + 200, 100)]);
    assert!(touch(round(0, 0), side(14)));
    assert!(!touch(round(0, 0), side(15)));
}
