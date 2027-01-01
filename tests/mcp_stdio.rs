//! Stdio MCP JSON-RPC 2.0 integration tests.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_opensecond-memory");

fn send_recv(
    stdin: &mut impl Write,
    stdout: &mut BufReader<impl std::io::Read>,
    msg: &Value,
) -> Value {
    let line = serde_json::to_string(msg).unwrap();
    writeln!(stdin, "{line}").unwrap();
    stdin.flush().unwrap();
    let mut out = String::new();
    let n = stdout.read_line(&mut out).unwrap();
    assert!(n > 0, "unexpected EOF waiting for response to {line}");
    serde_json::from_str(&out).unwrap()
}

#[test]
#[allow(clippy::too_many_lines)]
fn stdio_mcp_roundtrip_all_tools_resources_and_space_enforcement() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("stdio.db");

    let mut child = Command::new(BIN)
        .args(["mcp", "--db", db.to_str().unwrap(), "--space", "personal"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let init = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        }),
    );
    assert_eq!(init["result"]["serverInfo"]["name"], "opensecond-memory");

    // Notification yields no output.
    writeln!(
        stdin,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .unwrap();
    stdin.flush().unwrap();

    let ping = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    );
    assert!(ping["result"].is_object());

    let tools = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    );
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "memory_profile",
            "memory_remember",
            "memory_recall",
            "memory_forget",
            "memory_graph",
            "memory_lesson",
            "memory_feedback",
            "memory_spaces",
            "memory_ingest",
            "memory_modules",
            "memory_consolidate",
        ]
    );

    let templates = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/templates/list" }),
    );
    assert_eq!(
        templates["result"]["resourceTemplates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let saved = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "title": "Editor",
                    "value": "uses Zed for Rust",
                    "category": "preferences",
                    "pinned": true
                }
            }
        }),
    );
    assert_eq!(saved["result"]["isError"], false);
    let saved_body: Value =
        serde_json::from_str(saved["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let fact_id = saved_body["fact"]["id"].as_str().unwrap().to_owned();

    let recalled = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "memory_recall",
                "arguments": { "query": "Zed Rust" }
            }
        }),
    );
    assert_eq!(recalled["result"]["isError"], false);
    assert!(
        recalled["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Zed")
    );

    let lesson = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "memory_lesson",
                "arguments": { "action": "log", "rule": "Prefer small focused commits" }
            }
        }),
    );
    assert_eq!(lesson["result"]["isError"], false);

    let graph = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "memory_graph",
                "arguments": { "action": "inspect" }
            }
        }),
    );
    assert_eq!(graph["result"]["isError"], false);

    let spaces = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "memory_spaces", "arguments": {} }
        }),
    );
    assert_eq!(spaces["result"]["isError"], false);

    let profile_res = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "resources/read",
            "params": { "uri": "memory://profile/personal" }
        }),
    );
    assert!(
        profile_res["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Zed")
    );

    let lessons_res = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "resources/read",
            "params": { "uri": "memory://lessons/personal" }
        }),
    );
    assert!(
        lessons_res["result"]["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("focused commits")
    );

    // Cross-space access must be refused at the server boundary.
    let cross_tool = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": { "space": "client:secret", "value": "nope" }
            }
        }),
    );
    assert_eq!(cross_tool["result"]["isError"], true);

    let cross_res = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "resources/read",
            "params": { "uri": "memory://profile/client:secret" }
        }),
    );
    assert!(cross_res.get("error").is_some());

    let forgot = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "memory_forget",
                "arguments": { "fact_id": fact_id }
            }
        }),
    );
    assert_eq!(forgot["result"]["isError"], false);

    let shutdown = send_recv(
        &mut stdin,
        &mut stdout,
        &json!({ "jsonrpc": "2.0", "id": 15, "method": "shutdown" }),
    );
    assert!(shutdown["result"].is_object());
    drop(stdin);
    assert!(child.wait().unwrap().success());

    // Reopen in --readonly mode and verify mutations are refused while reads succeed.
    let mut ro = Command::new(BIN)
        .args([
            "mcp",
            "--db",
            db.to_str().unwrap(),
            "--space",
            "personal",
            "--readonly",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ro_in = ro.stdin.take().unwrap();
    let mut ro_out = BufReader::new(ro.stdout.take().unwrap());

    let write_denied = send_recv(
        &mut ro_in,
        &mut ro_out,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "memory_remember", "arguments": { "value": "blocked" } }
        }),
    );
    assert_eq!(write_denied["result"]["isError"], true);

    let read_ok = send_recv(
        &mut ro_in,
        &mut ro_out,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "memory_profile", "arguments": {} }
        }),
    );
    assert_eq!(read_ok["result"]["isError"], false);

    let _ = send_recv(
        &mut ro_in,
        &mut ro_out,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown" }),
    );
    drop(ro_in);
    assert!(ro.wait().unwrap().success());
}
