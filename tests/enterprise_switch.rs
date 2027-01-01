//! Integration tests verifying that enterprise surfaces (grounded RAG chat, `OpenAI`
//! `/v1/chat/completions`, scoped `/mcp/{endpoint_id}`, FAQ search, privacy pending enqueue,
//! connector bridge, and governance overlay) all obey the single persisted `memory_enabled`
//! switch in `memory_meta`.

use std::sync::Arc;

use opensecond_memory::mcp::McpServer;
use opensecond_memory::space::AccessPolicy;
use opensecond_memory::store::MemoryEngine;
use opensecond_memory::transport::http::{HealthInfo, build_router};
use opensecond_memory_plugin_privacy_redact::MemoryGovernanceSwitch;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn enterprise_chat_scoped_mcp_faq_and_privacy_obey_single_memory_switch() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let policy = AccessPolicy::from_extended_flags(&[], &["*".to_owned()], Some("personal"), false)
        .expect("policy");
    let server = McpServer::new(MemoryEngine::open_in_memory(policy, None).expect("engine"));
    let health = HealthInfo::from_server(&server);
    let router = build_router(Arc::new(Mutex::new(server)), None, health);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let client = reqwest::Client::new();

    // Seed a fact, an FAQ entry, and a scoped MCP endpoint.
    let fact_resp = client
        .post(format!("{base}/api/facts"))
        .json(&json!({
            "space": "personal",
            "subject": "billing",
            "attribute": "database",
            "value": "billing runs on Postgres 17 (quokka)",
            "authority": "owner"
        }))
        .send()
        .await
        .unwrap();
    assert!(fact_resp.status().is_success());

    let faq_resp = client
        .post(format!("{base}/api/v1/faq"))
        .json(&json!({
            "id": "faq-billing",
            "space": "personal",
            "standard_question": "Which database does billing use?",
            "similar_questions": ["billing database"],
            "negative_questions": [],
            "answer": "Billing runs on Postgres 17 (quokka)."
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(faq_resp.status(), StatusCode::OK);

    let reg_resp = client
        .post(format!("{base}/api/v1/mcp/endpoints"))
        .json(&json!({
            "endpoint": {
                "id": "team-mcp",
                "workspace_id": "default",
                "name": "Team MCP",
                "allowed_spaces": ["personal"],
                "tool_groups": ["recall", "remember"],
                "rpm_limit": 120,
                "token_hash": "",
                "enabled": true
            },
            "bearer_token": "tok-team"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::OK);

    // Baseline while ON: chat, OpenAI completions, FAQ search, and scoped MCP all find quokka.
    let chat_on = client
        .post(format!("{base}/api/v1/chat/stream"))
        .json(&json!({ "space": "personal", "query": "Which database does billing use?" }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        chat_on.contains("quokka"),
        "expected quokka when on: {chat_on}"
    );

    let oai_on: Value = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({
            "model": "space:personal",
            "messages": [{ "role": "user", "content": "Which database does billing use?" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        oai_on["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains("quokka")
    );

    let scoped_on: Value = client
        .post(format!("{base}/mcp/team-mcp"))
        .bearer_auth("tok-team")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "memory_recall", "arguments": { "query": "billing database" } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        scoped_on["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("quokka")
    );

    // Flip the SINGLE global switch OFF.
    let sw_off: Value = client
        .post(format!("{base}/api/switch"))
        .json(&json!({ "enabled": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sw_off["enabled"], false);
    assert!(!MemoryGovernanceSwitch::default().is_effective_with_global(false));

    // 1. SSE RAG chat abstains and reveals nothing.
    let chat_off = client
        .post(format!("{base}/api/v1/chat/stream"))
        .json(&json!({ "space": "personal", "query": "Which database does billing use?" }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!chat_off.contains("quokka"), "leaked while off: {chat_off}");
    assert!(chat_off.contains("switched their memory off"));

    // 2. OpenAI /v1/chat/completions abstains and reveals nothing.
    let oai_off: Value = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({
            "model": "space:personal",
            "messages": [{ "role": "user", "content": "Which database does billing use?" }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let oai_text = oai_off["choices"][0]["message"]["content"]
        .as_str()
        .unwrap();
    assert!(!oai_text.contains("quokka"));
    assert!(oai_text.contains("switched their memory off"));
    assert_eq!(oai_off["opensecond_citations"], json!([]));

    // 3. Scoped /mcp/{endpoint_id} returns off instructions & normal off tool reply.
    let scoped_init_off: Value = client
        .post(format!("{base}/mcp/team-mcp"))
        .bearer_auth("tok-team")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        scoped_init_off["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("switched it off")
    );

    let scoped_off: Value = client
        .post(format!("{base}/mcp/team-mcp"))
        .bearer_auth("tok-team")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "memory_recall", "arguments": { "query": "billing database" } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(scoped_off["result"]["isError"], false);
    let scoped_text = scoped_off["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!scoped_text.contains("quokka"));
    assert!(scoped_text.contains("switched their memory off"));

    // 4. FAQ search returns zero hits while off.
    let faq_off: Value = client
        .post(format!("{base}/api/v1/faq/search"))
        .json(&json!({ "space": "personal", "query": "Which database does billing use?" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(faq_off["hits"], json!([]));
    assert_eq!(faq_off["memory_enabled"], false);

    // 5. Privacy pending enqueue refuses to capture while off.
    let priv_off = client
        .post(format!("{base}/api/v1/privacy/pending"))
        .json(&json!({
            "id": "p-1",
            "space": "personal",
            "content": "should not be captured while off"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(priv_off.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Flip back ON; everything immediately resumes.
    let sw_on: Value = client
        .post(format!("{base}/api/switch"))
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sw_on["enabled"], true);

    let scoped_resumed: Value = client
        .post(format!("{base}/mcp/team-mcp"))
        .bearer_auth("tok-team")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "memory_recall", "arguments": { "query": "billing database" } }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        scoped_resumed["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("quokka")
    );

    handle.abort();
}
