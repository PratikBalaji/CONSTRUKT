//! Integration tests for the GDSII reader and writer.

use construkt_core::{Layer, Point, Rect};
use construkt_gds::{
    read, write, ArrayRef, Boundary, BoxElement, Cell, Element, Error, Library, Path, PathEnd,
    Reference, Text, Transform, Units,
};

const fn layer(layer: u16, datatype: u16) -> Layer {
    Layer { layer, datatype }
}

/// A small but complete library that uses every element kind.
fn sample_library() -> Library {
    let mut inv = Cell::new("INV");
    inv.elements = vec![
        Element::Boundary(Boundary {
            layer: layer(66, 20),
            points: vec![
                Point::new(0, 0),
                Point::new(460, 0),
                Point::new(460, 2720),
                Point::new(0, 2720),
            ],
        }),
        Element::Path(Path {
            layer: layer(68, 20),
            width: 170,
            end: PathEnd::Custom { begin: 10, end: -5 },
            points: vec![Point::new(85, 0), Point::new(85, 2720)],
        }),
        Element::Box(BoxElement {
            layer: layer(235, 4),
            rect: Rect::new(Point::new(0, 0), Point::new(460, 2720)),
        }),
        Element::Text(Text {
            layer: layer(68, 5),
            position: Point::new(85, 1360),
            text: "Y".to_owned(),
            transform: Transform {
                angle_degrees: 90.0,
                ..Transform::IDENTITY
            },
        }),
    ];

    let mut top = Cell::new("TOP");
    top.elements = vec![
        Element::Ref(Reference {
            cell: "INV".to_owned(),
            origin: Point::new(-1000, 500),
            transform: Transform {
                reflect_x: true,
                magnification: 2.0,
                angle_degrees: 270.0,
                absolute_magnification: false,
                absolute_angle: true,
            },
        }),
        Element::Array(ArrayRef {
            cell: "INV".to_owned(),
            columns: 4,
            rows: 2,
            origin: Point::new(0, 0),
            column_end: Point::new(4 * 460, 0),
            row_end: Point::new(0, 2 * 2720),
            transform: Transform::IDENTITY,
        }),
    ];

    Library {
        name: "sky130_demo".to_owned(),
        units: Units::default(),
        cells: vec![inv, top],
    }
}

#[test]
fn round_trips_every_element_kind() {
    let library = sample_library();
    let bytes = write(&library, Vec::new()).unwrap();
    let read_back = read(bytes.as_slice()).unwrap();
    assert_eq!(read_back, library);
}

#[test]
fn output_is_deterministic() {
    let library = sample_library();
    let a = write(&library, Vec::new()).unwrap();
    let b = write(&library, Vec::new()).unwrap();
    assert_eq!(a, b);
}

#[test]
fn finds_top_cells_and_array_pitch() {
    let library = sample_library();
    let tops: Vec<&str> = library
        .top_cells()
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(tops, ["TOP"]);

    let top = library.cell("TOP").unwrap();
    let Element::Array(array) = &top.elements[1] else {
        panic!("expected an array reference");
    };
    assert_eq!(array.column_pitch(), Point::new(460, 0));
    assert_eq!(array.row_pitch(), Point::new(0, 2720));
}

/// Builds raw GDSII bytes by hand, independent of the crate's writer.
struct Raw(Vec<u8>);

impl Raw {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn record(mut self, rtype: u8, dtype: u8, payload: &[u8]) -> Self {
        let len = u16::try_from(payload.len() + 4).unwrap();
        self.0.extend_from_slice(&len.to_be_bytes());
        self.0.extend_from_slice(&[rtype, dtype]);
        self.0.extend_from_slice(payload);
        self
    }

    fn i16s(self, rtype: u8, values: &[i16]) -> Self {
        let payload: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
        self.record(rtype, 2, &payload)
    }

    fn i32s(self, rtype: u8, values: &[i32]) -> Self {
        let payload: Vec<u8> = values.iter().flat_map(|v| v.to_be_bytes()).collect();
        self.record(rtype, 3, &payload)
    }

    fn ascii(self, rtype: u8, s: &[u8]) -> Self {
        self.record(rtype, 6, s)
    }

    fn empty(self, rtype: u8) -> Self {
        self.record(rtype, 0, &[])
    }

    /// HEADER, BGNLIB, LIBNAME "LIB", UNITS (1e-3, 1e-9).
    fn library_header(self) -> Self {
        self.i16s(0x00, &[600])
            .i16s(0x01, &[0; 12])
            .ascii(0x02, b"LIB\0")
            .record(
                0x03,
                5,
                &[
                    0x3E, 0x41, 0x89, 0x37, 0x4B, 0xC6, 0xA7, 0xEF, // 1e-3
                    0x39, 0x44, 0xB8, 0x2F, 0xA0, 0x9B, 0x5A, 0x54, // 1e-9
                ],
            )
    }
}

#[test]
fn reads_hand_built_stream_and_skips_unknown_records() {
    let bytes = Raw::new()
        .library_header()
        .i16s(0x05, &[0; 12])
        .ascii(0x06, b"CELL")
        .empty(0x08) // BOUNDARY
        .i16s(0x26, &[0]) // ELFLAGS: ignored
        .i16s(0x0D, &[1]) // LAYER
        .i16s(0x0E, &[2]) // DATATYPE
        .i32s(0x10, &[0, 0, 10, 0, 10, 10, 0, 0]) // closed triangle
        .i16s(0x2B, &[1]) // PROPATTR: ignored
        .ascii(0x2C, b"net1") // PROPVALUE: ignored
        .empty(0x11) // ENDEL
        .empty(0x07) // ENDSTR
        .empty(0x04) // ENDLIB
        .0;

    let library = read(bytes.as_slice()).unwrap();
    assert_eq!(library.name, "LIB");
    assert!((library.units.meters_per_db_unit - 1e-9).abs() < 1e-24);

    let cell = library.cell("CELL").unwrap();
    assert_eq!(
        cell.elements,
        [Element::Boundary(Boundary {
            layer: layer(1, 2),
            points: vec![Point::new(0, 0), Point::new(10, 0), Point::new(10, 10)],
        })]
    );
}

fn assert_malformed(bytes: &[u8], needle: &str) {
    match read(bytes) {
        Err(Error::Malformed { message, .. }) => {
            assert!(message.contains(needle), "unexpected message: {message}");
        }
        other => panic!("expected a malformed-stream error, got {other:?}"),
    }
}

#[test]
fn rejects_truncated_stream() {
    let bytes = Raw::new().library_header().0;
    assert_malformed(&bytes, "before ENDLIB");
    assert_malformed(&bytes[..bytes.len() - 3], "middle of a record");
}

#[test]
fn rejects_invalid_record_length() {
    assert_malformed(&[0x00, 0x03, 0x00, 0x02], "invalid record length");
}

#[test]
fn rejects_element_without_layer() {
    let bytes = Raw::new()
        .library_header()
        .i16s(0x05, &[0; 12])
        .ascii(0x06, b"CELL")
        .empty(0x08)
        .i32s(0x10, &[0, 0, 10, 0, 10, 10, 0, 0])
        .empty(0x11)
        .empty(0x07)
        .empty(0x04)
        .0;
    assert_malformed(&bytes, "missing LAYER");
}

#[test]
fn rejects_coordinates_outside_gdsii_range() {
    let mut library = Library::new("big", Units::default());
    let mut cell = Cell::new("C");
    cell.elements.push(Element::Ref(Reference {
        cell: "X".to_owned(),
        origin: Point::new(i64::from(i32::MAX) + 1, 0),
        transform: Transform::IDENTITY,
    }));
    library.cells.push(cell);
    assert!(matches!(
        write(&library, Vec::new()),
        Err(Error::Unrepresentable(_))
    ));
}
