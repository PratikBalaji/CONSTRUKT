//! Cell counts and label checks on small, hand-made designs.

use std::fmt::Write as _;

use construkt_core::{Layer, Point};
use construkt_gds::{ArrayRef, Cell, Element, Library, Reference, Text, Transform, Units};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::{compare, net_labels};

fn place(cell: &str) -> Element {
    Element::Ref(Reference {
        cell: cell.to_owned(),
        origin: Point::new(0, 0),
        transform: Transform::IDENTITY,
    })
}

fn grid(cell: &str, columns: u16, rows: u16) -> Element {
    Element::Array(ArrayRef {
        cell: cell.to_owned(),
        columns,
        rows,
        origin: Point::new(0, 0),
        column_end: Point::new(i64::from(columns) * 10, 0),
        row_end: Point::new(0, i64::from(rows) * 10),
        transform: Transform::IDENTITY,
    })
}

fn cell(name: &str, elements: Vec<Element>) -> Cell {
    Cell {
        name: name.to_owned(),
        elements,
    }
}

fn graph(verilog: &str) -> Connectivity {
    Connectivity::build(&construkt_netlist::parse_verilog(verilog).unwrap(), None).unwrap()
}

#[test]
fn counts_copies_through_blocks_and_arrays() {
    // TOP places BLOCK twice; BLOCK holds a 2x3 array of NAND and one INV.
    let layout = Library {
        name: "chip".to_owned(),
        units: Units::default(),
        cells: vec![
            cell("NAND", vec![]),
            cell("inv", vec![]),
            cell("FILL", vec![]),
            cell("BLOCK", vec![grid("NAND", 2, 3), place("inv")]),
            cell("TOP", vec![place("BLOCK"), place("BLOCK"), place("FILL")]),
        ],
    };
    let index = LayoutIndex::build(&layout, "TOP").unwrap();
    let mut nands = String::new();
    for i in 0..12 {
        let _ = write!(nands, "NAND n{i} (.A(a)); ");
    }
    let verilog = format!("module TOP(input a); {nands}INV i0 (.A(a)); XOR x0 (.A(a)); endmodule");
    let report = compare(&layout, &index, &graph(&verilog));

    let row = |name: &str| report.cells.iter().find(|c| c.name == name).unwrap();
    assert!(row("NAND").agrees(), "12 on each side");
    assert_eq!(row("INV").in_layout, 2, "matched ignoring case");
    assert_eq!(row("INV").layout_name.as_deref(), Some("inv"));
    assert_eq!(row("INV").in_netlist, 1);
    assert_eq!(
        report
            .netlist_only()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["XOR"]
    );
    assert_eq!(
        report
            .layout_only()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["FILL"],
        "a leaf the netlist never uses; BLOCK is not a leaf"
    );
    assert_eq!(report.agreeing(), 1);
    // Disagreements come first.
    assert!(!report.cells[0].agrees());
    assert!(report.cells.last().unwrap().agrees());
}

#[test]
fn one_layout_cell_is_never_counted_for_two_netlist_types() {
    // The netlist uses both INV and inv; the layout has only INV.
    let layout = Library {
        name: "chip".to_owned(),
        units: Units::default(),
        cells: vec![cell("INV", vec![]), cell("TOP", vec![place("INV")])],
    };
    let index = LayoutIndex::build(&layout, "TOP").unwrap();
    let report = compare(
        &layout,
        &index,
        &graph("module TOP(input a); INV u0 (.A(a)); inv u1 (.A(a)); endmodule"),
    );
    let row = |name: &str| report.cells.iter().find(|c| c.name == name).unwrap();
    assert!(row("INV").agrees());
    assert_eq!(row("inv").in_layout, 0, "INV is already taken");
    assert_eq!(report.agreeing(), 1);
}

#[test]
fn case_insensitive_matches_must_be_unambiguous() {
    // `inv` could be either Inv or INV, so it matches neither.
    let layout = Library {
        name: "chip".to_owned(),
        units: Units::default(),
        cells: vec![
            cell("Inv", vec![]),
            cell("INV", vec![]),
            cell("TOP", vec![place("Inv"), place("INV")]),
        ],
    };
    let index = LayoutIndex::build(&layout, "TOP").unwrap();
    let report = compare(
        &layout,
        &index,
        &graph("module TOP(input a); inv u0 (.A(a)); endmodule"),
    );
    assert_eq!(report.netlist_only().count(), 1);
    assert_eq!(report.layout_only().count(), 2);
}

#[test]
fn label_search_stops_at_its_limit() {
    // A label "a" inside a cell placed 100 x 100 times is 10,000 labels.
    let label = Element::Text(Text {
        layer: Layer {
            layer: 1,
            datatype: 0,
        },
        position: Point::new(1, 1),
        text: "a".to_owned(),
        transform: Transform::IDENTITY,
    });
    let layout = Library {
        name: "chip".to_owned(),
        units: Units::default(),
        cells: vec![
            cell("PIN", vec![label]),
            cell("TOP", vec![grid("PIN", 100, 100)]),
        ],
    };
    let index = LayoutIndex::build(&layout, "TOP").unwrap();
    let g = graph("module TOP(input a); PIN u0 (.A(a)); endmodule");
    let a = g.net_id("a").unwrap();

    assert!(net_labels(&index, &g, a, true, 10).hits.is_empty());
    let some = net_labels(&index, &g, a, false, 25);
    assert_eq!(some.hits.len(), 25);
    assert!(!some.complete);
    let all = net_labels(&index, &g, a, false, 10_000);
    assert_eq!(all.hits.len(), 10_000);
    assert!(all.complete, "exactly at the limit is still complete");
}
