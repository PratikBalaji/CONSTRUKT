//! End-to-end: a real MCP client talks to the server over an in-memory pipe.

use std::path::PathBuf;

use rmcp::model::{CallToolRequestParams, ClientConfig};
use rmcp::{ClientHandler, ServiceExt as _};
use serde_json::{json, Value};

#[derive(Debug, Clone, Default)]
struct TestClient;

impl ClientHandler for TestClient {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::default()
    }
}

fn fixture() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../construkt-gds/tests/fixtures/gdstk_inverter.gds"
    ))
}

fn netlist_fixtures() -> [PathBuf; 2] {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"));
    [dir.join("counter.v"), dir.join("cells.cdl")]
}

type Client = rmcp::service::RunningService<rmcp::RoleClient, TestClient>;

async fn connect() -> Client {
    let mut files = vec![fixture()];
    files.extend(netlist_fixtures());
    serve(construkt_mcp::load(&files, &construkt_mcp::Options::default()).unwrap()).await
}

async fn serve(server: construkt_mcp::Server) -> Client {
    let (server_io, client_io) = tokio::io::duplex(64 * 1024);
    tokio::spawn(async move {
        server
            .serve(server_io)
            .await
            .unwrap()
            .waiting()
            .await
            .unwrap();
    });
    TestClient.serve(client_io).await.unwrap()
}

async fn call(client: &Client, tool: &str, args: Value) -> Result<Value, String> {
    let Value::Object(args) = args else {
        panic!("arguments must be an object")
    };
    match client
        .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(args))
        .await
    {
        Ok(result) if result.is_error != Some(true) => Ok(result
            .structured_content
            .expect("tools return structured JSON")),
        Ok(result) => Err(format!("{:?}", result.content)),
        Err(e) => Err(e.to_string()),
    }
}

#[tokio::test]
async fn advertises_read_only_tools() {
    let client = connect().await;
    let info = client.peer_info().expect("server info");
    assert_eq!(info.server_info.as_ref().unwrap().name, "construkt");
    assert!(info
        .instructions
        .as_deref()
        .unwrap()
        .contains("instance path"));

    let tools = client.list_all_tools().await.unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "compare_layout_netlist",
            "describe_cell",
            "describe_instance",
            "describe_net",
            "find_instances",
            "find_labels",
            "find_nets",
            "fuzzy_find",
            "gather_facts",
            "list_cells",
            "list_layouts",
            "locate_net",
            "netlist_summary",
            "query_region",
            "search_design",
            "similar_cells",
            "similar_instances",
            "similar_modules",
            "trace_connection",
            "trace_metal"
        ]
    );
    for tool in &tools {
        let read_only = tool.annotations.as_ref().and_then(|a| a.read_only_hint);
        assert_eq!(read_only, Some(true), "{} must be read-only", tool.name);
    }
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn answers_layout_questions() {
    let client = connect().await;

    let layouts = call(&client, "list_layouts", json!({})).await.unwrap();
    let layout = &layouts["layouts"][0];
    assert_eq!(layout["name"], "gdstk_inverter");
    assert_eq!(layout["top_cell"], "TOP");
    // 9 placements of INV, each with a polygon, a wire and a label.
    assert_eq!(layout["shapes"], 18);
    assert_eq!(layout["labels"], 9);

    let cell = call(
        &client,
        "describe_cell",
        json!({"layout": "gdstk_inverter", "cell": "TOP"}),
    )
    .await
    .unwrap();
    // One single placement plus a 4x2 array of INV.
    assert_eq!(cell["uses"], json!([{"cell": "INV", "copies": 9}]));

    let hits = call(
        &client,
        "query_region",
        json!({"layout": "gdstk_inverter", "x0": 1.5, "y0": 4.0, "x1": 1.5, "y1": 4.0, "layers": ["66/20"]}),
    )
    .await
    .unwrap();
    assert_eq!(hits["total"], 1);
    assert_eq!(hits["complete"], true);
    assert_eq!(hits["shapes"][0]["instance_path"], "TOP/INV#e1[3,1]");
    assert_eq!(hits["shapes"][0]["bbox"], json!([1.38, 2.72, 1.84, 5.44]));

    let labels = call(
        &client,
        "find_labels",
        json!({"layout": "gdstk_inverter", "text": "y", "limit": 2}),
    )
    .await
    .unwrap();
    assert_eq!(labels["total"], 9);
    assert_eq!(labels["shapes"].as_array().unwrap().len(), 2);
    assert_eq!(labels["shapes"][0]["text"], "Y");

    let exact = call(
        &client,
        "find_labels",
        json!({"layout": "gdstk_inverter", "text": "y", "exact": true}),
    )
    .await
    .unwrap();
    assert_eq!(exact["total"], 0, "exact match is case-sensitive");

    client.cancel().await.unwrap();
}

#[tokio::test]
async fn rejects_bad_requests_without_crashing() {
    let client = connect().await;

    // Agents cannot point the server at other files: only loaded names work.
    let err = call(&client, "list_cells", json!({"layout": "/etc/passwd"}))
        .await
        .unwrap_err();
    assert!(err.contains("unknown layout"), "{err}");

    let err = call(
        &client,
        "query_region",
        json!({"layout": "gdstk_inverter", "x0": 0, "y0": 0, "x1": 1, "y1": 1, "layers": ["metal1"]}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("invalid layer"), "{err}");

    // Results are capped even if the agent asks for more.
    let hits = call(
        &client,
        "query_region",
        json!({"layout": "gdstk_inverter", "x0": -1e9, "y0": -1e9, "x1": 1e9, "y1": 1e9, "limit": 1_000_000}),
    )
    .await
    .unwrap();
    assert_eq!(hits["total"], 27);

    // The server still answers after errors.
    assert!(call(&client, "list_layouts", json!({})).await.is_ok());
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn answers_netlist_questions() {
    let client = connect().await;

    let summary = call(&client, "netlist_summary", json!({})).await.unwrap();
    assert_eq!(summary["top"], "counter");
    assert_eq!(summary["instances"], 4);
    assert_eq!(summary["total_ports"], 4);
    assert_eq!(
        summary["cell_usage"][0],
        json!({"cell": "sky130_fd_sc_hd__dfrtp_1", "count": 2})
    );

    let net = call(&client, "describe_net", json!({"net": "q[0]"}))
        .await
        .unwrap();
    assert_eq!(net["top_port"], "output");
    assert_eq!(net["pin_count"], 3);
    assert_eq!(
        net["drivers"],
        json!([{"instance": "q_reg_0_", "cell": "sky130_fd_sc_hd__dfrtp_1", "pin": "Q", "direction": "output"}])
    );

    let inst = call(&client, "describe_instance", json!({"instance": "_2_"}))
        .await
        .unwrap();
    assert_eq!(inst["cell"], "sky130_fd_sc_hd__xor2_1");
    assert_eq!(
        inst["pins"][2],
        json!({"pin": "X", "direction": "output", "net": "n2", "net_pins": 2})
    );

    let nets = call(&client, "find_nets", json!({"pattern": "Q["}))
        .await
        .unwrap();
    assert_eq!(nets["total"], 2);
    let busiest = call(
        &client,
        "find_nets",
        json!({"pattern": "", "most_pins_first": true}),
    )
    .await
    .unwrap();
    let pins = busiest["nets"].as_array().unwrap().iter();
    let pins: Vec<u64> = pins.map(|n| n["pins"].as_u64().unwrap()).collect();
    assert!(pins.is_sorted_by(|a, b| a >= b), "{pins:?}");
    assert!(pins[0] > *pins.last().unwrap());
    let flops = call(&client, "find_instances", json!({"pattern": "dfrtp"}))
        .await
        .unwrap();
    assert_eq!(flops["total"], 2);

    let trace = call(
        &client,
        "trace_connection",
        json!({"from": "_1_", "to": "q_reg_1_", "max_fanout": 2}),
    )
    .await
    .unwrap();
    assert_eq!(trace["connected"], true);
    assert_eq!(trace["hops"].as_array().unwrap().len(), 2);
    assert_eq!(trace["hops"][1]["instance"], "q_reg_1_");

    let err = call(&client, "describe_net", json!({"net": "nope"}))
        .await
        .unwrap_err();
    assert!(err.contains("find_nets"), "{err}");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn serves_oasis_layouts() {
    let oasis = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../construkt-oasis/tests/fixtures/features_klayout.oas"
    ));
    let server = construkt_mcp::load(&[oasis], &construkt_mcp::Options::default()).unwrap();
    let client = serve(server).await;

    let layouts = call(&client, "list_layouts", json!({})).await.unwrap();
    let layout = &layouts["layouts"][0];
    assert_eq!(layout["name"], "features_klayout");
    // The answer key from gdstk: 144 flattened entries, 32 of them labels.
    assert_eq!(layout["shapes"], 112);
    assert_eq!(layout["labels"], 32);

    let hits = call(
        &client,
        "query_region",
        json!({"layout": "features_klayout", "x0": 0.5, "y0": 0.25, "x1": 0.5, "y1": 0.25, "layers": ["1/0"]}),
    )
    .await
    .unwrap();
    assert_eq!(hits["total"], 1);
    assert_eq!(hits["shapes"][0]["bbox"], json!([0.0, 0.0, 1.0, 0.5]));
    client.cancel().await.unwrap();
}

/// A layout of the counter fixture: its four cells as squares, and pin
/// labels on the top cell, one of which ("VDD") is not a net.
fn counter_layout() -> PathBuf {
    use construkt_core::{Layer, Point};
    use construkt_gds::{Boundary, Cell, Element, Library, Reference, Text, Transform, Units};
    let layer = Layer {
        layer: 68,
        datatype: 20,
    };
    let label = Layer {
        layer: 68,
        datatype: 5,
    };
    let mut library = Library::new("counter", Units::default());
    let mut top = Cell::new("counter");
    for (i, cell) in ["dfrtp_1", "dfrtp_1", "inv_1", "xor2_1"].iter().enumerate() {
        top.elements.push(Element::Ref(Reference {
            cell: format!("sky130_fd_sc_hd__{cell}"),
            origin: Point::new(i64::try_from(i).unwrap() * 1000, 0),
            transform: Transform::IDENTITY,
        }));
    }
    for (i, text) in ["clk", "rst_n", "q[0]", "q[1]", "VDD"].iter().enumerate() {
        top.elements.push(Element::Text(Text {
            layer: label,
            position: Point::new(i64::try_from(i).unwrap() * 100, -50),
            text: (*text).to_owned(),
            transform: Transform::IDENTITY,
        }));
    }
    for cell in ["dfrtp_1", "inv_1", "xor2_1"] {
        let mut c = Cell::new(format!("sky130_fd_sc_hd__{cell}"));
        c.elements.push(Element::Boundary(Boundary {
            layer,
            points: vec![
                Point::new(0, 0),
                Point::new(500, 0),
                Point::new(500, 500),
                Point::new(0, 500),
            ],
        }));
        library.cells.push(c);
    }
    library.cells.push(top);
    let path = std::env::temp_dir().join(format!("construkt_counter_{}.gds", std::process::id()));
    construkt_gds::write_file(&library, &path).unwrap();
    path
}

#[tokio::test]
async fn compares_layout_with_netlist() {
    let layout = counter_layout();
    let mut files = vec![layout.clone()];
    files.extend(netlist_fixtures());
    let server = construkt_mcp::load(&files, &construkt_mcp::Options::default()).unwrap();
    std::fs::remove_file(&layout).unwrap();
    let client = serve(server).await;
    let name = layout.file_stem().unwrap().to_string_lossy().into_owned();

    let report = call(&client, "compare_layout_netlist", json!({"layout": name}))
        .await
        .unwrap();
    assert_eq!(report["netlist_cell_types"], 3);
    assert_eq!(report["agreeing"], 3);
    assert_eq!(report["top_labels"], 5);
    assert_eq!(report["labels_naming_nets"], 4);
    assert_eq!(report["unmatched_label_examples"], json!(["VDD"]));

    let found = call(
        &client,
        "locate_net",
        json!({"layout": name, "net": "q[1]"}),
    )
    .await
    .unwrap();
    assert_eq!(found["scope"], "top cell");
    assert_eq!(found["total"], 1);
    assert_eq!(found["complete"], true);
    assert_eq!(found["labels"][0]["bbox"], json!([0.3, -0.05, 0.3, -0.05]));

    let err = call(
        &client,
        "locate_net",
        json!({"layout": name, "net": "nope"}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("no net named"), "{err}");
    client.cancel().await.unwrap();
}

/// The counter's wire `q[0]` drawn in metal: from the flip-flop's Q pin on
/// li1, through met1, to the pins of the two gates it feeds. `test` keeps
/// the files of tests that run at the same time apart.
fn wired_layout(test: &str) -> PathBuf {
    use construkt_core::{Layer, Point};
    use construkt_gds::{Boundary, Cell, Element, Library, Reference, Text, Transform, Units};
    let rect = |layer, datatype, x0, y0, x1, y1| {
        Element::Boundary(Boundary {
            layer: Layer { layer, datatype },
            points: [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                .map(|(x, y)| Point::new(x, y))
                .to_vec(),
        })
    };
    let label = |layer, text: &str, x, y| {
        Element::Text(Text {
            layer: Layer { layer, datatype: 5 },
            position: Point::new(x, y),
            text: text.to_owned(),
            transform: Transform::IDENTITY,
        })
    };
    let mut library = Library::new("wired", Units::default());
    let mut top = Cell::new("wired");
    top.elements.push(rect(68, 20, 0, 40, 2100, 60));
    top.elements.push(label(68, "q[0]", 1500, 50));
    for (i, (cell, pin)) in [("dfrtp_1", "Q"), ("inv_1", "A"), ("xor2_1", "A")]
        .into_iter()
        .enumerate()
    {
        let x = i64::try_from(i).unwrap() * 1000;
        let mut c = Cell::new(format!("sky130_fd_sc_hd__{cell}"));
        c.elements.push(rect(67, 20, 0, 0, 100, 100));
        c.elements.push(label(67, pin, 50, 50));
        top.elements.push(Element::Ref(Reference {
            cell: c.name.clone(),
            origin: Point::new(x, 0),
            transform: Transform::IDENTITY,
        }));
        top.elements.push(rect(67, 44, x + 45, 45, x + 55, 55));
        library.cells.push(c);
    }
    library.cells.push(top);
    let path = std::env::temp_dir().join(format!("construkt_{test}_{}.gds", std::process::id()));
    construkt_gds::write_file(&library, &path).unwrap();
    path
}

#[tokio::test]
async fn follows_a_net_through_metal() {
    let layout = wired_layout("trace");
    let mut files = vec![layout.clone()];
    files.extend(netlist_fixtures());
    let with_stack = |stack: &str| construkt_mcp::Options {
        stack: Some(stack.to_owned()),
        ..construkt_mcp::Options::default()
    };
    let server = construkt_mcp::load(&files, &with_stack("sky130")).unwrap();
    let plain = construkt_mcp::load(&files[..1], &construkt_mcp::Options::default()).unwrap();
    let bad = construkt_mcp::load(&files, &with_stack("no-such-stack")).unwrap_err();
    assert!(bad.to_string().contains("sky130"), "{bad}");
    std::fs::remove_file(&layout).unwrap();
    let name = layout.file_stem().unwrap().to_string_lossy().into_owned();

    let client = serve(server).await;
    let found = call(
        &client,
        "trace_metal",
        json!({"layout": name, "net": "q[0]"}),
    )
    .await
    .unwrap();
    assert_eq!(found["complete"], true);
    assert_eq!(found["total_shapes"], 7);
    assert_eq!(found["per_layer"][0], json!({"name": "li1", "shapes": 3}));
    assert_eq!(found["bounds"], json!([0.0, 0.0, 2.1, 0.1]));
    assert_eq!(found["total_pins"], 3);
    assert_eq!(found["netlist_check"]["agrees"], true, "{found}");
    assert_eq!(found["netlist_check"]["matched"], 3);

    // The same metal, from a point on it.
    let by_point = call(
        &client,
        "trace_metal",
        json!({"layout": name, "x": 1.05, "y": 0.05, "layer": "67/20", "limit": 1}),
    )
    .await
    .unwrap();
    assert_eq!(by_point["total_shapes"], 7);
    assert_eq!(by_point["shapes"].as_array().unwrap().len(), 1);
    assert_eq!(by_point["names"], json!(["q[0]"]));

    for (args, reason) in [
        (json!({"layout": name, "net": "q[1]"}), "no label"),
        (json!({"layout": name, "net": "nope"}), "find_nets"),
        (json!({"layout": name}), "either net"),
        (
            json!({"layout": name, "x": 9, "y": 9, "layer": "68/20"}),
            "no shape",
        ),
        (
            json!({"layout": name, "x": 0, "y": 0, "layer": "1/0"}),
            "not a metal",
        ),
        // Agents cannot make the server open a file.
        (
            json!({"layout": name, "net": "q[0]", "stack": "/etc/passwd"}),
            "no built-in layer stack",
        ),
    ] {
        let err = call(&client, "trace_metal", args).await.unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    client.cancel().await.unwrap();

    // Without a stack or netlist, the agent names the process itself.
    let client = serve(plain).await;
    let mut args = json!({"layout": name, "net": "q[0]"});
    let err = call(&client, "trace_metal", args.clone())
        .await
        .unwrap_err();
    assert!(err.contains("sky130"), "{err}");
    args["stack"] = json!("sky130");
    let found = call(&client, "trace_metal", args).await.unwrap();
    assert_eq!(found["total_pins"], 3);
    assert_eq!(found.get("netlist_check"), None);
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn searches_by_likeness_location_and_wiring() {
    let layout = wired_layout("search");
    let mut files = vec![layout.clone()];
    files.extend(netlist_fixtures());
    let options = construkt_mcp::Options {
        stack: Some("sky130".to_owned()),
        ..construkt_mcp::Options::default()
    };
    let server = construkt_mcp::load(&files, &options).unwrap();
    let plain = construkt_mcp::load(&files[..1], &construkt_mcp::Options::default()).unwrap();
    std::fs::remove_file(&layout).unwrap();
    let name = layout.file_stem().unwrap().to_string_lossy().into_owned();

    let client = serve(server).await;
    let found = call(
        &client,
        "search_design",
        json!({"layout": name, "name": "inv 1", "net": "q[0]", "region": [0.5, 0, 3, 1]}),
    )
    .await
    .unwrap();
    assert_eq!(found["cells"][0]["cell"], "sky130_fd_sc_hd__inv_1");
    assert_eq!(found["cells"][0]["netlist_instance"], "_1_");
    assert_eq!(found["cells"][0]["bbox"], json!([1.0, 0.0, 1.1, 0.1]));
    assert_eq!(found["cells"][0]["pins_on_net"], json!(["A"]));
    for (args, reason) in [
        (json!({"layout": name}), "at least one condition"),
        (
            json!({"layout": name, "like_cell": "a", "name": "b"}),
            "only one of",
        ),
        (json!({"layout": name, "net": "nope"}), "fuzzy_find"),
    ] {
        let err = call(&client, "search_design", args).await.unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    client.cancel().await.unwrap();

    // A layout alone can still be searched, but not by net.
    let client = serve(plain).await;
    let found = call(
        &client,
        "search_design",
        json!({"layout": name, "name": "xor2"}),
    )
    .await
    .unwrap();
    assert_eq!(found["total"], 1);
    assert_eq!(found["cells"][0].get("netlist_instance"), None);
    let err = call(
        &client,
        "search_design",
        json!({"layout": name, "net": "q[0]"}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("sky130"), "{err}");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn gathers_facts_with_sources() {
    let layout = wired_layout("facts");
    let mut files = vec![layout.clone()];
    files.extend(netlist_fixtures());
    let options = construkt_mcp::Options {
        stack: Some("sky130".to_owned()),
        ..construkt_mcp::Options::default()
    };
    let server = construkt_mcp::load(&files, &options).unwrap();
    let netlist_only =
        construkt_mcp::load(&netlist_fixtures(), &construkt_mcp::Options::default()).unwrap();
    std::fs::remove_file(&layout).unwrap();
    let file = layout.file_name().unwrap().to_string_lossy().into_owned();

    let client = serve(server).await;
    // The only layout does not have to be named.
    let found = call(
        &client,
        "gather_facts",
        json!({"at": [0.5, 0.05], "layers": ["68/20"]}),
    )
    .await
    .unwrap();
    assert_eq!(found["total"], 1);
    let fact = &found["facts"][0];
    assert_eq!(fact["fact"], "a polygon on met1 is here, part of net q[0]");
    assert_eq!(
        fact["source"],
        json!({
            "file": file,
            "cell": "wired",
            "instance_path": "wired",
            "layer": "68/20",
            "bbox": [0.0, 0.04, 2.1, 0.06],
            "net": "q[0]",
        })
    );
    let cite = fact["cite"].as_str().unwrap();
    assert!(
        cite.starts_with(&file) && cite.ends_with("net q[0]"),
        "{cite}"
    );

    let found = call(&client, "gather_facts", json!({"instance": "_1_"}))
        .await
        .unwrap();
    // The cited line really holds the instance.
    let source = &found["facts"][0]["source"];
    let text = std::fs::read_to_string(&netlist_fixtures()[0]).unwrap();
    let line = usize::try_from(source["line"].as_u64().unwrap()).unwrap();
    assert_eq!(source["file"], "counter.v");
    assert!(text.lines().nth(line - 1).unwrap().contains(" _1_ "));

    for (args, reason) in [
        (json!({}), "exactly one subject"),
        (json!({"net": "clk", "cell": "x"}), "exactly one subject"),
        (json!({"from": "_1_"}), "go together"),
        (json!({"at": [0, 0], "region": [0, 0, 1, 1]}), "not both"),
        (json!({"at": [0, 0], "layers": ["met1"]}), "invalid layer"),
        (json!({"net": "nope"}), "fuzzy_find"),
        (json!({"net": "clk", "layout": "nope"}), "unknown layout"),
        (json!({"net": "clk", "stack": "/etc/passwd"}), "no built-in"),
    ] {
        let err = call(&client, "gather_facts", args).await.unwrap_err();
        assert!(err.contains(reason), "{err}");
    }
    client.cancel().await.unwrap();

    let client = serve(netlist_only).await;
    let found = call(
        &client,
        "gather_facts",
        json!({"from": "_1_", "to": "q_reg_1_"}),
    )
    .await
    .unwrap();
    assert!(found["total"].as_u64().unwrap() >= 2, "{found}");
    let err = call(&client, "gather_facts", json!({"at": [0, 0]}))
        .await
        .unwrap_err();
    assert!(err.contains("no layout is loaded"), "{err}");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn netlist_tools_explain_when_no_netlist_is_loaded() {
    let server = construkt_mcp::load(&[fixture()], &construkt_mcp::Options::default()).unwrap();
    let client = serve(server).await;
    let err = call(&client, "netlist_summary", json!({}))
        .await
        .unwrap_err();
    assert!(err.contains("no netlist is loaded"), "{err}");
    client.cancel().await.unwrap();
}

#[tokio::test]
async fn finds_look_alikes_and_fuzzy_names() {
    let client = connect().await;

    let cells = call(
        &client,
        "similar_cells",
        json!({"layout": "gdstk_inverter", "cell": "INV"}),
    )
    .await
    .unwrap();
    assert_eq!(cells["compared_on"], json!(["layers", "shapes", "pins"]));
    // TOP is made of nothing but INV copies, so it has the same layer mix.
    assert_eq!(cells["matches"][0]["name"], "TOP");
    assert_eq!(
        cells["matches"][0]["aspects"][0],
        json!({"aspect": "layers", "score": 1.0})
    );

    let twins = call(
        &client,
        "similar_instances",
        json!({"instance": "q_reg_0_"}),
    )
    .await
    .unwrap();
    assert_eq!(twins["matches"][0]["name"], "q_reg_1_");
    assert_eq!(twins["matches"][0]["cell"], "sky130_fd_sc_hd__dfrtp_1");

    let found = call(&client, "fuzzy_find", json!({"text": "qreg 1"}))
        .await
        .unwrap();
    assert_eq!(found["matches"][0]["name"], "q_reg_1_");
    assert_eq!(found["matches"][0]["kind"], "instance");

    let modules = call(&client, "similar_modules", json!({"module": "counter"}))
        .await
        .unwrap();
    assert_eq!(
        modules["matches"],
        json!([]),
        "the only module with contents"
    );
    let err = call(&client, "similar_modules", json!({"module": "nope"}))
        .await
        .unwrap_err();
    assert!(err.contains("fuzzy_find"), "{err}");
    client.cancel().await.unwrap();
}

#[test]
fn documents_need_a_text_model() {
    let dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"));
    let files = [dir.join("counter.v"), dir.join("notes.md")];
    let err = construkt_mcp::load(&files, &construkt_mcp::Options::default()).unwrap_err();
    assert!(err.to_string().contains("--text-model"), "{err}");
}

#[cfg(not(feature = "text-model"))]
#[test]
fn text_model_needs_the_feature() {
    let options = construkt_mcp::Options {
        text_model: Some(construkt_mcp::TextModelPaths {
            model_dir: "model".into(),
            onnxruntime: "libonnxruntime.so".into(),
        }),
        ..construkt_mcp::Options::default()
    };
    let err = construkt_mcp::load(&netlist_fixtures(), &options).unwrap_err();
    assert!(err.to_string().contains("--features text-model"), "{err}");
}

/// Runs only with the `text-model` feature and a local model:
/// `CONSTRUKT_TEXT_MODEL=DIR CONSTRUKT_ONNXRUNTIME=FILE cargo test -p construkt-mcp --features text-model`.
#[cfg(feature = "text-model")]
#[tokio::test]
async fn searches_by_meaning() {
    let (Some(model_dir), Some(onnxruntime)) = (
        std::env::var_os("CONSTRUKT_TEXT_MODEL"),
        std::env::var_os("CONSTRUKT_ONNXRUNTIME"),
    ) else {
        eprintln!("skipped: set CONSTRUKT_TEXT_MODEL and CONSTRUKT_ONNXRUNTIME to run");
        return;
    };
    let mut files = vec![fixture()];
    files.extend(netlist_fixtures());
    files.push(PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/notes.md"
    )));
    let options = construkt_mcp::Options {
        text_model: Some(construkt_mcp::TextModelPaths {
            model_dir: model_dir.into(),
            onnxruntime: onnxruntime.into(),
        }),
        ..construkt_mcp::Options::default()
    };
    let client = serve(construkt_mcp::load(&files, &options).unwrap()).await;
    let tools = client.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "search_by_meaning"));

    let found = call(
        &client,
        "search_by_meaning",
        json!({"text": "what happens when the reset pin goes low", "kind": "document", "limit": 1}),
    )
    .await
    .unwrap();
    let top = &found["matches"][0];
    assert_eq!(top["name"], "notes.md");
    assert_eq!(top["line"], 5, "{found}");
    client.cancel().await.unwrap();
}
