//! Runs only when a model is available locally:
//!
//! ```text
//! CONSTRUKT_TEXT_MODEL=/path/to/all-MiniLM-L6-v2 \
//! CONSTRUKT_ONNXRUNTIME=/path/to/libonnxruntime.so \
//! cargo test -p construkt-text
//! ```
//!
//! Without those variables the test passes without doing anything, so the
//! default test run never needs a model or a network.

use std::path::PathBuf;

use construkt_text::{Catalog, Item, TextModel};

fn model() -> Option<TextModel> {
    let dir = PathBuf::from(std::env::var_os("CONSTRUKT_TEXT_MODEL")?);
    let runtime = PathBuf::from(std::env::var_os("CONSTRUKT_ONNXRUNTIME")?);
    Some(TextModel::load(&dir, &runtime).expect("model loads"))
}

#[test]
fn finds_cells_by_meaning() {
    let Some(model) = model() else {
        eprintln!("skipped: set CONSTRUKT_TEXT_MODEL and CONSTRUKT_ONNXRUNTIME to run");
        return;
    };
    let items = vec![
        Item::new(
            "module",
            "dfrtp_1",
            "cells.cdl",
            "D flip-flop with active-low reset",
        ),
        Item::new("module", "nand2_1", "cells.cdl", "two-input NAND gate"),
        Item::new("module", "clkbuf_4", "cells.cdl", "clock tree buffer"),
    ];
    let catalog = Catalog::build(&model, items).unwrap();
    let ask = |q: &str| catalog.search(&model, q, 1).unwrap()[0].0.name.clone();
    assert_eq!(
        ask("register that clears when reset is asserted"),
        "dfrtp_1"
    );
    assert_eq!(ask("logic gate: not-and of two inputs"), "nand2_1");
    assert_eq!(ask("drive the clock network"), "clkbuf_4");

    let v = model.embed(&["same text", "same text"]).unwrap();
    let cos: f32 = v[0].iter().zip(&v[1]).map(|(a, b)| a * b).sum();
    assert!((cos - 1.0).abs() < 1e-4);
}
