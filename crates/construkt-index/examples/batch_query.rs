//! Runs many region queries against one layout and reports results and timing.
//!
//! Used by `benchmarks/`. Usage:
//!
//! ```text
//! cargo run --release -p construkt-index --example batch_query -- \
//!     design.gds TOP queries.json > results.json
//! ```
//!
//! The layout may be GDSII or OASIS (`.oas`); the format is detected from
//! the file's first bytes.
//!
//! `queries.json` is a list of `[x0, y0, x1, y1]` regions in database units.
//! The output holds one result list per query plus build and query timings.

use std::time::Instant;

use construkt_core::{Point, Rect};
use construkt_index::{Geometry, LayoutIndex};
use serde_json::{json, Value};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [gds, top, queries] = &args[..] else {
        return Err("usage: batch_query <layout.gds|.oas> <top cell> <queries.json>".into());
    };

    let started = Instant::now();
    let library = construkt_oasis::read_layout_file(gds)?;
    let read_ms = started.elapsed().as_secs_f64() * 1e3;

    let started = Instant::now();
    let index = LayoutIndex::build(&library, top)?;
    let build_ms = started.elapsed().as_secs_f64() * 1e3;

    let regions: Vec<[i64; 4]> = serde_json::from_str(&std::fs::read_to_string(queries)?)?;
    let mut latencies_us = Vec::with_capacity(regions.len());
    let mut results = Vec::with_capacity(regions.len());
    for [x0, y0, x1, y1] in regions {
        let region = Rect::new(Point::new(x0, y0), Point::new(x1, y1));
        let started = Instant::now();
        let hits = index.query(region, None);
        latencies_us.push(started.elapsed().as_secs_f64() * 1e6);
        let shapes: Vec<Value> = hits
            .iter()
            .map(|h| {
                let b = h.shape.bbox;
                let text = match &h.shape.geometry {
                    Geometry::Label { text, .. } => Some(text.as_str()),
                    Geometry::Polygon(_) | Geometry::Wire { .. } => None,
                };
                json!([
                    h.shape.layer.layer,
                    h.shape.layer.datatype,
                    b.min().x,
                    b.min().y,
                    b.max().x,
                    b.max().y,
                    text
                ])
            })
            .collect();
        results.push(shapes);
    }

    latencies_us.sort_by(f64::total_cmp);
    let pct = |p: f64| {
        // Index into a non-empty sorted list; truncation picks the lower rank.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let i = ((latencies_us.len() - 1) as f64 * p) as usize;
        latencies_us.get(i).copied().unwrap_or(0.0)
    };
    let out = json!({
        "shapes_indexed": index.len(),
        "read_ms": read_ms,
        "build_ms": build_ms,
        "query_us_p50": pct(0.5),
        "query_us_p99": pct(0.99),
        "results": results,
    });
    println!("{out}");
    Ok(())
}
