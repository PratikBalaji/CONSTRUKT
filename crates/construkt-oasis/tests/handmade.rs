//! Small files written byte by byte, for records that the fixture writers
//! do not produce: compact trapezoids, relative coordinates, every
//! repetition and point-list form, forward name references, and limits.

use construkt_core::Point;
use construkt_gds::Element;
use construkt_oasis::{read, read_with_limits, Error, Limits};

/// Builds an OASIS byte stream.
#[derive(Default)]
struct File(Vec<u8>);

impl File {
    fn new() -> Self {
        let mut f = Self(construkt_oasis::MAGIC.to_vec());
        // START: version "1.0", 1000 units per micron, tables at the end.
        f.u(1).s("1.0").u(0).u(1000).u(1);
        f
    }
    fn u(&mut self, mut v: u64) -> &mut Self {
        loop {
            let low = u8::try_from(v & 0x7f).unwrap();
            v >>= 7;
            if v == 0 {
                self.0.push(low);
                return self;
            }
            self.0.push(low | 0x80);
        }
    }
    fn i(&mut self, v: i64) -> &mut Self {
        let sign = u64::from(v < 0);
        self.u((v.unsigned_abs() << 1) | sign)
    }
    fn b(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn s(&mut self, text: &str) -> &mut Self {
        self.u(text.len() as u64);
        self.0.extend(text.as_bytes());
        self
    }
    fn end(&mut self) -> Vec<u8> {
        self.u(2);
        self.0.resize(self.0.len() + 255, 0);
        std::mem::take(&mut self.0)
    }
}

/// Bytes to append, and the offsets or points they should produce.
type Case = (Box<dyn Fn(&mut File)>, Vec<Point>);

fn points(e: &Element) -> Vec<Point> {
    match e {
        Element::Boundary(b) => b.points.clone(),
        Element::Box(b) => vec![b.rect.min(), b.rect.max()],
        Element::Path(p) => p.points.clone(),
        Element::Text(t) => vec![t.position],
        Element::Ref(r) => vec![r.origin],
        Element::Array(a) => vec![a.origin, a.column_end, a.row_end],
    }
}

fn p(x: i64, y: i64) -> Point {
    Point::new(x, y)
}

#[test]
fn compact_trapezoids_and_relative_coordinates() {
    let mut f = File::new();
    f.u(14).s("TOP");
    // CTRAPEZOID type 0, w=100, h=20, at (5, 5): a right trapezoid.
    f.u(26).b(0xfb).u(1).u(0).u(0).u(100).u(20).i(5).i(5);
    // Relative mode: the next one moves by (+200, 0) and reuses the rest.
    f.u(16);
    f.u(26).b(0x10).i(200);
    // CTRAPEZOID type 16 (a triangle sized by w only).
    f.u(26).b(0xc0).u(16).u(30);
    let lib = read(&f.end()).unwrap();
    let e = &lib.cells[0].elements;
    assert_eq!(points(&e[0]), [p(5, 5), p(5, 25), p(85, 25), p(105, 5)]);
    assert_eq!(
        points(&e[1]),
        [p(205, 5), p(205, 25), p(285, 25), p(305, 5)]
    );
    assert_eq!(points(&e[2]), [p(205, 5), p(205, 35), p(235, 5)]);
}

#[test]
fn trapezoids_with_one_slanted_side() {
    let mut f = File::new();
    f.u(14).s("TOP");
    // TRAPEZOID with only delta A (record 24): horizontal, w=10, h=4, a=+2.
    f.u(24).b(0x7b).u(1).u(0).u(10).u(4).i(2).i(0).i(0);
    // Only delta B (record 25), vertical orientation, b=-3.
    f.u(25).b(0x80).i(-3);
    let lib = read(&f.end()).unwrap();
    let e = &lib.cells[0].elements;
    assert_eq!(points(&e[0]), [p(2, 4), p(10, 4), p(10, 0), p(0, 0)]);
    assert_eq!(points(&e[1]), [p(0, 0), p(0, 1), p(10, 4), p(10, 0)]);
}

#[test]
fn every_repetition_form() {
    // (repetition bytes, expected offsets)
    let cases: Vec<Case> = vec![
        (
            Box::new(|f| {
                f.u(1).u(0).u(0).u(10).u(20);
            }),
            vec![p(0, 0), p(10, 0), p(0, 20), p(10, 20)],
        ),
        (
            Box::new(|f| {
                f.u(2).u(1).u(7);
            }),
            vec![p(0, 0), p(7, 0), p(14, 0)],
        ),
        (
            Box::new(|f| {
                f.u(3).u(0).u(5);
            }),
            vec![p(0, 0), p(0, 5)],
        ),
        (
            Box::new(|f| {
                f.u(4).u(1).u(3).u(4);
            }),
            vec![p(0, 0), p(3, 0), p(7, 0)],
        ),
        (
            Box::new(|f| {
                f.u(5).u(1).u(10).u(1).u(2);
            }),
            vec![p(0, 0), p(10, 0), p(30, 0)],
        ),
        (
            Box::new(|f| {
                f.u(6).u(1).u(1).u(1);
            }),
            vec![p(0, 0), p(0, 1), p(0, 2)],
        ),
        (
            Box::new(|f| {
                f.u(7).u(1).u(5).u(1).u(1);
            }),
            vec![p(0, 0), p(0, 5), p(0, 10)],
        ),
        // Grid along any two vectors: (3, 1) and (-1, 2), as g-deltas.
        (
            Box::new(|f| {
                f.u(8).u(0).u(0).u((3 << 2) | 1).i(1).u((1 << 2) | 3).i(2);
            }),
            vec![p(0, 0), p(3, 1), p(-1, 2), p(2, 3)],
        ),
        (
            Box::new(|f| {
                f.u(9).u(0).u((2 << 4) | (4 << 1));
            }),
            vec![p(0, 0), p(2, 2)],
        ),
        (
            Box::new(|f| {
                f.u(10).u(1).u(1 << 4).u((5 << 2) | 1).i(-1);
            }),
            vec![p(0, 0), p(1, 0), p(6, -1)],
        ),
        (
            Box::new(|f| {
                f.u(11).u(1).u(3).u((1 << 4) | (1 << 1)).u(2 << 4);
            }),
            vec![p(0, 0), p(0, 3), p(6, 3)],
        ),
    ];
    for (i, (rep, want)) in cases.iter().enumerate() {
        let mut f = File::new();
        f.u(14).s("TOP");
        // RECTANGLE 1/0, 1x1 at (0, 0), with a repetition.
        f.u(20).b(0x7f).u(1).u(0).u(1).u(1).i(0).i(0);
        rep(&mut f);
        let lib = read(&f.end()).unwrap();
        let got: Vec<Point> = lib.cells[0].elements.iter().map(|e| points(e)[0]).collect();
        assert_eq!(&got, want, "repetition case {i}");
    }
}

#[test]
fn every_point_list_form() {
    let cases: Vec<Case> = vec![
        // Vertical-first Manhattan list, closed with its implied corner.
        (
            Box::new(|f| {
                f.u(1).u(2).i(4).i(10);
            }),
            vec![p(0, 0), p(0, 4), p(10, 4), p(10, 0)],
        ),
        (
            Box::new(|f| {
                f.u(2).u(2).u(3 << 2).u((2 << 2) | 1);
            }),
            vec![p(0, 0), p(3, 0), p(3, 2)],
        ),
        (
            Box::new(|f| {
                f.u(3).u(2).u((2 << 3) | 4).u((2 << 3) | 7);
            }),
            vec![p(0, 0), p(2, 2), p(4, 0)],
        ),
        (
            Box::new(|f| {
                f.u(4).u(2).u((5 << 2) | 1).i(1).u((5 << 2) | 3).i(1);
            }),
            vec![p(0, 0), p(5, 1), p(0, 2)],
        ),
        // Second differences: steps (1, 0), then (1, 0) + (0, 1) = (1, 1).
        (
            Box::new(|f| {
                f.u(5).u(2).u(1 << 4).u((1 << 4) | (1 << 1));
            }),
            vec![p(0, 0), p(1, 0), p(2, 1)],
        ),
    ];
    for (i, (list, want)) in cases.iter().enumerate() {
        let mut f = File::new();
        f.u(14).s("TOP");
        f.u(21).b(0x3b).u(7).u(0);
        list(&mut f);
        f.i(0).i(0);
        let lib = read(&f.end()).unwrap();
        assert_eq!(
            points(&lib.cells[0].elements[0]),
            *want,
            "point list case {i}"
        );
    }
}

#[test]
fn names_may_be_defined_after_use() {
    let mut f = File::new();
    // CELL by reference number 1, placing cell number 0; text by number 0.
    f.u(13).u(1);
    f.u(17).b(0xc0).u(0);
    f.u(19).b(0x7b).u(0).u(5).u(0).i(1).i(2);
    f.u(13).u(0);
    // The name tables come last, as in strict-mode files.
    f.u(4).s("LEAF").u(0).u(4).s("TOP").u(1).u(6).s("VDD").u(0);
    let lib = read(&f.end()).unwrap();
    let top = lib.cell("TOP").unwrap();
    assert!(matches!(&top.elements[0], Element::Ref(r) if r.cell == "LEAF"));
    assert!(matches!(&top.elements[1], Element::Text(t) if t.text == "VDD"));
    assert_eq!(lib.top_cells()[0].name, "TOP");
}

#[test]
fn paths_keep_their_end_style() {
    let mut f = File::new();
    f.u(14).s("TOP");
    // Half-width 5, start flush (1), end explicit +7 (3): scheme 0b0111.
    f.u(22)
        .b(0xfb)
        .u(1)
        .u(0)
        .u(5)
        .u(0b0111)
        .i(7)
        .u(4)
        .u(1)
        .u(10 << 4)
        .i(0)
        .i(0);
    let lib = read(&f.end()).unwrap();
    let Element::Path(path) = &lib.cells[0].elements[0] else {
        panic!()
    };
    assert_eq!(path.width, 10);
    assert_eq!(
        path.end,
        construkt_gds::PathEnd::Custom { begin: 0, end: 7 }
    );
    assert_eq!(path.points, [p(0, 0), p(10, 0)]);
}

#[test]
fn hostile_files_hit_limits_not_memory() {
    // A billion-by-billion grid of rectangles in a few bytes.
    let mut f = File::new();
    f.u(14).s("TOP");
    f.u(20).b(0x7f).u(1).u(0).u(1).u(1).i(0).i(0);
    f.u(1).u(1 << 30).u(1 << 30).u(2).u(2);
    let err = read(&f.end()).unwrap_err();
    assert!(matches!(err, Error::LimitExceeded(_)), "{err}");

    // A long list repetition is refused before it is read.
    let mut f = File::new();
    f.u(14).s("TOP");
    f.u(20).b(0x7f).u(1).u(0).u(1).u(1).i(0).i(0);
    f.u(4).u(u64::MAX >> 1);
    assert!(matches!(read(&f.end()), Err(Error::LimitExceeded(_))));

    // A small limit applies to ordinary files too.
    let mut f = File::new();
    f.u(14).s("TOP");
    f.u(20).b(0x7f).u(1).u(0).u(1).u(1).i(0).i(0).u(2).u(8).u(3);
    let limits = Limits {
        max_elements: 5,
        ..Limits::default()
    };
    assert!(matches!(
        read_with_limits(&f.end(), "x", limits),
        Err(Error::LimitExceeded(_))
    ));
}

#[test]
fn bad_files_are_errors() {
    assert!(read(b"not oasis").is_err());
    let mut f = File::new();
    f.u(14).s("TOP");
    f.u(99);
    assert!(read(&f.end())
        .unwrap_err()
        .to_string()
        .contains("unknown record type 99"));
    // A shape before any cell.
    let mut f = File::new();
    f.u(20).b(0x7f).u(1).u(0).u(1).u(1).i(0).i(0);
    assert!(read(&f.end()).is_err());
    // A missing END record.
    let mut f = File::new();
    f.u(14).s("TOP");
    assert!(read(&f.0).unwrap_err().to_string().contains("END"));
    // A cell number that is never named.
    let mut f = File::new();
    f.u(13).u(3);
    assert!(read(&f.end())
        .unwrap_err()
        .to_string()
        .contains("CELLNAME 3"));
}
