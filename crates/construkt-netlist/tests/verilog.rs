//! Verilog reader: the constructs gate-level netlists use.

use construkt_netlist::{parse_verilog, Connection, Direction, Pin};

fn named(pin: &str, nets: &[&str]) -> Connection {
    Connection {
        pin: Pin::Named(pin.to_owned()),
        nets: nets.iter().map(|n| (*n).to_owned()).collect(),
    }
}

#[test]
fn ansi_header_with_buses() {
    let n = parse_verilog(
        "module top (input wire clk, input [3:0] d, output reg [0:1] q, inout io);\nendmodule",
    )
    .unwrap();
    let top = n.module("top").unwrap();
    let names: Vec<_> = top.ports.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["clk", "d", "q", "io"]);
    assert_eq!(top.ports[1].bits, ["d[3]", "d[2]", "d[1]", "d[0]"]);
    assert_eq!(top.ports[1].direction, Direction::Input);
    assert_eq!(top.ports[2].bits, ["q[0]", "q[1]"]);
    assert_eq!(top.ports[2].direction, Direction::Output);
    assert_eq!(top.ports[3].direction, Direction::Inout);
}

#[test]
fn non_ansi_header_takes_directions_from_the_body() {
    let n = parse_verilog("module m(a, y);\n input [1:0] a;\n output y;\nendmodule").unwrap();
    let m = n.module("m").unwrap();
    assert_eq!(m.ports[0].bits, ["a[1]", "a[0]"]);
    assert_eq!(m.ports[1].direction, Direction::Output);
}

#[test]
fn instances_named_positional_and_unconnected() {
    let n = parse_verilog(
        "module top(a, b, y);
           input a, b; output y;
           wire [3:0] bus;
           sky130_fd_sc_hd__nand2_1 _1_ (.A(a), .B(b), .Y(bus[2]), .VPB());
           inv #(.W(2)) u2 (bus[2], y), u3 (y, );
           and (y, a, b);
         endmodule",
    )
    .unwrap();
    let top = n.module("top").unwrap();
    assert_eq!(top.instances.len(), 4);
    let nand = &top.instances[0];
    assert_eq!(nand.master, "sky130_fd_sc_hd__nand2_1");
    assert_eq!(
        nand.connections,
        [
            named("A", &["a"]),
            named("B", &["b"]),
            named("Y", &["bus[2]"])
        ]
    );
    assert_eq!(top.instances[1].name, "u2");
    assert_eq!(top.instances[1].connections[1].pin, Pin::Position(1));
    assert_eq!(top.instances[2].name, "u3");
    assert_eq!(
        top.instances[2].connections.len(),
        1,
        "empty position skipped"
    );
    assert_eq!(top.instances[3].master, "and");
    assert!(n.warnings.is_empty(), "{:?}", n.warnings);
}

#[test]
fn bus_expressions_expand_to_bits() {
    let n = parse_verilog(
        "module top;
           wire [3:0] d; wire [1:0] s;
           reg4 r (.D(d), .S({s[0], 1'b1}), .T(d[2:1]), .R({2{s[1]}}), .K(4'b10x1));
         endmodule",
    )
    .unwrap();
    let c = &n.module("top").unwrap().instances[0].connections;
    assert_eq!(c[0].nets, ["d[3]", "d[2]", "d[1]", "d[0]"]);
    assert_eq!(c[1].nets, ["s[0]", "1'b1"]);
    assert_eq!(c[2].nets, ["d[2]", "d[1]"]);
    assert_eq!(c[3].nets, ["s[1]", "s[1]"]);
    assert_eq!(c[4].nets, ["1'b1", "1'b0", "1'bx", "1'b1"]);
}

#[test]
fn escaped_identifiers_and_attributes() {
    let n = parse_verilog(
        "(* top *) module top;
           (* keep *) buf \\u_core.buf[0]  (.A(\\data[3] ), .Y(out));
         endmodule",
    )
    .unwrap();
    let inst = &n.module("top").unwrap().instances[0];
    assert_eq!(inst.name, "u_core.buf[0]");
    assert_eq!(inst.connections[0].nets, ["data[3]"]);
}

#[test]
fn ifdef_picks_one_definition() {
    let src = "`ifdef USE_POWER_PINS
module cell(A, Y, VPWR); input A; output Y; input VPWR; endmodule
`else
module cell(A, Y); input A; output Y; endmodule
`endif";
    let n = parse_verilog(src).unwrap();
    assert_eq!(n.modules.len(), 1);
    assert_eq!(n.modules[0].ports.len(), 2);
    let with_power = parse_verilog(&format!("`define USE_POWER_PINS\n{src}")).unwrap();
    assert_eq!(with_power.modules[0].ports.len(), 3);
}

#[test]
fn assigns_become_aliases_and_logic_is_reported() {
    let n = parse_verilog(
        "module top(a, y, z);
           input [1:0] a; output [1:0] y; output z;
           wire w = a[0];
           assign y = a, z = a[0] & a[1];
         endmodule",
    )
    .unwrap();
    let top = n.module("top").unwrap();
    assert_eq!(
        top.aliases,
        [
            ("w".to_owned(), "a[0]".to_owned()),
            ("y[1]".to_owned(), "a[1]".to_owned()),
            ("y[0]".to_owned(), "a[0]".to_owned()),
        ]
    );
    assert_eq!(n.warnings.len(), 1);
}

#[test]
fn behavioral_code_is_skipped_with_a_warning() {
    let n = parse_verilog(
        "module dff(input d, clk, output reg q);
           always @(posedge clk) begin if (d) q <= 1; else begin q <= 0; end end
           specify (clk => q) = 1; endspecify
           buf b1 (.A(d), .Y(x));
         endmodule",
    )
    .unwrap();
    let m = n.module("dff").unwrap();
    assert_eq!(m.instances.len(), 1);
    assert_eq!(m.ports.len(), 3);
    assert_eq!(n.warnings.len(), 1);
    assert!(n.warnings[0].message.contains("always"));
}

#[test]
fn huge_bus_range_is_not_expanded() {
    let n = parse_verilog("module m(input [999999999:0] a); endmodule").unwrap();
    assert_eq!(n.modules[0].ports[0].bits, ["a"]);
    assert_eq!(n.warnings.len(), 1);
}

#[test]
fn missing_endmodule_is_an_error() {
    let err = parse_verilog("module m(a);\n input a;\n").unwrap_err();
    assert!(err.to_string().contains("endmodule"), "{err}");
}
