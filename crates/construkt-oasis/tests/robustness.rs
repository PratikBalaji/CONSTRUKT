//! The reader must never panic, whatever bytes it is given: damaged
//! versions of real files must give an error or a library, nothing else.
//! Any library it does return must also be safe to index.

use std::path::PathBuf;

use construkt_oasis::{read_with_limits, Limits};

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

fn fixtures() -> Vec<Vec<u8>> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    [
        "features_gdstk.oas",
        "features_klayout.oas",
        "features_plain.oas",
    ]
    .iter()
    .map(|f| std::fs::read(dir.join(f)).unwrap())
    .collect()
}

fn mutate(rng: &mut XorShift, data: &mut Vec<u8>) {
    for _ in 0..=rng.below(4) {
        // Keep the header so the damage reaches the records.
        let at = 13 + rng.below(data.len() - 13);
        match rng.below(5) {
            0 => data[at] ^= 1 << rng.below(8),
            1 => data[at] = u8::try_from(rng.next() & 0xff).unwrap(),
            2 => data.truncate(at),
            3 => data.insert(at, u8::try_from(rng.next() & 0xff).unwrap()),
            _ => {
                // Make a number huge: set the continuation bit on a run.
                let end = (at + 1 + rng.below(9)).min(data.len());
                for b in &mut data[at..end] {
                    *b |= 0x80;
                }
            }
        }
        if data.len() <= 14 {
            return;
        }
    }
}

#[test]
fn damaged_files_never_panic() {
    let limits = Limits {
        max_elements: 100_000,
        max_points: 100_000,
        max_inflated_bytes: 1 << 24,
    };
    let seeds = fixtures();
    let mut rng = XorShift(0x0A51_5EED);
    let (mut ok, mut failed) = (0, 0);
    for round in 0..20_000 {
        let mut data = seeds[round % seeds.len()].clone();
        mutate(&mut rng, &mut data);
        match read_with_limits(&data, "fuzz", limits) {
            Ok(library) => {
                ok += 1;
                // Whatever was read must also index without panicking.
                if let Some(top) = library.top_cells().first() {
                    let _ = construkt_index::LayoutIndex::build(&library, &top.name);
                }
            }
            Err(_) => failed += 1,
        }
    }
    // Both outcomes should be common, or the mutations are not reaching
    // the interesting code.
    assert!(ok > 100 && failed > 100, "ok {ok}, failed {failed}");
}
