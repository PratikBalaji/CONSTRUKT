//! Answers many questions in one run, for checking every cited source
//! against the files (`benchmarks/answer/check.py`).
//!
//! ```sh
//! cargo run --release -p construkt-answer --example batch_ask -- \
//!     STACK LAYOUT NETLIST... < questions.tsv
//! ```
//!
//! Each input line is one question, its parts separated by tabs: `net NAME`,
//! `instance PATH`, `cell NAME`, `path FROM TO`, or `place X0 Y0 X1 Y1` in
//! database units. Each output line is the list of facts as JSON.

use std::error::Error;
use std::io::BufRead as _;
use std::path::Path;
use std::time::Instant;

use construkt_answer::{answer, Design, Question};
use construkt_core::{Point, Rect};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::{Links, Stack};
use serde_json::json;

const MAX_FACTS: usize = 60;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [stack, layout, netlists @ ..] = &args[..] else {
        return Err("usage: batch_ask STACK LAYOUT NETLIST... < QUESTIONS".into());
    };
    let stack = Stack::load(stack)?;
    let library = construkt_oasis::read_layout_file(Path::new(layout))?;
    let top = library.top_cells()[0].name.clone();
    let index = LayoutIndex::build(&library, &top)?;
    let graph = Connectivity::build(&construkt_netlist::read_design(netlists)?, None)?;
    let links = Links::build(&index, &graph, &stack);
    let design = Design {
        layout: Some((layout, &index)),
        graph: Some(&graph),
        stack: Some(&stack),
        links: Some(&links),
    };

    let mut micros = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let question = parse(&line?)?;
        let started = Instant::now();
        let answer = answer(&design, &question, MAX_FACTS)?;
        micros.push(started.elapsed().as_micros());
        let facts: Vec<_> = answer
            .facts
            .iter()
            .map(|fact| {
                let s = &fact.source;
                json!({
                    "claim": fact.claim,
                    "file": s.file,
                    "line": s.line,
                    "instance": s.instance,
                    "cell": s.cell,
                    "layer": s.layer.map(|l| [l.layer, l.datatype]),
                    "bbox": s.bbox,
                    "net": s.net,
                })
            })
            .collect();
        println!("{}", json!(facts));
    }
    micros.sort_unstable();
    if let Some(slowest) = micros.last() {
        eprintln!(
            "{} questions: median {} us, slowest {slowest} us",
            micros.len(),
            micros[micros.len() / 2]
        );
    }
    Ok(())
}

fn parse(line: &str) -> Result<Question, Box<dyn Error>> {
    let fields: Vec<&str> = line.split('\t').collect();
    Ok(match fields[..] {
        ["net", name] => Question::Net(name.to_owned()),
        ["instance", path] => Question::Instance(path.to_owned()),
        ["cell", name] => Question::Cell(name.to_owned()),
        ["path", from, to] => Question::Connection {
            from: from.to_owned(),
            to: to.to_owned(),
            max_fanout: 50,
        },
        ["place", x0, y0, x1, y1] => Question::Place {
            region: Rect::new(
                Point::new(x0.parse()?, y0.parse()?),
                Point::new(x1.parse()?, y1.parse()?),
            ),
            layers: None,
        },
        _ => return Err(format!("not a question: {line:?}").into()),
    })
}
