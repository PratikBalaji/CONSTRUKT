//! Fingerprints of layout cells.

use std::collections::HashMap;

use construkt_core::{Layer, Point};
use construkt_gds::{Element, Library};

use crate::{add_hashed, soft, Fingerprint};

/// Buckets per block. Layer and pin names are hashed into this many slots.
const BUCKETS: usize = 64;
/// Hierarchy deeper than this is not followed (hostile files).
const MAX_DEPTH: usize = 256;

/// Material used by a cell and everything inside it.
#[derive(Debug, Clone, Default)]
struct Stats {
    /// Area per layer, in square database units.
    area: HashMap<Layer, f64>,
    /// Number of shapes per layer.
    shapes: HashMap<Layer, f64>,
}

impl Stats {
    fn add(&mut self, other: &Stats, area_scale: f64, copies: f64) {
        for (layer, a) in &other.area {
            *self.area.entry(*layer).or_default() += a * area_scale * copies;
        }
        for (layer, n) in &other.shapes {
            *self.shapes.entry(*layer).or_default() += n * copies;
        }
    }

    fn shape(&mut self, layer: Layer, area: f64) {
        *self.area.entry(layer).or_default() += area;
        *self.shapes.entry(layer).or_default() += 1.0;
    }
}

/// One fingerprint per cell of `library`, in library order.
///
/// Blocks:
///
/// - `layers` (weight 3): the share of the cell's total area on each layer,
///   including everything placed inside it. This is the strongest clue to
///   what a cell does: an inverter and a flip-flop use the layers in very
///   different proportions.
/// - `shapes` (weight 1): how many shapes sit on each layer.
/// - `pins` (weight 2): the names of the cell's own text labels, which are
///   usually its pin names (`A`, `B`, `Y`, `CLK`, ...).
///
/// Sizes and positions are left out on purpose, so the same function at
/// different drive strengths still looks alike.
#[must_use]
pub fn cell_fingerprints(library: &Library) -> Vec<(String, Fingerprint)> {
    let index: HashMap<&str, usize> = library
        .cells
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();
    let mut memo: Vec<Option<Stats>> = vec![None; library.cells.len()];
    let mut visiting = vec![false; library.cells.len()];
    (0..library.cells.len())
        .map(|i| {
            compute_stats(library, &index, i, &mut memo, &mut visiting, 0);
            let stats = memo[i].as_ref().map_or_else(Stats::default, Clone::clone);
            let cell = &library.cells[i];
            (
                cell.name.clone(),
                fingerprint(&stats, cell_labels(library, i)),
            )
        })
        .collect()
}

fn cell_labels(library: &Library, i: usize) -> impl Iterator<Item = &str> {
    library.cells[i].elements.iter().filter_map(|e| match e {
        Element::Text(t) => Some(t.text.as_str()),
        _ => None,
    })
}

fn fingerprint<'a>(stats: &Stats, labels: impl Iterator<Item = &'a str>) -> Fingerprint {
    let total: f64 = stats.area.values().sum();
    let mut layers = vec![0.0; BUCKETS];
    let mut shapes = vec![0.0; BUCKETS];
    if total > 0.0 {
        for (layer, area) in &stats.area {
            #[allow(clippy::cast_possible_truncation)]
            let share = (area / total) as f32;
            add_hashed(&mut layers, &layer_key(*layer), share);
        }
    }
    for (layer, n) in &stats.shapes {
        add_hashed(&mut shapes, &layer_key(*layer), soft(*n));
    }
    let mut pins = vec![0.0; BUCKETS];
    for label in labels {
        add_hashed(&mut pins, &label.to_ascii_uppercase(), 1.0);
    }
    Fingerprint::new()
        .with_block("layers", 3.0, layers)
        .with_block("shapes", 1.0, shapes)
        .with_block("pins", 2.0, pins)
}

fn layer_key(layer: Layer) -> String {
    format!("{}/{}", layer.layer, layer.datatype)
}

/// Fills `memo[i]` with the stats of cell `i`, computing its children
/// first. Each cell is computed once, however often it is placed.
fn compute_stats(
    library: &Library,
    index: &HashMap<&str, usize>,
    i: usize,
    memo: &mut Vec<Option<Stats>>,
    visiting: &mut Vec<bool>,
    depth: usize,
) {
    // A cycle or absurd depth contributes nothing rather than looping.
    if memo[i].is_some() || visiting[i] || depth > MAX_DEPTH {
        return;
    }
    visiting[i] = true;
    let mut stats = Stats::default();
    for element in &library.cells[i].elements {
        match element {
            Element::Boundary(b) => stats.shape(b.layer, polygon_area(&b.points)),
            Element::Box(b) => {
                let (lo, hi) = (b.rect.min(), b.rect.max());
                #[allow(clippy::cast_precision_loss)]
                let area = (hi.x - lo.x) as f64 * (hi.y - lo.y) as f64;
                stats.shape(b.layer, area);
            }
            Element::Path(p) => {
                let length: f64 = p.points.windows(2).map(|w| distance(w[0], w[1])).sum();
                stats.shape(p.layer, length * f64::from(p.width).abs());
            }
            Element::Text(_) => {}
            Element::Ref(r) => {
                if let Some(&child) = index.get(r.cell.as_str()) {
                    compute_stats(library, index, child, memo, visiting, depth + 1);
                    if let Some(inner) = &memo[child] {
                        let mag = r.transform.magnification;
                        stats.add(inner, mag * mag, 1.0);
                    }
                }
            }
            Element::Array(a) => {
                if let Some(&child) = index.get(a.cell.as_str()) {
                    compute_stats(library, index, child, memo, visiting, depth + 1);
                    if let Some(inner) = &memo[child] {
                        let mag = a.transform.magnification;
                        let copies = f64::from(a.columns) * f64::from(a.rows);
                        stats.add(inner, mag * mag, copies);
                    }
                }
            }
        }
    }
    visiting[i] = false;
    memo[i] = Some(stats);
}

#[allow(clippy::cast_precision_loss)]
fn polygon_area(points: &[Point]) -> f64 {
    let n = points.len();
    let twice: f64 = (0..n)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            a.x as f64 * b.y as f64 - b.x as f64 * a.y as f64
        })
        .sum();
    twice.abs() / 2.0
}

#[allow(clippy::cast_precision_loss)]
fn distance(a: Point, b: Point) -> f64 {
    (a.x as f64 - b.x as f64).hypot(a.y as f64 - b.y as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shoelace_area() {
        let square = [
            Point::new(0, 0),
            Point::new(10, 0),
            Point::new(10, 10),
            Point::new(0, 10),
        ];
        assert!((polygon_area(&square) - 100.0).abs() < 1e-9);
    }
}
