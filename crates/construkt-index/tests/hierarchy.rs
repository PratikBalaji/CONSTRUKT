//! The index skips whole cells and array copies that cannot touch a query.
//! These tests check that it never skips one that does: on random
//! hierarchies with every kind of placement (any angle, mirroring,
//! magnification, straight and skewed arrays) and every kind of shape, each
//! query must return exactly the shapes that an exhaustive check finds.

use std::ops::ControlFlow;

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{
    ArrayRef, Boundary, Cell, Element, Library, Path, PathEnd, Reference, Text, Transform, Units,
};
use construkt_index::{Geometry, Hit, LayoutIndex};

/// A small deterministic random number generator (64-bit LCG).
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        i64::try_from((self.0 >> 33) % u64::try_from(n).unwrap()).unwrap()
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[usize::try_from(self.next(i64::try_from(items.len()).unwrap())).unwrap()]
    }

    fn point(&mut self, span: i64) -> Point {
        Point::new(self.next(span) - span / 2, self.next(span) - span / 2)
    }
}

const LAYERS: [Layer; 3] = [
    Layer {
        layer: 1,
        datatype: 0,
    },
    Layer {
        layer: 2,
        datatype: 0,
    },
    Layer {
        layer: 3,
        datatype: 5,
    },
];

fn shape(rng: &mut Rng) -> Element {
    let layer = rng.pick(&LAYERS);
    match rng.next(4) {
        0 => {
            let n = 3 + rng.next(4);
            Element::Boundary(Boundary {
                layer,
                points: (0..n).map(|_| rng.point(400)).collect(),
            })
        }
        1 => Element::Box(construkt_gds::BoxElement {
            layer,
            rect: Rect::new(rng.point(400), rng.point(400)),
        }),
        2 => {
            let mut points = vec![rng.point(400)];
            for _ in 0..=rng.next(3) {
                let last = *points.last().unwrap();
                let step = rng.next(200) - 100;
                points.push(match rng.next(3) {
                    0 => Point::new(last.x + step, last.y),
                    1 => Point::new(last.x, last.y + step),
                    _ => rng.point(400),
                });
            }
            let width = i32::try_from(rng.next(41)).unwrap() - 10; // some absolute
            let end = match rng.next(4) {
                0 => PathEnd::Flush,
                1 => PathEnd::Round,
                2 => PathEnd::HalfWidth,
                _ => PathEnd::Custom {
                    begin: i32::try_from(rng.next(60)).unwrap() - 30,
                    end: i32::try_from(rng.next(60)).unwrap() - 30,
                },
            };
            Element::Path(Path {
                layer,
                width,
                end,
                points,
            })
        }
        _ => Element::Text(Text {
            layer,
            position: rng.point(400),
            text: format!("T{}", rng.next(5)),
            transform: Transform::IDENTITY,
        }),
    }
}

fn transform(rng: &mut Rng) -> Transform {
    Transform {
        reflect_x: rng.next(2) == 1,
        magnification: rng.pick(&[1.0, 1.0, 1.0, 0.5, 2.0, 1.7]),
        angle_degrees: rng.pick(&[0.0, 90.0, 180.0, 270.0, 30.0, 45.0, 137.5]),
        ..Transform::IDENTITY
    }
}

fn placement(rng: &mut Rng, cell: &str) -> Element {
    let origin = rng.point(2000);
    let transform = transform(rng);
    if rng.next(2) == 0 {
        return Element::Ref(Reference {
            cell: cell.to_owned(),
            origin,
            transform,
        });
    }
    let (columns, rows) = (
        u16::try_from(1 + rng.next(4)).unwrap(),
        u16::try_from(1 + rng.next(3)).unwrap(),
    );
    let pitch = 300 + rng.next(300);
    let (column, row) = match rng.next(3) {
        0 => (Point::new(pitch, 0), Point::new(0, pitch)),
        1 => (Point::new(0, -pitch), Point::new(pitch, 0)),
        _ => (Point::new(pitch, pitch / 3), Point::new(-pitch / 4, pitch)),
    };
    let end =
        |p: Point, n: u16| Point::new(origin.x + p.x * i64::from(n), origin.y + p.y * i64::from(n));
    Element::Array(ArrayRef {
        cell: cell.to_owned(),
        columns,
        rows,
        origin,
        column_end: end(column, columns),
        row_end: end(row, rows),
        transform,
    })
}

fn design(seed: u64) -> Library {
    let mut rng = Rng(seed);
    let mut cells = Vec::new();
    for i in 0..3 {
        let elements = (0..2 + rng.next(6)).map(|_| shape(&mut rng)).collect();
        cells.push(Cell {
            name: format!("LEAF{i}"),
            elements,
        });
    }
    for i in 0..2 {
        let mut elements: Vec<Element> = (0..rng.next(3)).map(|_| shape(&mut rng)).collect();
        for _ in 0..=rng.next(3) {
            let leaf = format!("LEAF{}", rng.next(3));
            elements.push(placement(&mut rng, &leaf));
        }
        cells.push(Cell {
            name: format!("MID{i}"),
            elements,
        });
    }
    let mut top: Vec<Element> = (0..rng.next(3)).map(|_| shape(&mut rng)).collect();
    for _ in 0..2 + rng.next(3) {
        let child = if rng.next(3) == 0 {
            format!("LEAF{}", rng.next(3))
        } else {
            format!("MID{}", rng.next(2))
        };
        top.push(placement(&mut rng, &child));
    }
    cells.push(Cell {
        name: "TOP".to_owned(),
        elements: top,
    });
    Library {
        name: format!("random{seed}"),
        units: Units::default(),
        cells,
    }
}

type Key = (Layer, [i64; 4], usize, String, String);

fn key(index: &LayoutIndex, hit: &Hit<'_>) -> Key {
    (
        hit.shape.layer,
        [
            hit.shape.bbox.min().x,
            hit.shape.bbox.min().y,
            hit.shape.bbox.max().x,
            hit.shape.bbox.max().y,
        ],
        hit.shape.element,
        hit.cell.to_owned(),
        index.instance_path(&hit.placement),
    )
}

#[test]
fn skipping_never_misses_a_shape() {
    let everything = Rect::new(Point::new(-1 << 40, -1 << 40), Point::new(1 << 40, 1 << 40));
    for seed in 0..60 {
        let library = design(seed);
        let index = LayoutIndex::build(&library, "TOP").unwrap();
        let all = index.query(everything, None);
        assert_eq!(all.len() as u64, index.len(), "seed {seed}");

        let bounds = index.bounds().unwrap();
        for hit in &all {
            let (lo, hi) = (hit.shape.bbox.min(), hit.shape.bbox.max());
            assert!(
                bounds.min().x <= lo.x
                    && bounds.min().y <= lo.y
                    && hi.x <= bounds.max().x
                    && hi.y <= bounds.max().y,
                "seed {seed}: {:?} outside bounds {bounds:?}",
                hit.shape.bbox
            );
        }
        let mut rng = Rng(seed ^ 0xABCD);
        let span = (bounds.max().x - bounds.min().x).max(bounds.max().y - bounds.min().y) + 1;
        for _ in 0..150 {
            let corner = Point::new(
                bounds.min().x + rng.next(span),
                bounds.min().y + rng.next(span),
            );
            let size = rng.pick(&[0, 1, 5, 50, 400]);
            let region = Rect::new(corner, Point::new(corner.x + size, corner.y + size));
            let layers = (rng.next(2) == 0).then(|| [rng.pick(&LAYERS)]);
            let layers = layers.as_ref().map(<[Layer; 1]>::as_slice);

            let mut got: Vec<Key> = index
                .query(region, layers)
                .iter()
                .map(|h| key(&index, h))
                .collect();
            let mut want: Vec<Key> = all
                .iter()
                .filter(|h| layers.is_none_or(|ls| ls.contains(&h.shape.layer)))
                .filter(|h| h.shape.intersects(&region))
                .map(|h| key(&index, h))
                .collect();
            got.sort();
            want.sort();
            assert_eq!(
                got, want,
                "seed {seed}, region {region:?}, layers {layers:?}"
            );
        }
    }
}

#[test]
fn finds_every_matching_label() {
    let everything = Rect::new(Point::new(-1 << 40, -1 << 40), Point::new(1 << 40, 1 << 40));
    for seed in 0..60 {
        let library = design(seed);
        let index = LayoutIndex::build(&library, "TOP").unwrap();
        let mut want: Vec<Key> = index
            .query(everything, None)
            .iter()
            .filter(|h| matches!(&h.shape.geometry, Geometry::Label { text, .. } if text == "T1"))
            .map(|h| key(&index, h))
            .collect();
        let mut got = Vec::new();
        index.find_labels(
            |t| t == "T1",
            |h| {
                got.push(key(&index, &h));
                ControlFlow::Continue(())
            },
        );
        got.sort();
        want.sort();
        assert_eq!(got, want, "seed {seed}");

        let mut labels = 0_u64;
        index.find_labels(
            |_| true,
            |_| {
                labels += 1;
                ControlFlow::Continue(())
            },
        );
        assert_eq!(labels, index.label_count(), "seed {seed}");
    }
}

#[test]
fn a_cell_used_many_times_is_stored_once() {
    let leaf = Cell {
        name: "LEAF".to_owned(),
        elements: vec![Element::Boundary(Boundary {
            layer: LAYERS[0],
            points: vec![
                Point::new(0, 0),
                Point::new(10, 0),
                Point::new(10, 10),
                Point::new(0, 10),
            ],
        })],
    };
    let grid = |cell: &str, name: &str| Cell {
        name: name.to_owned(),
        elements: vec![Element::Array(ArrayRef {
            cell: cell.to_owned(),
            columns: 1000,
            rows: 1000,
            origin: Point::new(0, 0),
            column_end: Point::new(20 * 1000, 0),
            row_end: Point::new(0, 20 * 1000),
            transform: Transform::IDENTITY,
        })],
    };
    // A million copies of 2,500 copies: 2.5 billion squares.
    let mut middle = grid("LEAF", "MIDDLE");
    middle.elements.truncate(1);
    let mut top = grid("MIDDLE", "TOP");
    if let Element::Array(a) = &mut top.elements[0] {
        (a.columns, a.rows) = (50, 50);
        a.column_end = Point::new(20_000 * 50, 0);
        a.row_end = Point::new(0, 20_000 * 50);
    }
    let library = Library {
        name: "big".to_owned(),
        units: Units::default(),
        cells: vec![leaf, middle, top],
    };
    let started = std::time::Instant::now();
    let index = LayoutIndex::build(&library, "TOP").unwrap();
    assert_eq!(index.len(), 2_500_000_000);
    let hits = index.query(
        Rect::new(Point::new(20_005, 5), Point::new(20_005, 5)),
        None,
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(
        index.instance_path(&hits[0].placement),
        "TOP/MIDDLE#e0[1,0]/LEAF#e0[0,0]"
    );
    assert!(
        started.elapsed().as_secs() < 5,
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn counts_copies_of_each_cell() {
    let library = design(3);
    let index = LayoutIndex::build(&library, "TOP").unwrap();
    let everything = Rect::new(Point::new(-1 << 40, -1 << 40), Point::new(1 << 40, 1 << 40));
    let mut seen = std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for hit in index.query(everything, None) {
        seen.entry(hit.cell.to_owned())
            .or_default()
            .insert(index.instance_path(&hit.placement));
    }
    for placed in index.placed_cells() {
        if let Some(paths) = seen.get(placed.name) {
            assert_eq!(placed.copies, paths.len() as u64, "{}", placed.name);
        }
    }
    assert_eq!(index.placed_cells()[0].name, "TOP");
    assert_eq!(index.placed_cells()[0].copies, 1);
}

#[test]
fn placements_hold_their_shapes_and_are_found_by_region() {
    let everything = Rect::new(Point::new(-1 << 40, -1 << 40), Point::new(1 << 40, 1 << 40));
    for seed in 0..60 {
        let library = design(seed);
        let index = LayoutIndex::build(&library, "TOP").unwrap();
        for hit in index.query(everything, None) {
            let placed = index.placed(&hit.placement).unwrap();
            assert_eq!(placed.cell, hit.cell, "seed {seed}");
            assert_eq!(
                placed.bbox.union(&hit.shape.bbox),
                placed.bbox,
                "seed {seed}: a shape sticks out of its cell"
            );
        }

        let collect = |region| {
            let mut out: Vec<(String, Rect)> = Vec::new();
            assert!(index.each_placement(region, |p| {
                assert_eq!(index.placed(&p.placement).unwrap().bbox, p.bbox);
                out.push((index.instance_path(&p.placement), p.bbox));
                ControlFlow::Continue(())
            }));
            out
        };
        let all = collect(None);
        let mut rng = Rng(seed ^ 0x1234);
        for _ in 0..50 {
            let corner = rng.point(4000);
            let region = Rect::new(corner, Point::new(corner.x + 300, corner.y + 300));
            let mut want = all.clone();
            want.retain(|(_, bbox)| bbox.intersects(&region));
            assert_eq!(collect(Some(region)), want, "seed {seed}");
        }
        let stopped = !index.each_placement(None, |_| ControlFlow::Break(()));
        assert_eq!(stopped, !all.is_empty());
    }
}

/// A row of 200 copies of `cell`, 10 apart, placed in the top cell with the
/// given size and angle.
fn row_of(cell: Cell, magnification: f64, angle_degrees: f64) -> LayoutIndex {
    let mut row = Cell::new("ROW");
    row.elements.push(Element::Array(ArrayRef {
        cell: cell.name.clone(),
        origin: Point::new(0, 0),
        transform: Transform::IDENTITY,
        columns: 200,
        rows: 1,
        column_end: Point::new(2000, 0),
        row_end: Point::new(0, 1000),
    }));
    let mut top = Cell::new("TOP");
    top.elements.push(Element::Ref(Reference {
        cell: "ROW".into(),
        origin: Point::new(0, 0),
        transform: Transform {
            magnification,
            angle_degrees,
            ..Transform::IDENTITY
        },
    }));
    let mut library = Library::new("rows", Units::default());
    library.cells = vec![cell, row, top];
    LayoutIndex::build(&library, "TOP").unwrap()
}

/// Checks that asking for a small region finds the same placements as
/// looking at all of them.
fn check_regions(index: &LayoutIndex) {
    let collect = |region| {
        let mut out = Vec::new();
        index.each_placement(region, |p| {
            out.push((index.instance_path(&p.placement), p.bbox));
            ControlFlow::Continue(())
        });
        out
    };
    let all = collect(None);
    let bounds = index.bounds().unwrap();
    let (lo, hi) = (bounds.min(), bounds.max());
    let mut found = 0;
    for i in 0..=20 {
        for j in 0..=20 {
            let corner = Point::new(lo.x + (hi.x - lo.x) * i / 20, lo.y + (hi.y - lo.y) * j / 20);
            let region = Rect::new(corner, Point::new(corner.x + 2, corner.y + 2));
            let mut want = all.clone();
            want.retain(|(_, bbox)| bbox.intersects(&region));
            found += want.len();
            assert_eq!(collect(Some(region)), want, "at {corner:?}");
        }
    }
    assert!(found > 0);
}

#[test]
fn placements_with_absolute_wire_widths_are_found_by_region() {
    // A negative GDSII width does not scale, so in a shrunken row each wire
    // is far wider than its cell's box suggests.
    for magnification in [0.1, 1.0, 10.0] {
        let mut wire = Cell::new("WIRE");
        wire.elements.push(Element::Path(Path {
            layer: LAYERS[0],
            width: -100,
            end: PathEnd::Flush,
            points: vec![Point::new(0, 0), Point::new(0, 200)],
        }));
        check_regions(&row_of(wire, magnification, 0.0));
    }
}

#[test]
fn placements_in_tilted_arrays_are_found_by_region() {
    // The upright box around a tilted square reaches beyond the square.
    let mut square = Cell::new("SQUARE");
    square
        .elements
        .push(Element::Box(construkt_gds::BoxElement {
            layer: LAYERS[0],
            rect: Rect::new(Point::new(0, 0), Point::new(1000, 1000)),
        }));
    check_regions(&row_of(square, 1.0, 45.0));
}
