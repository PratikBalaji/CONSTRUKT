//! Cell counts and label checks on small, hand-made designs.

use std::fmt::Write as _;

use construkt_core::Point;
use construkt_gds::{ArrayRef, Cell, Element, Library, Reference, Transform, Units};
use construkt_graph::Connectivity;
use construkt_index::LayoutIndex;
use construkt_xref::compare;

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
