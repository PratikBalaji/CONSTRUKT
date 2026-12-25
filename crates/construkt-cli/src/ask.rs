//! `construkt ask`: one question, answered with facts that name their source.

use std::fmt::Write as _;

use construkt_answer::{answer as gather, Answer, Design, Question};
use construkt_core::Layer;

use crate::inputs::{Inputs, Loaded};
use crate::{parse_layer, parse_region, to_db_rect};

/// What to ask.
#[derive(clap::Args)]
pub struct Settings {
    #[command(flatten)]
    inputs: Inputs,
    #[command(flatten)]
    about: About,
    /// For --at and --region: only shapes on these layers, such as 68/20.
    #[arg(long = "layer", value_parser = parse_layer)]
    layers: Vec<Layer>,
    /// For --path: do not go through nets with more pins than this (power, clocks).
    #[arg(long, default_value_t = 50)]
    max_fanout: usize,
    /// Show at most this many facts.
    #[arg(long, default_value_t = 30)]
    limit: usize,
}

/// The subject of the question: exactly one.
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
struct About {
    /// What is on this net, and where does it run?
    #[arg(long)]
    net: Option<String>,
    /// What is this netlist instance connected to, and where is it?
    #[arg(long)]
    instance: Option<String>,
    /// How often is this cell used, and where?
    #[arg(long)]
    cell: Option<String>,
    /// What is at this point, as x,y in user units (usually micrometers)?
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
    at: Option<[f64; 4]>,
    /// What is in this region, as x0,y0,x1,y1 in user units?
    #[arg(long, value_parser = parse_region, allow_hyphen_values = true)]
    region: Option<[f64; 4]>,
    /// How are these two netlist instances connected?
    #[arg(long, num_args = 2, value_names = ["FROM", "TO"])]
    path: Option<Vec<String>>,
}

/// A point, as a box without a size.
fn parse_point(s: &str) -> Result<[f64; 4], String> {
    parse_region(&format!("{s},{s}")).map_err(|_| format!("invalid point {s:?}; expected x,y"))
}

/// Answers one question and lists the facts.
pub fn answer(s: &Settings) -> Result<String, String> {
    let loaded = s.inputs.load()?;
    let question = question(s, &loaded)?;
    let design = Design {
        layout: loaded.layout.as_ref().map(|l| (&*l.file, &l.index)),
        graph: loaded.graph.as_ref(),
        stack: loaded.stack.as_ref(),
        links: loaded.links.as_ref(),
    };
    let answer = gather(&design, &question, s.limit).map_err(|e| e.to_string())?;
    Ok(show(&answer))
}

fn question(s: &Settings, loaded: &Loaded) -> Result<Question, String> {
    let about = &s.about;
    if let Some(net) = &about.net {
        Ok(Question::Net(net.clone()))
    } else if let Some(path) = &about.instance {
        Ok(Question::Instance(path.clone()))
    } else if let Some(cell) = &about.cell {
        Ok(Question::Cell(cell.clone()))
    } else if let Some([from, to]) = about.path.as_deref() {
        Ok(Question::Connection {
            from: from.clone(),
            to: to.clone(),
            max_fanout: s.max_fanout,
        })
    } else if let Some(region) = about.at.or(about.region) {
        let layout = loaded.layout.as_ref();
        let layout = layout.ok_or("give a layout file (GDSII or OASIS)")?;
        Ok(Question::Place {
            region: to_db_rect(region, layout.library.units),
            layers: (!s.layers.is_empty()).then(|| s.layers.clone()),
        })
    } else {
        Err("give --net, --instance, --cell, --at, --region or --path".to_owned())
    }
}

fn show(answer: &Answer) -> String {
    let mut out = String::new();
    for (i, fact) in answer.facts.iter().enumerate() {
        let _ = writeln!(out, "[{}] {}\n     {}", i + 1, fact.claim, fact.source);
    }
    let more = answer.total - answer.facts.len();
    if more > 0 || !answer.complete {
        let at_least = if answer.complete { "" } else { "at least " };
        let _ = writeln!(out, "... {at_least}{more} more fact(s) (raise --limit)");
    }
    for note in &answer.notes {
        let _ = writeln!(out, "Note: {note}");
    }
    out
}
