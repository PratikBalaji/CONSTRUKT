//! Look-alikes find each other; different things do not.

use construkt_core::{Layer, Point};
use construkt_embed::{cell_fingerprints, module_fingerprints, nearest, Fingerprint};
use construkt_gds::{Boundary, Cell, Element, Library, Reference, Text, Transform, Units};

fn rect(layer: u16, x0: i64, y0: i64, x1: i64, y1: i64) -> Element {
    Element::Boundary(Boundary {
        layer: Layer { layer, datatype: 0 },
        points: vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ],
    })
}

fn label(text: &str) -> Element {
    Element::Text(Text {
        layer: Layer {
            layer: 99,
            datatype: 0,
        },
        position: Point::new(0, 0),
        text: text.to_owned(),
        transform: Transform::IDENTITY,
    })
}

fn cell(name: &str, elements: Vec<Element>) -> Cell {
    let mut c = Cell::new(name);
    c.elements = elements;
    c
}

fn closest(prints: &[(String, Fingerprint)], name: &str) -> String {
    let query = &prints.iter().find(|(n, _)| n == name).unwrap().1;
    let others = prints
        .iter()
        .filter(|(n, _)| n != name)
        .map(|(n, f)| (n.as_str(), f));
    nearest(query, others, 1)[0].0.to_owned()
}

#[test]
fn a_wider_copy_of_a_cell_is_its_closest_match() {
    let mut lib = Library::new("lib", Units::default());
    lib.cells = vec![
        // Two "inverters": the same layer proportions at two sizes.
        cell(
            "inv_1",
            vec![
                rect(1, 0, 0, 10, 10),
                rect(2, 0, 0, 10, 30),
                label("A"),
                label("Y"),
            ],
        ),
        cell(
            "inv_4",
            vec![
                rect(1, 0, 0, 40, 10),
                rect(2, 0, 0, 40, 30),
                label("A"),
                label("Y"),
            ],
        ),
        // A different cell: other layers and pins.
        cell(
            "dff_1",
            vec![
                rect(3, 0, 0, 50, 50),
                rect(1, 0, 0, 5, 5),
                label("D"),
                label("CLK"),
                label("Q"),
            ],
        ),
    ];
    let prints = cell_fingerprints(&lib);
    assert_eq!(closest(&prints, "inv_1"), "inv_4");
    assert_eq!(closest(&prints, "inv_4"), "inv_1");
}

#[test]
fn hierarchy_and_arrays_count_toward_a_cell() {
    let mut lib = Library::new("lib", Units::default());
    lib.cells = vec![
        cell("leaf", vec![rect(5, 0, 0, 10, 10)]),
        cell(
            "parent",
            vec![Element::Ref(Reference {
                cell: "leaf".to_owned(),
                origin: Point::new(0, 0),
                transform: Transform::IDENTITY,
            })],
        ),
        cell("other", vec![rect(6, 0, 0, 10, 10)]),
    ];
    let prints = cell_fingerprints(&lib);
    let score = |a: usize, b: usize| prints[a].1.compare(&prints[b].1).score;
    assert!((score(0, 1) - 1.0).abs() < 1e-5, "same material");
    assert!(score(0, 2) < 0.01, "nothing in common");
}

#[test]
fn transistor_cells_match_their_other_drive_strengths() {
    let netlist = construkt_netlist::parse_spice(
        "
.subckt lib__inv_1 A Y VDD VSS
M1 Y A VSS VSS nfet
M2 Y A VDD VDD pfet
.ends
.subckt lib__inv_2 A Y VDD VSS
M1 Y A VSS VSS nfet
M2 VSS A Y VSS nfet
M3 Y A VDD VDD pfet
M4 VDD A Y VDD pfet
.ends
.subckt lib__nand2_1 A B Y VDD VSS
M1 Y A n1 VSS nfet
M2 n1 B VSS VSS nfet
M3 Y A VDD VDD pfet
M4 Y B VDD VDD pfet
.ends
.subckt lib__nor2_1 A B Y VDD VSS
M1 Y A VSS VSS nfet
M2 Y B VSS VSS nfet
M3 Y A n1 VDD pfet
M4 n1 B VDD VDD pfet
.ends
.subckt lib__nand2_2 A B Y VDD VSS
M1 Y A n1 VSS nfet
M2 n1 A Y VSS nfet
M3 n1 B VSS VSS nfet
M4 VSS B n1 VSS nfet
M5 Y A VDD VDD pfet
M6 Y A VDD VDD pfet
M7 Y B VDD VDD pfet
M8 VDD B Y VDD pfet
.ends
",
    )
    .unwrap();
    let prints = module_fingerprints(&netlist);
    assert_eq!(closest(&prints, "lib__inv_2"), "lib__inv_1");
    assert_eq!(closest(&prints, "lib__nand2_2"), "lib__nand2_1");
    // NAND and NOR use the same parts; the wiring tells them apart.
    let nand = &prints.iter().find(|(n, _)| n == "lib__nand2_1").unwrap().1;
    let nand2 = &prints.iter().find(|(n, _)| n == "lib__nand2_2").unwrap().1;
    let nor = &prints.iter().find(|(n, _)| n == "lib__nor2_1").unwrap().1;
    assert!(nand.compare(nand2).score > nand.compare(nor).score);
}

#[test]
fn assign_aliases_count_as_one_wire() {
    let read = |text: &str| {
        let netlist = construkt_netlist::parse_verilog(text).unwrap();
        construkt_embed::module_fingerprints(&netlist)
            .into_iter()
            .find(|(name, _)| name == "top")
            .unwrap()
            .1
    };
    let direct = read("module top(a, y); input a; output y; inv u(.A(a), .Y(y)); endmodule");
    let aliased = read(
        "module top(a, y); input a; output y; wire n; inv u(.A(a), .Y(n)); assign y = n; endmodule",
    );
    let dangling =
        read("module top(a, y); input a; output y; wire n; inv u(.A(a), .Y(n)); endmodule");
    assert!((direct.compare(&aliased).score - 1.0).abs() < 1e-6);
    assert!(direct.compare(&dangling).score < 0.99);
}
