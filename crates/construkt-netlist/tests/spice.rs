//! SPICE and CDL reader.

use construkt_netlist::{parse_spice, Direction, Pin, TOP_LEVEL};

#[test]
fn subcircuit_with_devices_and_continuations() {
    let n = parse_spice(
        "* an inverter
.SUBCKT inv A Y VDD VSS params: w=1
*.PININFO A:I Y:O VDD:B
MP1 Y A VDD VDD pfet w=1u
+ l=0.15u
MN1 Y A VSS VSS nfet w = 0.65u l=0.15u $ inline comment
R1 Y VSS 1k
C1 Y VSS cload
.ENDS inv
",
    )
    .unwrap();
    let inv = n.module("inv").unwrap();
    let pins: Vec<_> = inv
        .ports
        .iter()
        .map(|p| (p.name.as_str(), p.direction))
        .collect();
    assert_eq!(
        pins,
        [
            ("A", Direction::Input),
            ("Y", Direction::Output),
            ("VDD", Direction::Inout),
            ("VSS", Direction::Unknown)
        ]
    );
    let masters: Vec<_> = inv.instances.iter().map(|i| i.master.as_str()).collect();
    assert_eq!(masters, ["pfet", "nfet", "R", "cload"]);
    let gate = &inv.instances[1].connections[1];
    assert_eq!(gate.pin, Pin::Named("g".to_owned()));
    assert_eq!(gate.nets, ["A"]);
    assert!(n.warnings.is_empty(), "{:?}", n.warnings);
}

#[test]
fn subcircuit_calls_are_positional() {
    let n = parse_spice(
        ".subckt buf a y\nX1 a mid inv\nXI2 mid y / inv m=2\n.ends\n.subckt inv a y\n.ends",
    )
    .unwrap();
    let buf = n.module("buf").unwrap();
    assert_eq!(buf.instances[1].master, "inv");
    assert_eq!(buf.instances[1].connections[1].pin, Pin::Position(1));
    assert_eq!(buf.instances[1].connections[1].nets, ["y"]);
}

#[test]
fn devices_outside_subcircuits_go_into_a_top_level_module() {
    let n = parse_spice("V1 vdd 0 1.8\nX1 vdd 0 in out inv\n.include models.lib\n.end\nX2 ignored")
        .unwrap();
    let top = n.module(TOP_LEVEL).unwrap();
    assert_eq!(top.instances.len(), 2);
    assert_eq!(
        n.warnings.len(),
        1,
        "the .include is reported, not followed"
    );
}

#[test]
fn structural_errors() {
    assert!(parse_spice(".subckt a x\n.subckt b y\n.ends\n.ends").is_err());
    assert!(parse_spice(".ends").is_err());
    assert!(parse_spice(".subckt a x\nR1 x 0 1").is_err());
}

#[test]
fn short_device_lines_are_warnings() {
    let n = parse_spice(".subckt a x\nM1 x x\nZ1 x\n.ends").unwrap();
    assert_eq!(n.module("a").unwrap().instances.len(), 0);
    assert_eq!(n.warnings.len(), 2);
}
