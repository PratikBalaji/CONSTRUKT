//! Telling which placed cell is which netlist instance.

use construkt_core::{Layer, Point};
use construkt_gds::{Boundary, Cell, Element, Library, Reference, Text, Transform, Units};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::{Links, Stack};

const MET1: u16 = 68;

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Element {
    Element::Boundary(Boundary {
        layer: Layer {
            layer: MET1,
            datatype: 20,
        },
        points: vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ],
    })
}

fn label(text: &str, x: i64, y: i64) -> Element {
    Element::Text(Text {
        layer: Layer {
            layer: MET1,
            datatype: 5,
        },
        position: Point::new(x, y),
        text: text.to_owned(),
        transform: Transform::IDENTITY,
    })
}

fn place(cell: &str, x: i64, y: i64) -> Element {
    Element::Ref(Reference {
        cell: cell.to_owned(),
        origin: Point::new(x, y),
        transform: Transform::IDENTITY,
    })
}

/// A cell 100 wide with input `A` on the left and output `Y` on the right.
fn gate(name: &str) -> Cell {
    let mut cell = Cell::new(name);
    cell.elements = vec![
        rect(0, 0, 10, 10),
        label("A", 5, 5),
        rect(90, 0, 100, 10),
        label("Y", 95, 5),
    ];
    cell
}

/// Joins what is at the two points with a strip of metal along y = 0..10.
fn wire(from: i64, to: i64) -> Element {
    rect(from, 0, to, 10)
}

fn index(top: Vec<Element>) -> LayoutIndex {
    let mut chip = Cell::new("chip");
    chip.elements = top;
    let mut library = Library::new("chip", Units::default());
    library.cells = vec![gate("INV"), gate("BUF"), chip];
    LayoutIndex::build(&library, "chip").unwrap()
}

fn graph(body: &str) -> Connectivity {
    let text = format!("module chip(input in, output out); {body} endmodule");
    Connectivity::build(&construkt_netlist::parse_verilog(&text).unwrap(), None).unwrap()
}

/// Each instance's x position in the layout, if it was matched.
fn positions(index: &LayoutIndex, graph: &Connectivity, links: &Links) -> Vec<Option<i64>> {
    graph
        .instance_ids()
        .map(|id| {
            let placement = links.placement(id)?;
            assert_eq!(links.instance(placement), Some(id));
            Some(index.placed(placement).unwrap().bbox.min().x)
        })
        .collect()
}

/// Three equal inverters in a chain, placed left to right at x = 0, 200
/// and 400. Only the first net has a label.
fn chain() -> Vec<Element> {
    vec![
        place("INV", 400, 0),
        place("INV", 0, 0),
        place("INV", 200, 0),
        label("in", 5, 5),
        wire(100, 200),
        wire(300, 400),
    ]
}

#[test]
fn works_outward_from_labeled_nets() {
    let index = index(chain());
    let graph = graph(
        "wire n1, n2;
        INV last (.A(n2), .Y(out)); INV mid (.A(n1), .Y(n2)); INV first (.A(in), .Y(n1));",
    );
    let stack = Stack::built_in("sky130").unwrap();
    let links = Links::build(&index, &graph, &stack);
    assert_eq!(links.len(), 3);
    assert_eq!((links.wired_instances, links.conflicts), (3, 0));
    assert_eq!(
        positions(&index, &graph, &links),
        [Some(400), Some(200), Some(0)]
    );
    // Inner nets get a starting point too.
    let start = links.start(graph.net_id("n2").unwrap()).unwrap();
    assert!((290..=410).contains(&start.point.x), "{start:?}");
}

#[test]
fn leaves_twins_unmatched() {
    // Two equal inverters in parallel, and one buffer.
    let index = index(vec![
        place("INV", 0, 0),
        place("INV", 0, 100),
        place("BUF", 200, 0),
        rect(0, 0, 10, 110),
        label("in", 5, 50),
        rect(90, 0, 100, 110),
        wire(100, 200),
    ]);
    let graph =
        graph("wire n1; INV a (.A(in), .Y(n1)); INV b (.A(in), .Y(n1)); BUF c (.A(n1), .Y(out));");
    let stack = Stack::built_in("sky130").unwrap();
    let links = Links::build(&index, &graph, &stack);
    assert_eq!(
        positions(&index, &graph, &links),
        [None, None, Some(200)],
        "nothing tells a from b"
    );
}

#[test]
fn a_break_does_not_cause_wrong_matches() {
    // The second wire of the chain is missing.
    let mut top = chain();
    top.pop();
    let index = index(top);
    let graph = graph(
        "wire n1, n2;
        INV first (.A(in), .Y(n1)); INV mid (.A(n1), .Y(n2)); INV last (.A(n2), .Y(out));",
    );
    let stack = Stack::built_in("sky130").unwrap();
    let links = Links::build(&index, &graph, &stack);
    let found = positions(&index, &graph, &links);
    for (at, right) in found.iter().zip([0, 200, 400]) {
        assert!(at.is_none_or(|x| x == right), "{found:?}");
    }
    assert_eq!(found[0], Some(0));
}
