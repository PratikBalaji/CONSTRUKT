//! Connectivity graph: flattening, net merging and queries.

use std::sync::Arc;

use std::fmt::Write as _;

use construkt_graph::{BuildLimits, Connectivity, Direction, GraphError};
use construkt_netlist::{parse_spice, parse_verilog, Netlist};

/// Black-box cells, as in a standard cell library's `.blackbox.v`.
const CELLS: &str = "
module inv(input A, output Y); endmodule
module nand2(input A, input B, output Y); endmodule
module dff(input D, input CLK, output Q); endmodule
";

fn verilog(src: &str) -> Netlist {
    let mut n = parse_verilog(CELLS).unwrap();
    n.extend(parse_verilog(src).unwrap());
    assert!(n.warnings.is_empty(), "{:?}", n.warnings);
    n
}

/// `instance.pin` for every pin on a net, sorted.
fn pins_on(g: &Connectivity, net: &str) -> Vec<String> {
    let id = g.net_id(net).unwrap_or_else(|| panic!("no net {net}"));
    let mut v: Vec<String> = g
        .net(id)
        .pins
        .iter()
        .map(|p| {
            let (leaf, pin) = g.pin(*p);
            format!("{}.{}", leaf.path, pin.pin)
        })
        .collect();
    v.sort();
    v
}

const HIER: &str = "
module half(input a, input b, output y);
  wire n;
  nand2 g1 (.A(a), .B(b), .Y(n));
  inv g2 (.A(n), .Y(y));
endmodule
module top(input x, input z, output out);
  wire mid;
  half h1 (.a(x), .b(z), .y(mid));
  half h2 (.a(mid), .b(z), .y(out));
endmodule
";

#[test]
fn flattens_hierarchy_and_merges_nets_across_ports() {
    let g = Connectivity::build(&verilog(HIER), None).unwrap();
    assert_eq!(g.top(), "top");
    assert_eq!(g.instances().len(), 4);
    assert_eq!(pins_on(&g, "mid"), ["h1/g2.Y", "h2/g1.A"]);
    assert_eq!(pins_on(&g, "z"), ["h1/g1.B", "h2/g1.B"]);
    // Inner names are aliases of the top-level name.
    let mid = g.net(g.net_id("mid").unwrap());
    assert_eq!(mid.aliases, [Arc::from("h1/y"), Arc::from("h2/a")]);
    assert_eq!(g.net_id("h2/a"), g.net_id("mid"));
    // Internal nets keep their hierarchical name.
    assert_eq!(pins_on(&g, "h1/n"), ["h1/g1.Y", "h1/g2.A"]);
}

#[test]
fn directions_come_from_cell_definitions() {
    let g = Connectivity::build(&verilog(HIER), None).unwrap();
    let mid = g.net(g.net_id("mid").unwrap());
    let drivers: Vec<_> = mid
        .pins
        .iter()
        .map(|p| g.pin(*p))
        .filter(|(_, pin)| pin.direction == Direction::Output)
        .map(|(leaf, _)| &*leaf.path)
        .collect();
    assert_eq!(drivers, ["h1/g2"]);
    let ports: Vec<_> = g
        .ports()
        .iter()
        .map(|p| (p.name.as_str(), p.direction))
        .collect();
    assert_eq!(
        ports,
        [
            ("x", Direction::Input),
            ("z", Direction::Input),
            ("out", Direction::Output)
        ]
    );
}

#[test]
fn buses_connect_bit_by_bit() {
    let g = Connectivity::build(
        &verilog(
            "module reg2(input [1:0] d, input clk, output [1:0] q);
               dff f1 (.D(d[1]), .CLK(clk), .Q(q[1]));
               dff f0 (.D(d[0]), .CLK(clk), .Q(q[0]));
             endmodule
             module top(input [3:0] in, input clk, output [1:0] out);
               reg2 r (.d(in[2:1]), .clk(clk), .q(out));
             endmodule",
        ),
        None,
    )
    .unwrap();
    assert_eq!(pins_on(&g, "in[2]"), ["r/f1.D"]);
    assert_eq!(pins_on(&g, "in[1]"), ["r/f0.D"]);
    assert_eq!(pins_on(&g, "out[0]"), ["r/f0.Q"]);
    assert!(
        g.net_id("in[3]").is_some(),
        "top ports exist even if unused"
    );
}

#[test]
fn assigns_and_constants_join_nets() {
    let g = Connectivity::build(
        &verilog(
            "module top(input a, output y);
               wire b; assign b = a;
               inv u1 (.A(b), .Y(y));
               nand2 u2 (.A(a), .B(1'b1), .Y());
               nand2 u3 (.A(1'b1), .B(1'b0), .Y(y));
             endmodule",
        ),
        None,
    )
    .unwrap();
    assert_eq!(pins_on(&g, "a"), ["u1.A", "u2.A"]);
    assert_eq!(g.net_id("b"), g.net_id("a"));
    assert_eq!(pins_on(&g, "1'b1"), ["u2.B", "u3.A"]);
}

#[test]
fn spice_positions_use_subcircuit_pin_names() {
    let n = parse_spice(
        ".subckt inv A Y VDD VSS
M1 Y A VDD VDD pfet
M2 Y A VSS VSS nfet
.ends
.subckt buf in out vdd vss
X1 in mid vdd vss inv
X2 mid out vdd vss inv
Xr out vss res_model
.ends",
    )
    .unwrap();
    let g = Connectivity::build(&n, None).unwrap();
    assert_eq!(g.top(), "buf");
    assert_eq!(g.instances().len(), 5);
    assert_eq!(
        pins_on(&g, "mid"),
        ["X1/M1.d", "X1/M2.d", "X2/M1.g", "X2/M2.g"]
    );
    assert_eq!(
        pins_on(&g, "out")[..2],
        ["X2/M1.d".to_owned(), "X2/M2.d".to_owned()]
    );
    assert!(
        pins_on(&g, "out").contains(&"Xr.0".to_owned()),
        "unknown master: numbered pins"
    );
}

#[test]
fn neighbors_and_trace_skip_high_fanout_nets() {
    let g = Connectivity::build(&verilog(HIER), None).unwrap();
    let h1g1 = g.instance_id("h1/g1").unwrap();
    let h2g2 = g.instance_id("h2/g2").unwrap();

    let neighbors: Vec<_> = g
        .neighbors(h1g1, 100)
        .into_iter()
        .map(|(i, _)| &*g.instance(i).path)
        .collect();
    assert_eq!(neighbors, ["h1/g2", "h2/g1"], "h2/g1 shares net z");
    let without_z: Vec<_> = g
        .neighbors(h1g1, 1)
        .into_iter()
        .map(|(i, _)| &*g.instance(i).path)
        .collect();
    assert!(without_z.is_empty(), "every net of h1/g1 has 2 pins");

    let hops = g.trace(h1g1, h2g2, 100).unwrap();
    let route: Vec<_> = hops
        .iter()
        .map(|h| format!("{} -> {}", g.net(h.net).name, g.instance(h.instance).path))
        .collect();
    assert_eq!(route, ["z -> h2/g1", "h2/n -> h2/g2"]);
    assert!(g.trace(h1g1, h2g2, 1).is_none());
    assert_eq!(g.trace(h1g1, h1g1, 1), Some(vec![]));
}

#[test]
fn choosing_the_top() {
    let n = verilog(HIER);
    assert_eq!(
        Connectivity::build(&n, Some("half"))
            .unwrap()
            .instances()
            .len(),
        2
    );
    assert_eq!(
        Connectivity::build(&n, Some("nope")).unwrap_err(),
        GraphError::UnknownTop("nope".to_owned())
    );
    let two = verilog("module a; inv u(); endmodule module b; inv u(); endmodule");
    assert_eq!(
        Connectivity::build(&two, None).unwrap_err(),
        GraphError::AmbiguousTop(vec!["a".to_owned(), "b".to_owned()])
    );
    assert_eq!(
        Connectivity::build(&parse_verilog(CELLS).unwrap(), None).unwrap_err(),
        GraphError::NoTop
    );
}

#[test]
fn bad_hierarchies_fail_cleanly() {
    let mut dup = verilog(HIER);
    dup.extend(parse_verilog("module half; endmodule").unwrap());
    assert_eq!(
        Connectivity::build(&dup, Some("top")).unwrap_err(),
        GraphError::Duplicate("half".to_owned())
    );

    let cycle =
        verilog("module a; b u(); endmodule module b; a u(); endmodule module t; a u(); endmodule");
    assert!(matches!(
        Connectivity::build(&cycle, Some("t")).unwrap_err(),
        GraphError::Cycle(_)
    ));
}

#[test]
fn limits_stop_netlist_bombs() {
    // Each level instantiates the one below 10 times: 10^6 leaves.
    let mut src = String::from("module l0; inv u(); endmodule\n");
    for level in 1..=6 {
        write!(src, "module l{level};").unwrap();
        for i in 0..10 {
            write!(src, " l{} u{i}();", level - 1).unwrap();
        }
        src.push_str(" endmodule\n");
    }
    let n = verilog(&src);
    let limits = BuildLimits {
        max_instances: 1000,
        ..BuildLimits::default()
    };
    assert_eq!(
        Connectivity::build_with_limits(&n, None, limits).unwrap_err(),
        GraphError::LimitExceeded {
            limit: "instance",
            max: 1000
        }
    );
    let shallow = BuildLimits {
        max_depth: 3,
        ..BuildLimits::default()
    };
    assert!(matches!(
        Connectivity::build_with_limits(&n, None, shallow).unwrap_err(),
        GraphError::LimitExceeded {
            limit: "hierarchy depth",
            ..
        }
    ));
}

#[test]
fn narrow_connections_to_wide_inputs_are_zero_extended() {
    let g = Connectivity::build(
        &verilog(
            "module wide(input [3:0] A, output [3:0] Y); endmodule
             module top(input a, output y);
               wide u (.A(a), .Y(y));
             endmodule",
        ),
        None,
    )
    .unwrap();
    assert_eq!(pins_on(&g, "a"), ["u.A[0]"]);
    assert_eq!(pins_on(&g, "1'b0"), ["u.A[1]", "u.A[2]", "u.A[3]"]);
    // Outputs are not extended: the upper bits are simply unconnected.
    assert_eq!(pins_on(&g, "y"), ["u.Y[0]"]);
    assert_eq!(g.instance(g.instance_id("u").unwrap()).pins.len(), 5);
}

#[test]
fn spice_ground_and_global_nets_are_shared_across_subcircuits() {
    let n = parse_spice(
        ".global VDD
.subckt load a
R1 a VDD 1k
R2 a 0 1k
.ends
.subckt pair x y
X1 x load
X2 y load
.ends",
    )
    .unwrap();
    let g = Connectivity::build(&n, None).unwrap();
    assert_eq!(pins_on(&g, "VDD"), ["X1/R1.n", "X2/R1.n"]);
    assert_eq!(pins_on(&g, "0"), ["X1/R2.n", "X2/R2.n"]);
}

#[test]
fn a_pin_named_like_a_global_joins_the_global_net() {
    let n = parse_spice(
        ".global VDD
.subckt cell a VDD
R1 a VDD 1k
.ends
.subckt top p
X1 p rail cell
R9 rail VDD 1k
.ends",
    )
    .unwrap();
    let g = Connectivity::build(&n, None).unwrap();
    assert_eq!(g.net_id("rail"), g.net_id("VDD"));
}
