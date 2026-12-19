//! The reader must never panic, whatever bytes it is given.

use construkt_core::{Layer, Point};
use construkt_gds::{
    read, write, ArrayRef, Boundary, Cell, Element, Library, Path, PathEnd, Text, Transform, Units,
};

fn seed_library() -> Vec<u8> {
    let layer = Layer {
        layer: 1,
        datatype: 0,
    };
    let mut leaf = Cell::new("LEAF");
    leaf.elements = vec![
        Element::Boundary(Boundary {
            layer,
            points: vec![Point::new(0, 0), Point::new(5, 0), Point::new(5, 5)],
        }),
        Element::Path(Path {
            layer,
            width: 2,
            end: PathEnd::Round,
            points: vec![Point::new(0, 0), Point::new(9, 0)],
        }),
        Element::Text(Text {
            layer,
            position: Point::new(1, 1),
            text: "A".to_owned(),
            transform: Transform::IDENTITY,
        }),
    ];
    let mut top = Cell::new("TOP");
    top.elements = vec![Element::Array(ArrayRef {
        cell: "LEAF".to_owned(),
        columns: 2,
        rows: 2,
        origin: Point::new(0, 0),
        column_end: Point::new(20, 0),
        row_end: Point::new(0, 20),
        transform: Transform::IDENTITY,
    })];
    let mut library = Library::new("seed", Units::default());
    library.cells = vec![leaf, top];
    write(&library, Vec::new()).unwrap()
}

/// Small deterministic generator so the test needs no extra dependencies.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(n).unwrap()).unwrap()
    }
}

#[test]
fn mutated_streams_never_panic() {
    let seed = seed_library();
    let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
    for _ in 0..20_000 {
        let mut bytes = seed.clone();
        for _ in 0..=rng.below(4) {
            let i = rng.below(bytes.len());
            bytes[i] = rng.next().to_le_bytes()[0];
        }
        if rng.below(4) == 0 {
            bytes.truncate(rng.below(bytes.len()));
        }
        // Any Ok or Err is fine; a panic fails the test.
        let _ = read(bytes.as_slice());
    }
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = XorShift(0xD1B5_4A32_D192_ED03);
    for _ in 0..5_000 {
        let len = rng.below(512);
        let bytes: Vec<u8> = (0..len).map(|_| rng.next().to_le_bytes()[0]).collect();
        let _ = read(bytes.as_slice());
    }
}
