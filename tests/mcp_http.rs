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

    // Embedded standalone Web UI (GET /) + authenticated JSON API roundtrip.
    let ui_html = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(ui_html.status(), 200);
    let html_body = ui_html.text().await.unwrap();
    assert!(html_body.contains("OpenSecond Memory Studio"));

    // /api/* enforces the exact same Bearer token check as /mcp.
    let unauth_api = client
        .get(format!("{base}/api/overview"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_api.status(), 401);

    let ov: Value = client
        .get(format!("{base}/api/overview"))
        .bearer_auth("secret-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov["totals"]["active_facts"], 1);

    // Create a second fact via UI API, pin it, link it in the graph, recall, toggle module mode, and forget.
    let created: Value = client
        .post(format!("{base}/api/facts"))
        .bearer_auth("secret-token")
        .json(&json!({
            "space": "personal",
            "title": "UI Graph Target",
            "value": "Standalone Memory Studio renders an interactive knowledge graph",
            "category": "architecture",
            "pinned": false
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let fact_id = created["fact"]["id"].as_str().unwrap().to_owned();

    let pinned: Value = client
        .post(format!("{base}/api/facts/pin"))
        .bearer_auth("secret-token")
        .json(&json!({ "space": "personal", "fact_id": fact_id, "pinned": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pinned["pinned"], true);

    let graph: Value = client
        .get(format!("{base}/api/graph?space=personal"))
        .bearer_auth("secret-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(graph["nodes"].as_array().unwrap().len() >= 2);

    let ui_recall: Value = client
        .post(format!("{base}/api/recall"))
        .bearer_auth("secret-token")
        .json(&json!({ "space": "personal", "query": "interactive knowledge graph" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ui_recall["elapsed_ms"].as_f64().is_some());
    assert!(
        ui_recall["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["fact"]["id"] == fact_id)
    );

    let mod_toggle: Value = client
        .post(format!("{base}/api/modules/mode"))
        .bearer_auth("secret-token")
        .json(&json!({ "module_id": "concept_graph", "mode": "shadow" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mod_toggle["mode"], "shadow");

    let forgotten: Value = client
        .post(format!("{base}/api/forget"))
        .bearer_auth("secret-token")
        .json(&json!({ "space": "personal", "fact_id": fact_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(forgotten["fact_id"], fact_id);

    let setup_resp: Value = client
        .get(format!("{base}/api/setup"))
        .bearer_auth("secret-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(setup_resp["clients"].as_array().unwrap().len(), 6);

    handle.abort();
}

#[tokio::test]
async fn http_enforces_origin_host_and_cors_allowlist() {
    use opensecond_memory::transport::http::{HttpSecurityConfig, build_router_with_security};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cors.db");
    let engine = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();
    let server = McpServer::new(engine);
    let health = HealthInfo::from_server(&server);
    let security = HttpSecurityConfig {
        allow_origins: vec!["https://app.example.com".to_owned()],
        allow_hosts: vec!["memory.example.internal".to_owned()],
    };
    let app = build_router_with_security(Arc::new(Mutex::new(server)), None, health, security);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    // 1. Foreign Origin is rejected with 403.
    let evil = client
        .post(format!("{base}/mcp"))
        .header("Origin", "https://evil.invalid")
        .header("Content-Type", "application/json")
        .body(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(evil.status(), reqwest::StatusCode::FORBIDDEN);

    // 2. Allow-listed Origin succeeds on CORS preflight (OPTIONS) and GET /health.
    let preflight = client
        .request(reqwest::Method::OPTIONS, format!("{base}/api/overview"))
        .header("Origin", "https://app.example.com")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .unwrap()
            .to_str()
            .unwrap(),
        "https://app.example.com"
    );

    let allowed = client
        .get(format!("{base}/health"))
        .header("Origin", "https://app.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), reqwest::StatusCode::OK);
    assert_eq!(
        allowed
            .headers()
            .get("access-control-allow-origin")
            .unwrap()
            .to_str()
            .unwrap(),
        "https://app.example.com"
    );

    // 3. Browser POST with non-JSON Content-Type is rejected with 415.
    let bad_ct = client
        .post(format!("{base}/mcp"))
        .header("Origin", "https://app.example.com")
        .header("Content-Type", "text/plain")
        .body(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_ct.status(), reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // 4. Unknown Host header is rejected with 403, while allow-listed Host is accepted.
    let bad_host = client
        .get(format!("{base}/health"))
        .header("Host", "rebind.evil.invalid:8742")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), reqwest::StatusCode::FORBIDDEN);

    let ok_host = client
        .get(format!("{base}/health"))
        .header("Host", "memory.example.internal:8742")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_host.status(), reqwest::StatusCode::OK);

    handle.abort();
}
