//! Streamable HTTP MCP transport integration tests.

use std::sync::Arc;

use opensecond_memory::mcp::McpServer;
use opensecond_memory::space::AccessPolicy;
use opensecond_memory::store::MemoryEngine;
use opensecond_memory::transport::http::{HealthInfo, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn streamable_http_auth_health_and_mcp_roundtrip() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let policy = AccessPolicy::from_flags(&["personal".to_owned()], false).unwrap();
    let engine = MemoryEngine::open_in_memory(policy, None).unwrap();
    let server = McpServer::new(engine);
    let health = HealthInfo::from_server(&server);
    let router = build_router(
        Arc::new(Mutex::new(server)),
        Some("secret-token".to_owned()),
        health,
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    // Health check requires no auth.
    let h = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(h.status(), 200);
    let h_json: Value = h.json().await.unwrap();
    assert_eq!(h_json["status"], "ok");
    assert_eq!(h_json["service"], "opensecond-memory");

    // Missing or invalid auth fails with 401.
    let no_auth = client
        .post(format!("{base}/mcp"))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_auth.status(), 401);

    let bad_auth = client
        .post(format!("{base}/mcp"))
        .bearer_auth("wrong-token")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_auth.status(), 401);

    // Initialize succeeds and returns Mcp-Session-Id.
    let init = client
        .post(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init.status(), 200);
    let session_id = init
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let init_json: Value = init.json().await.unwrap();
    assert_eq!(
        init_json["result"]["serverInfo"]["name"],
        "opensecond-memory"
    );

    // Notification returns 202 Accepted.
    let notif = client
        .post(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .header("mcp-session-id", &session_id)
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif.status(), 202);

    // Remember -> Recall -> Profile over HTTP.
    let rem = client
        .post(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .header("mcp-session-id", &session_id)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "title": "Build System",
                    "value": "uses Cargo workspace edition 2024"
                }
            }
        }))
        .send()
        .await
        .unwrap();
    let rem_json: Value = rem.json().await.unwrap();
    assert_eq!(rem_json["result"]["isError"], false);

    let recall_resp = client
        .post(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .header("mcp-session-id", &session_id)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "memory_recall",
                "arguments": { "query": "Cargo edition" }
            }
        }))
        .send()
        .await
        .unwrap();
    let recall_json: Value = recall_resp.json().await.unwrap();
    assert!(
        recall_json["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("2024")
    );

    // Forbidden space refused over HTTP.
    let denied = client
        .post(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "memory_profile",
                "arguments": { "space": "client:other" }
            }
        }))
        .send()
        .await
        .unwrap();
    let denied_json: Value = denied.json().await.unwrap();
    assert_eq!(denied_json["result"]["isError"], true);

    // GET /mcp returns 405, DELETE /mcp returns 204.
    let get_resp = client
        .get(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .send()
        .await
        .unwrap();
    assert_eq!(get_resp.status(), 405);

    let del_resp = client
        .delete(format!("{base}/mcp"))
        .bearer_auth("secret-token")
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), 204);

    handle.abort();
}
