//! Integration tests for the layout index.

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{
    read_file, ArrayRef, Boundary, Cell, Element, Library, Path, PathEnd, Reference, Text,
    Transform, Units,
};
use construkt_index::{Geometry, IndexError, LayoutIndex};

const M1: Layer = Layer {
    layer: 68,
    datatype: 20,
};
const LABEL: Layer = Layer {
    layer: 68,
    datatype: 5,
};

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Rect {
    Rect::new(Point::new(x0, y0), Point::new(x1, y1))
}

fn square(layer: Layer, x: i64, y: i64, size: i64) -> Element {
    Element::Boundary(Boundary {
        layer,
        points: vec![
            Point::new(x, y),
            Point::new(x + size, y),
            Point::new(x + size, y + size),
            Point::new(x, y + size),
        ],
    })
}

fn reference(cell: &str, x: i64, y: i64, transform: Transform) -> Element {
    Element::Ref(Reference {
        cell: cell.to_owned(),
        origin: Point::new(x, y),
        transform,
    })
}

fn library(cells: Vec<Cell>) -> Library {
    Library {
        name: "test".to_owned(),
        units: Units::default(),
        cells,
    }
}

fn cell(name: &str, elements: Vec<Element>) -> Cell {
    Cell {
        name: name.to_owned(),
        elements,
    }
}

#[test]
fn places_references_in_world_coordinates() {
    let lib = library(vec![
        cell("LEAF", vec![square(M1, 0, 0, 10)]),
        cell(
            "TOP",
            vec![reference(
                "LEAF",
                1000,
                0,
                Transform {
                    angle_degrees: 90.0,
                    ..Transform::IDENTITY
                },
            )],
        ),
    ]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    assert_eq!(index.len(), 1);
    // Rotating the 10x10 square by 90° about the origin puts it at x in [-10, 0].
    assert_eq!(index.bounds(), Some(rect(990, 0, 1000, 10)));
    let hits = index.query(rect(995, 5, 995, 5), None);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].cell, "LEAF");
    assert_eq!(index.instance_path(&hits[0].placement), "TOP/LEAF#e0");
}

#[test]
fn expands_arrays_with_positions_in_the_path() {
    let lib = library(vec![
        cell("BIT", vec![square(M1, 0, 0, 10)]),
        cell(
            "TOP",
            vec![Element::Array(ArrayRef {
                cell: "BIT".to_owned(),
                columns: 3,
                rows: 2,
                origin: Point::new(0, 0),
                column_end: Point::new(300, 0),
                row_end: Point::new(0, 200),
                transform: Transform::IDENTITY,
            })],
        ),
    ]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    assert_eq!(index.len(), 6);
    let hits = index.query(rect(205, 105, 205, 105), Some(&[M1]));
    assert_eq!(hits.len(), 1);
    assert_eq!(index.instance_path(&hits[0].placement), "TOP/BIT#e0[2,1]");
}

#[test]
fn query_is_exact_not_just_bounding_box() {
    let l_shape = Element::Boundary(Boundary {
        layer: M1,
        points: [(0, 0), (100, 0), (100, 40), (40, 40), (40, 100), (0, 100)]
            .iter()
            .map(|&(x, y)| Point::new(x, y))
            .collect(),
    });
    let lib = library(vec![cell("TOP", vec![l_shape])]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    assert!(index.query(rect(50, 50, 90, 90), None).is_empty());
    assert_eq!(index.query(rect(50, 30, 90, 90), None).len(), 1);
}

#[test]
fn filters_by_layer_and_indexes_labels() {
    let lib = library(vec![cell(
        "TOP",
        vec![
            square(M1, 0, 0, 10),
            Element::Text(Text {
                layer: LABEL,
                position: Point::new(5, 5),
                text: "VDD".to_owned(),
                transform: Transform::IDENTITY,
            }),
        ],
    )]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    let region = rect(0, 0, 10, 10);
    assert_eq!(index.query(region, None).len(), 2);
    let labels = index.query(region, Some(&[LABEL]));
    assert_eq!(labels.len(), 1);
    assert!(matches!(&labels[0].shape.geometry, Geometry::Label { text, .. } if text == "VDD"));
}

#[test]
fn wires_cover_their_width() {
    let lib = library(vec![cell(
        "TOP",
        vec![Element::Path(Path {
            layer: M1,
            width: 20,
            end: PathEnd::Flush,
            points: vec![Point::new(0, 0), Point::new(100, 0)],
        })],
    )]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    assert_eq!(index.query(rect(50, 10, 50, 10), None).len(), 1);
    assert!(index.query(rect(50, 11, 50, 11), None).is_empty());
    assert!(
        index.query(rect(101, 0, 101, 0), None).is_empty(),
        "flush end"
    );
}

fn wire(width: i32, end: PathEnd, points: &[(i64, i64)]) -> Element {
    Element::Path(Path {
        layer: M1,
        width,
        end,
        points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
    })
}

/// Does a one-point query at `(x, y)` hit anything?
fn hits(index: &LayoutIndex, x: i64, y: i64) -> bool {
    !index.query(rect(x, y, x, y), None).is_empty()
}

#[test]
fn odd_width_wires_keep_their_full_width() {
    // Width 5 spans y = -2.5..2.5 and, with half-width ends, x = -2.5..102.5.
    let lib = library(vec![cell(
        "TOP",
        vec![wire(5, PathEnd::HalfWidth, &[(0, 0), (100, 0)])],
    )]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    // Every integer point inside the true outline hits; the first outside misses.
    assert!(hits(&index, 50, 2) && hits(&index, 50, -2));
    assert!(!hits(&index, 50, 3) && !hits(&index, 50, -3));
    assert!(hits(&index, 102, 0) && hits(&index, -2, 0));
    assert!(!hits(&index, 103, 0) && !hits(&index, -3, 0));
    // A region reaching into the half unit beyond y = 2 still counts.
    assert_eq!(index.query(rect(40, 2, 60, 9), None).len(), 1);
}

#[test]
fn bounds_cover_wires_in_magnified_cells() {
    let magnified = |m: f64| Transform {
        magnification: m,
        ..Transform::IDENTITY
    };
    // An absolute width keeps 100 at magnification 0.1: y = -50..50.
    let lib = library(vec![
        cell("W", vec![wire(-100, PathEnd::Flush, &[(0, 0), (100, 0)])]),
        cell("TOP", vec![reference("W", 0, 0, magnified(0.1))]),
    ]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    let b = index.bounds().unwrap();
    assert!(b.min().y <= -50 && b.max().y >= 50, "{b:?}");
    assert!(hits(&index, 5, 49));

    // Width 1 at magnification 100 is 100 wide: y = -50..50.
    let lib = library(vec![
        cell("W", vec![wire(1, PathEnd::Flush, &[(0, 0), (1, 0)])]),
        cell("TOP", vec![reference("W", 0, 0, magnified(100.0))]),
    ]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    let b = index.bounds().unwrap();
    assert!(b.min().y <= -50 && b.max().y >= 50, "{b:?}");
    assert!(hits(&index, 50, 49));
}

#[test]
fn round_ends_are_round_not_square() {
    // Width 20: each end is a half disk of radius 10.
    let lib = library(vec![cell(
        "TOP",
        vec![wire(20, PathEnd::Round, &[(0, 0), (100, 0)])],
    )]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    assert!(hits(&index, 110, 0), "tip of the cap");
    assert!(hits(&index, 106, 8), "6² + 8² = 10², on the arc");
    assert!(
        !hits(&index, 108, 8),
        "inside a square end, outside the round one"
    );
    assert!(!hits(&index, -8, -8), "same at the start");
    assert!(!hits(&index, 111, 0));
    // The bounding box still includes the caps.
    assert_eq!(index.bounds(), Some(rect(-10, -10, 110, 10)));
}

#[test]
fn custom_end_extensions_scale_with_magnification() {
    let lib = library(vec![
        cell(
            "LEAF",
            vec![wire(
                10,
                PathEnd::Custom { begin: 4, end: 6 },
                &[(0, 0), (100, 0)],
            )],
        ),
        cell(
            "TOP",
            vec![reference(
                "LEAF",
                0,
                0,
                Transform {
                    magnification: 2.0,
                    ..Transform::IDENTITY
                },
            )],
        ),
    ]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    // At 2x: wire from x = 0 to 200, extended by 8 before and 12 after.
    assert!(hits(&index, -8, 0) && !hits(&index, -9, 0));
    assert!(hits(&index, 212, 0) && !hits(&index, 213, 0));
    assert!(hits(&index, 100, 10) && !hits(&index, 100, 11));
}

#[test]
fn reports_bad_hierarchies() {
    let missing = library(vec![cell(
        "TOP",
        vec![reference("GHOST", 0, 0, Transform::IDENTITY)],
    )]);
    assert!(matches!(
        LayoutIndex::build(&missing, "TOP"),
        Err(IndexError::MissingReference { .. })
    ));

    let looped = library(vec![
        cell("A", vec![reference("B", 0, 0, Transform::IDENTITY)]),
        cell("B", vec![reference("A", 0, 0, Transform::IDENTITY)]),
    ]);
    assert_eq!(
        LayoutIndex::build(&looped, "A").unwrap_err(),
        IndexError::Cycle(vec!["A".into(), "B".into(), "A".into()])
    );

    assert!(matches!(
        LayoutIndex::build(&looped, "NOPE"),
        Err(IndexError::UnknownCell(_))
    ));
}

/// Compares the index against a brute-force scan on a pseudo-random layout.
#[test]
fn matches_brute_force_on_random_layout() {
    // Small deterministic generator so the test needs no extra dependencies.
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = |bound: i64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        i64::try_from(seed % u64::try_from(bound).unwrap()).unwrap()
    };
    let layers = [
        M1,
        LABEL,
        Layer {
            layer: 1,
            datatype: 0,
        },
    ];
    let elements: Vec<Element> = (0..2000)
        .map(|i| square(layers[i % 3], next(10_000), next(10_000), 1 + next(200)))
        .collect();
    let lib = library(vec![cell("TOP", elements)]);
    let index = LayoutIndex::build(&lib, "TOP").unwrap();

    for _ in 0..200 {
        let (x, y) = (next(10_000), next(10_000));
        let region = rect(x, y, x + next(800), y + next(800));
        let layer = [layers[usize::try_from(next(3)).unwrap()]];
        let mut fast: Vec<usize> = index
            .query(region, Some(&layer))
            .iter()
            .map(|h| h.shape.element)
            .collect();
        let mut slow: Vec<usize> = lib.cells[0]
            .elements
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let Element::Boundary(b) = e else {
                    return false;
                };
                b.layer == layer[0] && Rect::bounding(&b.points).unwrap().intersects(&region)
            })
            .map(|(i, _)| i)
            .collect();
        fast.sort_unstable();
        slow.sort_unstable();
        assert_eq!(fast, slow, "region {region:?}");
    }
}

#[test]
fn indexes_gdstk_fixture() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../construkt-gds/tests/fixtures/gdstk_inverter.gds"
    );
    let lib = read_file(path).unwrap();
    let index = LayoutIndex::build(&lib, "TOP").unwrap();
    // One reflected+rotated INV plus a 4x2 array: 9 placements x 3 shapes.
    assert_eq!(index.len(), 27);

    // The array's column 3, row 1 inverter has its body at x in [1380, 1840], y in [2720, 5440].
    let hits = index.query(
        rect(1500, 4000, 1500, 4000),
        Some(&[Layer {
            layer: 66,
            datatype: 20,
        }]),
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(index.instance_path(&hits[0].placement), "TOP/INV#e1[3,1]");
}
