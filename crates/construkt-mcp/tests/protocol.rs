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

type Client = rmcp::service::RunningService<rmcp::RoleClient, TestClient>;

async fn connect() -> Client {
    let server = construkt_mcp::load_layouts(&[fixture()], None).unwrap();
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
            "describe_cell",
            "find_labels",
            "list_cells",
            "list_layouts",
            "query_region"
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
