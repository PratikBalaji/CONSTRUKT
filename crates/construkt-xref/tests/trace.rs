//! Following nets through metal, on small layouts drawn for the purpose.

use construkt_core::{Layer, Point};
use construkt_gds::{
    Boundary, Cell, Element, Library, Path, PathEnd, Reference, Text, Transform, Units,
};
use construkt_graph::{Connectivity, NetId};
use construkt_index::LayoutIndex;
use construkt_xref::{
    trace, trace_labeled, trace_net, PinCount, Stack, StackError, Start, Trace, TraceError,
    TraceLimits,
};

const LI1: (u16, u16) = (67, 20);
const MCON: (u16, u16) = (67, 44);
const MET1: (u16, u16) = (68, 20);
const VIA: (u16, u16) = (68, 44);
const MET2: (u16, u16) = (69, 20);
const LI1_LABEL: (u16, u16) = (67, 5);
const MET1_LABEL: (u16, u16) = (68, 5);
const MET2_LABEL: (u16, u16) = (69, 5);

fn layer((layer, datatype): (u16, u16)) -> Layer {
    Layer { layer, datatype }
}

fn rect(on: (u16, u16), x0: i64, y0: i64, x1: i64, y1: i64) -> Element {
    Element::Boundary(Boundary {
        layer: layer(on),
        points: vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ],
    })
}

fn label(on: (u16, u16), text: &str, x: i64, y: i64) -> Element {
    Element::Text(Text {
        layer: layer(on),
        position: Point::new(x, y),
        text: text.to_owned(),
        transform: Transform::IDENTITY,
    })
}

fn place(cell: &str, x: i64, y: i64, transform: Transform) -> Element {
    Element::Ref(Reference {
        cell: cell.to_owned(),
        origin: Point::new(x, y),
        transform,
    })
}

fn cell(name: &str, elements: Vec<Element>) -> Cell {
    let mut cell = Cell::new(name);
    cell.elements = elements;
    cell
}

/// An inverter: input pin A on the left, output pin Y on the right, both on li1.
fn inverter() -> Cell {
    cell(
        "INV",
        vec![
            rect(LI1, 0, 0, 20, 100),
            label(LI1_LABEL, "A", 10, 50),
            rect(LI1, 80, 0, 100, 100),
            label(LI1_LABEL, "Y", 90, 50),
        ],
    )
}

fn build(top: Vec<Element>) -> LayoutIndex {
    let mut library = Library::new("chip", Units::default());
    library.cells = vec![inverter(), cell("chip", top)];
    LayoutIndex::build(&library, "chip").unwrap()
}

/// Two inverters in a row. The net `mid` runs from the first one's output,
/// up to met1, over a met2 bridge and down to the second one's input. The
/// second inverter is mirrored, so its input is on the right.
fn two_inverters() -> Vec<Element> {
    let mirrored = Transform {
        reflect_x: true,
        angle_degrees: 180.0,
        ..Transform::IDENTITY
    };
    vec![
        place("INV", 0, 0, Transform::IDENTITY),
        place("INV", 500, 0, mirrored),
        // First output to the bridge.
        rect(MCON, 85, 45, 95, 55),
        rect(MET1, 80, 40, 150, 60),
        rect(VIA, 135, 45, 145, 55),
        // The bridge.
        rect(MET2, 130, 40, 510, 60),
        // From the bridge to the second input, at x = 480 to 500.
        rect(VIA, 485, 45, 495, 55),
        rect(MET1, 480, 40, 500, 60),
        rect(MCON, 485, 45, 495, 55),
        label(MET2_LABEL, "mid", 300, 50),
        // Another net, passing under the bridge on met1. No via, so no contact.
        rect(MET1, 250, 0, 270, 200),
        label(MET1_LABEL, "other", 260, 150),
    ]
}

fn sky130() -> Stack {
    Stack::built_in("sky130").unwrap()
}

fn graph(verilog: &str) -> Connectivity {
    Connectivity::build(&construkt_netlist::parse_verilog(verilog).unwrap(), None).unwrap()
}

const NETLIST: &str = "module chip(input a, output y, input other); wire mid;
    INV u1 (.A(a), .Y(mid)); INV u2 (.A(mid), .Y(y)); endmodule";

fn parts(found: &Trace<'_>, stack: &Stack) -> Vec<String> {
    let mut names: Vec<String> = found
        .shapes
        .iter()
        .map(|s| stack.parts()[s.part].name().to_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn follows_a_net_across_layers_and_into_cells() {
    let index = build(two_inverters());
    let stack = sky130();
    let found = trace_labeled(&index, &stack, &["mid"], TraceLimits::default()).unwrap();
    assert!(found.complete);
    assert_eq!(found.pieces, 1);
    assert_eq!(
        parts(&found, &stack),
        ["li1", "li1", "mcon", "mcon", "met1", "met1", "met2", "via", "via"]
    );
    assert_eq!(found.names().into_iter().collect::<Vec<_>>(), ["mid"]);
    let pins: Vec<(String, String)> = found
        .pins()
        .into_iter()
        .map(|p| (index.instance_path(&p.placement), p.pin))
        .collect();
    assert_eq!(pins.len(), 2);
    assert!(
        pins.contains(&("chip/INV#e0".into(), "Y".into())),
        "{pins:?}"
    );
    assert!(
        pins.contains(&("chip/INV#e1".into(), "A".into())),
        "{pins:?}"
    );
    let bounds = found.bounds().unwrap();
    assert_eq!((bounds.min().x, bounds.max().x), (80, 510));
}

#[test]
fn agrees_with_a_matching_netlist() {
    let index = build(two_inverters());
    let graph = graph(NETLIST);
    let mid = graph.net_id("mid").unwrap();
    let found = trace_net(&index, &graph, mid, &sky130(), TraceLimits::default()).unwrap();
    assert!(found.pins.agrees());
    assert_eq!(found.pins.matched, 2);
    assert_eq!(found.also_named, [] as [NetId; 0]);
}

#[test]
fn reports_an_open_circuit() {
    // Leave out the via at the far end of the bridge.
    let mut top = two_inverters();
    let Element::Boundary(via) = &top[6] else {
        panic!()
    };
    assert_eq!(via.layer, layer(VIA));
    top.remove(6);
    let index = build(top);
    let graph = graph(NETLIST);
    let mid = graph.net_id("mid").unwrap();
    let found = trace_net(&index, &graph, mid, &sky130(), TraceLimits::default()).unwrap();
    assert_eq!(found.pins.matched, 1);
    assert_eq!(
        found.pins.only_in_netlist,
        [PinCount {
            cell: "INV".into(),
            pin: "A".into(),
            count: 1
        }]
    );
    assert_eq!(found.pins.only_in_layout, [] as [PinCount; 0]);
}

#[test]
fn reports_a_short_circuit() {
    // Join the bridge and the wire that passes under it.
    let mut top = two_inverters();
    top.push(rect(VIA, 255, 45, 265, 55));
    let index = build(top);
    let graph = graph(NETLIST);
    let mid = graph.net_id("mid").unwrap();
    let found = trace_net(&index, &graph, mid, &sky130(), TraceLimits::default()).unwrap();
    assert_eq!(found.also_named, [graph.net_id("other").unwrap()]);
}

#[test]
fn reports_pins_the_netlist_puts_elsewhere() {
    let index = build(two_inverters());
    let graph = graph(
        "module chip(input a, output y, input other); wire mid;
        INV u1 (.A(a), .Y(mid)); INV u2 (.A(a), .Y(y)); endmodule",
    );
    let mid = graph.net_id("mid").unwrap();
    let found = trace_net(&index, &graph, mid, &sky130(), TraceLimits::default()).unwrap();
    assert_eq!(found.pins.only_in_netlist, [] as [PinCount; 0]);
    assert_eq!(found.pins.only_in_layout.len(), 1);
    assert_eq!(found.pins.only_in_layout[0].pin, "A");
}

#[test]
fn counts_the_pieces_of_a_split_net() {
    let index = build(vec![
        rect(MET1, 0, 0, 100, 10),
        label(MET1_LABEL, "vdd", 5, 5),
        label(MET1_LABEL, "vdd", 95, 5),
        rect(MET1, 0, 50, 100, 60),
        label(MET1_LABEL, "vdd", 5, 55),
        label(MET1_LABEL, "vdd", 5, 500),
    ]);
    let found = trace_labeled(&index, &sky130(), &["vdd"], TraceLimits::default()).unwrap();
    assert_eq!(found.shapes.len(), 2);
    assert_eq!(found.pieces, 2, "two labels share the first strip");
    assert_eq!(found.bare_starts, 1, "one label has no metal under it");
}

#[test]
fn slanted_wires_connect_only_what_they_touch() {
    let diagonal = Element::Path(Path {
        layer: layer(MET1),
        width: 10,
        end: PathEnd::Flush,
        points: vec![Point::new(0, 0), Point::new(1000, 1000)],
    });
    let index = build(vec![
        diagonal,
        rect(MET1, 990, 990, 1100, 1010),
        // Inside the wire's bounding box, but far from the wire.
        rect(MET1, 600, 100, 900, 300),
    ]);
    let start = Start {
        point: Point::new(500, 500),
        layer: layer(MET1),
    };
    let found = trace(&index, &sky130(), &[start], TraceLimits::default());
    assert_eq!(found.shapes.len(), 2);

    // The same goes for the starting point: here the wire is far away too.
    let start_at = |x, y| {
        let start = Start {
            point: Point::new(x, y),
            ..start
        };
        trace(&index, &sky130(), &[start], TraceLimits::default())
    };
    let empty = start_at(700, 50);
    assert_eq!((empty.shapes.len(), empty.bare_starts), (0, 1));
    assert_eq!(start_at(700, 200).shapes.len(), 1, "only the rectangle");
}

#[test]
fn stops_at_its_limits_and_says_so() {
    let chain: Vec<Element> = (0..50)
        .map(|i| rect(MET1, i * 10, 0, i * 10 + 10, 5))
        .collect();
    let index = build(chain);
    let start = [Start {
        point: Point::new(0, 0),
        layer: layer(MET1),
    }];
    let run = |max_shapes, max_checks| {
        let limits = TraceLimits {
            max_shapes,
            max_checks,
        };
        trace(&index, &sky130(), &start, limits)
    };
    let all = run(50, 1000);
    assert!(all.complete);
    assert_eq!(all.shapes.len(), 50);
    let some = run(20, 1000);
    assert!(!some.complete);
    assert_eq!(some.shapes.len(), 20);
    assert!(!run(50, 20).complete);
}

#[test]
fn explains_where_it_cannot_start() {
    let index = build(vec![
        label((83, 44), "note", 0, 0),
        label(MET1_LABEL, "floating", 0, 0),
    ]);
    let start = |name| trace_labeled(&index, &sky130(), &[name], TraceLimits::default());
    assert_eq!(
        start("nope").unwrap_err(),
        TraceError::NoLabel("nope".into())
    );
    assert_eq!(
        start("note").unwrap_err(),
        TraceError::NotOnMetal {
            net: "note".into(),
            layers: vec![layer((83, 44))]
        }
    );
    assert!(start("floating").is_err());
}

#[test]
fn reads_layer_stacks() {
    for name in Stack::built_in_names() {
        assert!(Stack::built_in(name).is_some());
    }
    // One cut layer may join several metals, named before their own lines.
    let stack = Stack::parse(
        "via contact 66/44 joins li1 poly  # to either one
         metal poly 66/20
         metal li1 67/20 67/21 labels 67/5",
    )
    .unwrap();
    assert_eq!(stack.parts().len(), 3);
    assert!(stack.parts()[0].is_via());
    assert_eq!(stack.part_on(layer((67, 21))), Some(2));
    assert_eq!(stack.labeled_by(layer((67, 5))), Some(2));
    assert_eq!(stack.part_on(layer((67, 5))), None);
}

#[test]
fn explains_bad_layer_stacks() {
    let message = |text| match Stack::parse(text).unwrap_err() {
        StackError::Line { line, message } => format!("{line}: {message}"),
        other => other.to_string(),
    };
    assert!(message("# nothing").contains("no metal"));
    assert!(message("\nmetall m1 1/0").starts_with("2: expected"));
    assert!(message("metal").contains("needs a name"));
    assert!(message("metal m1").contains("at least one layer"));
    assert!(message("metal m1 68").contains("not a layer"));
    assert!(message("metal m1 1/0\nmetal m1 2/0").contains("described twice"));
    assert!(message("metal m1 1/0\nmetal m2 1/0").contains("used twice"));
    assert!(message("metal m1 1/0 labels 1/5\nmetal m2 2/0 labels 1/5").contains("used twice"));
    assert!(message("metal m1 1/0\nvia v 2/0 joins m1").contains("needs the metals"));
    assert!(message("metal m1 1/0\nvia v 2/0 joins m1 m2").contains("not a metal"));
    let missing = Stack::load("/no/such/file").unwrap_err().to_string();
    assert!(missing.contains("sky130"), "{missing}");
}
