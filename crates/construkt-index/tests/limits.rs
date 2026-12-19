//! Safety limits: hostile or broken layouts must fail fast, not hang or exhaust memory.

use construkt_core::{Layer, Point};
use construkt_gds::{
    ArrayRef, Boundary, Cell, Element, Library, Path, PathEnd, Reference, Transform, Units,
};
use construkt_index::{BuildLimits, IndexError, LayoutIndex};

const M1: Layer = Layer {
    layer: 68,
    datatype: 20,
};

fn square() -> Element {
    Element::Boundary(Boundary {
        layer: M1,
        points: vec![
            Point::new(0, 0),
            Point::new(10, 0),
            Point::new(10, 10),
            Point::new(0, 10),
        ],
    })
}

fn array_of(cell: &str, n: u16) -> Element {
    Element::Array(ArrayRef {
        cell: cell.to_owned(),
        columns: n,
        rows: n,
        origin: Point::new(0, 0),
        column_end: Point::new(i64::from(n) * 20, 0),
        row_end: Point::new(0, i64::from(n) * 20),
        transform: Transform::IDENTITY,
    })
}

fn library(cells: Vec<Cell>) -> Library {
    Library {
        name: "hostile".to_owned(),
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

/// Four levels of 1000x1000 arrays describe 10^24 shapes in a few hundred bytes.
#[test]
fn array_bomb_fails_fast() {
    let lib = library(vec![
        cell("L0", vec![square()]),
        cell("L1", vec![array_of("L0", 1000)]),
        cell("L2", vec![array_of("L1", 1000)]),
        cell("L3", vec![array_of("L2", 1000)]),
        cell("TOP", vec![array_of("L3", 1000)]),
    ]);
    let started = std::time::Instant::now();
    let err = LayoutIndex::build(&lib, "TOP").unwrap_err();
    assert!(matches!(
        err,
        IndexError::LimitExceeded {
            limit: "placement",
            ..
        }
    ));
    assert!(
        started.elapsed().as_secs() < 30,
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn shape_limit_is_enforced() {
    let lib = library(vec![cell("TOP", vec![square(); 11])]);
    let limits = BuildLimits {
        max_shapes: 10,
        ..BuildLimits::default()
    };
    assert_eq!(
        LayoutIndex::build_with_limits(&lib, "TOP", limits).unwrap_err(),
        IndexError::LimitExceeded {
            limit: "shape",
            max: 10
        }
    );
    assert!(LayoutIndex::build(&lib, "TOP").is_ok());
}

#[test]
fn deep_nesting_is_refused_without_overflowing_the_stack() {
    let mut cells = vec![cell("C0", vec![square()])];
    for i in 1..10_000 {
        cells.push(cell(
            &format!("C{i}"),
            vec![Element::Ref(Reference {
                cell: format!("C{}", i - 1),
                origin: Point::new(0, 0),
                transform: Transform::IDENTITY,
            })],
        ));
    }
    let lib = library(cells);
    assert!(matches!(
        LayoutIndex::build(&lib, "C9999").unwrap_err(),
        IndexError::LimitExceeded {
            limit: "nesting depth",
            ..
        }
    ));
}

#[test]
fn extreme_magnification_is_rejected() {
    let lib = library(vec![
        cell("LEAF", vec![square()]),
        cell(
            "TOP",
            vec![Element::Ref(Reference {
                cell: "LEAF".to_owned(),
                origin: Point::new(0, 0),
                transform: Transform {
                    magnification: 1e300,
                    ..Transform::IDENTITY
                },
            })],
        ),
    ]);
    assert_eq!(
        LayoutIndex::build(&lib, "TOP").unwrap_err(),
        IndexError::CoordinateOutOfRange {
            cell: "LEAF".to_owned()
        }
    );
}

#[test]
fn extreme_magnification_of_negative_coordinates_is_rejected() {
    // A coordinate that saturates to i64::MIN once used to overflow `abs`.
    let below_origin = Element::Boundary(Boundary {
        layer: M1,
        points: vec![
            Point::new(-10, -10),
            Point::new(0, -10),
            Point::new(0, 0),
            Point::new(-10, 0),
        ],
    });
    let lib = library(vec![
        cell("LEAF", vec![below_origin]),
        cell(
            "TOP",
            vec![Element::Ref(Reference {
                cell: "LEAF".to_owned(),
                origin: Point::new(0, 0),
                transform: Transform {
                    magnification: 1e300,
                    ..Transform::IDENTITY
                },
            })],
        ),
    ]);
    assert_eq!(
        LayoutIndex::build(&lib, "TOP").unwrap_err(),
        IndexError::CoordinateOutOfRange {
            cell: "LEAF".to_owned()
        }
    );
}

#[test]
fn huge_wire_end_extensions_are_rejected() {
    let lib = library(vec![cell(
        "TOP",
        vec![Element::Path(Path {
            layer: M1,
            width: 10,
            end: PathEnd::Custom {
                begin: i32::MIN,
                end: i32::MAX,
            },
            points: vec![Point::new(0, 0), Point::new(100, 0)],
        })],
    )]);
    let limits = BuildLimits {
        max_coordinate: 1 << 20,
        ..BuildLimits::default()
    };
    assert_eq!(
        LayoutIndex::build_with_limits(&lib, "TOP", limits).unwrap_err(),
        IndexError::CoordinateOutOfRange {
            cell: "TOP".to_owned()
        }
    );
}
