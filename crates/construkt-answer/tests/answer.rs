//! Every kind of question, on a small design with a layout and a netlist.

use std::path::Path;

use construkt_answer::{answer, Answer, AskError, Design, Question};
use construkt_core::{Layer, Point, Rect};
use construkt_gds::{Boundary, Cell, Element, Library, Reference, Text, Transform, Units};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::{Links, Stack};

const NETLIST: &str = "\
module chip(input in, output out);
  wire mid;
  assign alias_of_mid = mid;
  INV first (.A(in), .Y(mid));
  INV second (.A(mid),
              .Y(out));
  INV spare (.A(nowhere), .Y());
endmodule
module INV(input A, output Y);
endmodule
";

fn layer(datatype: u16) -> Layer {
    Layer {
        layer: 68,
        datatype,
    }
}

fn rect(x0: i64, x1: i64) -> Element {
    Element::Boundary(Boundary {
        layer: layer(20),
        points: vec![
            Point::new(x0, 0),
            Point::new(x1, 0),
            Point::new(x1, 10),
            Point::new(x0, 10),
        ],
    })
}

fn label(text: &str, x: i64) -> Element {
    Element::Text(Text {
        layer: layer(5),
        position: Point::new(x, 5),
        text: text.to_owned(),
        transform: Transform::IDENTITY,
    })
}

/// Two inverters in a row, `in` on the left and `out` on the right. The
/// netlist's third inverter is not drawn.
fn library(joined: bool) -> Library {
    let mut inv = Cell::new("INV");
    inv.elements = vec![rect(0, 10), label("A", 5), rect(90, 100), label("Y", 95)];
    let place = |x| {
        Element::Ref(Reference {
            cell: "INV".into(),
            origin: Point::new(x, 0),
            transform: Transform::IDENTITY,
        })
    };
    let mut chip = Cell::new("chip");
    chip.elements = vec![place(0), place(200), label("in", 5), label("out", 295)];
    if joined {
        chip.elements.push(rect(95, 205));
    }
    let mut library = Library::new("chip", Units::default());
    library.cells = vec![inv, chip];
    library
}

struct Chip {
    index: LayoutIndex,
    graph: Connectivity,
    stack: Stack,
    links: Links,
}

impl Chip {
    fn new(joined: bool) -> Self {
        // Each test reads its own file, as they run at the same time.
        let name = format!("construkt_answer_{:?}.v", std::thread::current().id());
        let path = std::env::temp_dir().join(name.replace(['(', ')'], ""));
        std::fs::write(&path, NETLIST).unwrap();
        let netlist = construkt_netlist::read_design(&[&path]).unwrap();
        std::fs::remove_file(&path).unwrap();
        let index = LayoutIndex::build(&library(joined), "chip").unwrap();
        let graph = Connectivity::build(&netlist, None).unwrap();
        let stack = Stack::built_in("sky130").unwrap();
        let links = Links::build(&index, &graph, &stack);
        Self {
            index,
            graph,
            stack,
            links,
        }
    }

    fn design(&self) -> Design<'_> {
        Design {
            layout: Some(("/designs/chip.gds", &self.index)),
            graph: Some(&self.graph),
            stack: Some(&self.stack),
            links: Some(&self.links),
        }
    }

    fn ask(&self, question: &Question) -> Answer {
        let answer = answer(&self.design(), question, 100).unwrap();
        assert_eq!(answer.total, answer.facts.len());
        for fact in &answer.facts {
            // One source each: a line of the netlist or a place in the layout.
            let netlist = Path::new(&fact.source.file).extension().unwrap() == "v";
            assert_eq!(fact.source.line.is_some(), netlist, "{fact:?}");
            assert!(!netlist || fact.source.bbox.is_none(), "{fact:?}");
            assert!(!fact.source.file.contains('/'), "{fact:?}");
        }
        answer
    }
}

/// Whether one fact says `claim` and its source, written out, contains
/// `source`.
fn has(answer: &Answer, claim: &str, source: &str) -> bool {
    let found = answer
        .facts
        .iter()
        .any(|f| f.claim.contains(claim) && f.source.to_string().contains(source));
    if !found {
        for fact in &answer.facts {
            eprintln!("{}\n    {}", fact.claim, fact.source);
        }
    }
    found
}

fn at(x: i64) -> Question {
    Question::Place {
        region: Rect::new(Point::new(x, 5), Point::new(x, 5)),
        layers: None,
    }
}

#[test]
fn a_net_combines_both_files() {
    let chip = Chip::new(true);
    let found = chip.ask(&Question::Net("mid".into()));
    assert!(
        found.complete && found.notes.is_empty(),
        "{:?}",
        found.notes
    );
    assert!(has(
        &found,
        "net mid connects 2 cell pin(s), driven by first.Y",
        ":4, instance first, cell INV, net mid"
    ));
    // The line is where the instance starts.
    assert!(has(
        &found,
        "pin second.A (input) is on net mid",
        ":5, instance second"
    ));
    // No label names this net: its metal is found through the matched cells.
    assert!(has(
        &found,
        "net mid has 3 shape(s) on metal met1",
        "chip.gds, layer 68/20, (0.09, 0)..(0.21, 0.01), net mid"
    ));
    assert!(has(&found, "reaches all 2 cell pin(s)", "chip.gds"));
    assert!(has(
        &found,
        "pin second.A is here",
        "chip.gds, instance second, cell INV, at chip/INV#e1, layer 68/5, (0.205, 0.005), net mid"
    ));

    let port = chip.ask(&Question::Net("in".into()));
    assert!(has(
        &port,
        "net in is the chip's input pin in",
        ":1, cell chip, net in"
    ));
    assert!(has(
        &port,
        "the label \"in\" is here",
        "at chip, layer 68/5"
    ));

    let alias = chip.ask(&Question::Net("alias_of_mid".into()));
    assert_eq!(alias.facts, found.facts);
    assert!(alias.notes[0].contains("another name of net mid"));
}

#[test]
fn a_broken_wire_is_reported() {
    let chip = Chip::new(false);
    let found = chip.ask(&Question::Net("mid".into()));
    assert!(
        has(
            &found,
            "does not reach pins that the netlist puts on it: 1 x INV.",
            "net mid"
        ),
        "{found:?}"
    );
}

#[test]
fn an_instance_and_its_place() {
    let chip = Chip::new(true);
    let found = chip.ask(&Question::Instance("second".into()));
    assert!(has(
        &found,
        "instance second is a INV with 2 connected pin(s)",
        ":5"
    ));
    assert!(has(&found, "pin second.Y (output) is on net out", ":5"));
    assert!(has(
        &found,
        "is this placed cell",
        "at chip/INV#e1, (0.2, 0)..(0.3, 0.01)"
    ));
    assert!(has(
        &found,
        "pin second.Y is here",
        "(0.295, 0.005), net out"
    ));

    let lost = chip.ask(&Question::Instance("spare".into()));
    assert!(
        lost.notes[0].contains("which copy of INV"),
        "{:?}",
        lost.notes
    );
    assert!(!has(&lost, "is here", ""));
}

#[test]
fn a_cell_type_is_counted_on_both_sides() {
    let chip = Chip::new(true);
    let found = chip.ask(&Question::Cell("INV".into()));
    assert!(has(
        &found,
        "the netlist uses cell INV 3 time(s)",
        ":4, instance first"
    ));
    assert!(has(
        &found,
        "the layout has 2 placed copies",
        "chip.gds, cell INV"
    ));
    assert!(has(&found, "netlist instance second", "at chip/INV#e1"));
    assert!(found.notes[0].contains("do not have the same number"));

    // Copies beyond the limit are counted, not listed.
    let short = answer(&chip.design(), &Question::Cell("INV".into()), 3).unwrap();
    assert_eq!((short.facts.len(), short.total), (3, 4));
    assert!(short.complete);
}

#[test]
fn a_point_names_the_net_under_it() {
    let chip = Chip::new(true);
    // Metal of the top cell, with no label of its own.
    let found = chip.ask(&at(150));
    assert_eq!(found.facts.len(), 1, "{found:?}");
    assert!(has(
        &found,
        "a polygon on met1 is here, part of net mid",
        "cell chip, at chip, layer 68/20, (0.095, 0)..(0.205, 0.01), net mid"
    ));
    let pin = chip.ask(&at(295));
    assert!(has(&pin, "a copy of cell INV is here", "instance second"));
    assert!(has(&pin, "the label \"out\"", "(0.295, 0.005)"));
    let only = Question::Place {
        region: Rect::new(Point::new(0, 0), Point::new(300, 10)),
        layers: Some(vec![layer(5)]),
    };
    assert_eq!(chip.ask(&only).total, 6, "labels only");
    let nothing = chip.ask(&at(5_000));
    assert_eq!(
        (nothing.total, &*nothing.notes[0]),
        (0, "nothing is drawn there")
    );
}

#[test]
fn a_connection_lists_each_net() {
    let chip = Chip::new(true);
    let ask = |to: &str, max_fanout| {
        chip.ask(&Question::Connection {
            from: "first".into(),
            to: to.into(),
            max_fanout,
        })
    };
    let found = ask("second", 50);
    assert!(has(
        &found,
        "net mid joins first.Y to second.A (a INV)",
        ":5, instance second"
    ));
    assert!(ask("spare", 50).notes[0].contains("no chain of nets"));
    assert!(ask("second", 1).notes[0].contains("more than 1 pins"));
}

#[test]
fn works_with_less_and_says_what_is_missing() {
    let chip = Chip::new(true);
    let net = Question::Net("in".into());
    let netlist_only = Design {
        graph: Some(&chip.graph),
        ..Design::default()
    };
    let found = answer(&netlist_only, &net, 10).unwrap();
    assert_eq!(found.facts.len(), 3, "{found:?}");
    assert_eq!(
        answer(&netlist_only, &at(0), 10),
        Err(AskError::Missing("a layout file (GDSII or OASIS)"))
    );

    let layout_only = Design {
        graph: None,
        links: None,
        ..chip.design()
    };
    let found = answer(&layout_only, &net, 10).unwrap();
    assert!(has(&found, "the label \"in\" is here", "chip.gds"));
    assert!(has(&found, "1 shape(s) on metal met1", "net in"));
    let found = answer(&layout_only, &at(5), 10).unwrap();
    assert!(has(&found, "part of net in", "net in"));
    assert!(
        answer(&layout_only, &Question::Instance("first".into()), 10)
            .unwrap_err()
            .to_string()
            .contains("netlist")
    );

    let no_stack = Design {
        stack: None,
        links: None,
        ..chip.design()
    };
    let found = answer(&no_stack, &net, 10).unwrap();
    assert!(found.notes[0].contains("layer stack"));

    for question in [
        Question::Net("nope".into()),
        Question::Instance("nope".into()),
        Question::Cell("nope".into()),
    ] {
        let error = answer(&chip.design(), &question, 10).unwrap_err();
        assert!(error.to_string().contains("\"nope\""), "{error}");
    }
}

#[test]
fn too_many_labels_are_not_called_complete() {
    let mut library = library(true);
    let chip = &mut library.cells[1];
    chip.elements.extend((0..1000).map(|_| label("in", 5)));
    let index = LayoutIndex::build(&library, "chip").unwrap();
    let design = Design {
        layout: Some(("chip.gds", &index)),
        ..Design::default()
    };
    let ask = |name: &str| answer(&design, &Question::Net(name.into()), 5).unwrap();
    assert_eq!((ask("in").total, ask("in").complete), (1000, false));
    assert!(ask("out").complete);
}
