//! Files written by two independent tools (gdstk and `KLayout`) must read
//! back to exactly the shapes gdstk sees in them. See
//! `fixtures/make_fixtures.py` for how the files and answer keys were made.

use std::collections::BTreeMap;
use std::path::PathBuf;

use construkt_core::{Point, Rect};
use construkt_index::{Geometry, LayoutIndex};
use serde_json::Value;

/// Circles are approximated by polygons, so their boxes may differ by a unit.
const CIRCLE_LAYER: u16 = 99;

type Key = (u16, u16, i64, i64, i64, i64, Option<String>);

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn expected(name: &str) -> Vec<Key> {
    let text = std::fs::read_to_string(fixture(&format!("{name}.json"))).unwrap();
    let entries: Vec<Vec<Value>> = serde_json::from_str(&text).unwrap();
    entries
        .into_iter()
        .map(|e| {
            let n = |i: usize| e[i].as_i64().unwrap();
            let small = |i: usize| u16::try_from(n(i)).unwrap();
            (
                small(0),
                small(1),
                n(2),
                n(3),
                n(4),
                n(5),
                e[6].as_str().map(str::to_owned),
            )
        })
        .collect()
}

fn ours(name: &str) -> Vec<Key> {
    let library = construkt_oasis::read_file(fixture(&format!("{name}.oas"))).unwrap();
    let index = LayoutIndex::build(&library, "TOP").unwrap();
    let everything = Rect::new(Point::new(-1 << 40, -1 << 40), Point::new(1 << 40, 1 << 40));
    index
        .query(everything, None)
        .iter()
        .map(|hit| {
            let (lo, hi) = (hit.shape.bbox.min(), hit.shape.bbox.max());
            let text = match &hit.shape.geometry {
                Geometry::Label { text, .. } => Some(text.clone()),
                _ => None,
            };
            let l = hit.shape.layer;
            (l.layer, l.datatype, lo.x, lo.y, hi.x, hi.y, text)
        })
        .collect()
}

fn check(name: &str) {
    let mut want = expected(name);
    let mut have = ours(name);
    assert_eq!(have.len(), want.len(), "{name}: shape count");
    // Circles: match each to the nearest expected one within 1 unit.
    let circles = |v: &mut Vec<Key>| -> Vec<Key> {
        let (c, rest): (Vec<Key>, Vec<Key>) = v.drain(..).partition(|k| k.0 == CIRCLE_LAYER);
        *v = rest;
        c
    };
    let (want_c, have_c) = (circles(&mut want), circles(&mut have));
    assert_eq!(want_c.len(), have_c.len(), "{name}: circles");
    for h in &have_c {
        assert!(
            want_c.iter().any(|w| {
                [(w.2, h.2), (w.3, h.3), (w.4, h.4), (w.5, h.5)]
                    .iter()
                    .all(|(a, b)| (a - b).abs() <= 1)
            }),
            "{name}: circle {h:?} not among {want_c:?}"
        );
    }
    let count = |v: Vec<Key>| {
        let mut m: BTreeMap<Key, usize> = BTreeMap::new();
        for k in v {
            *m.entry(k).or_default() += 1;
        }
        m
    };
    let (want, have) = (count(want), count(have));
    for (k, n) in &want {
        assert_eq!(have.get(k), Some(n), "{name}: expected {n} of {k:?}");
    }
    assert_eq!(want, have, "{name}");
}

#[test]
fn reads_files_written_by_gdstk() {
    check("features_gdstk");
}

#[test]
fn reads_files_written_by_klayout() {
    check("features_klayout");
}

#[test]
fn reads_uncompressed_files() {
    check("features_plain");
}
