//! Integration tests of the Studio: the embedded page and the JSON API behind it.

use std::collections::BTreeSet;
use std::sync::Arc;

use opensecond_memory::mcp::McpServer;
use opensecond_memory::setup::SetupOptions;
use opensecond_memory::space::AccessPolicy;
use opensecond_memory::store::MemoryEngine;
use opensecond_memory::transport::http::{
    HealthInfo, HttpSecurityConfig, build_router, build_ui_router,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

/// A running Studio with an empty in-memory database.
struct Studio {
    base: String,
    client: reqwest::Client,
    task: JoinHandle<()>,
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Studio {
    async fn start(readonly: bool, token: Option<&str>) -> Self {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let policy =
            AccessPolicy::from_extended_flags(&[], &["*".to_owned()], Some("home"), readonly)
                .unwrap();
        let server = McpServer::new(MemoryEngine::open_in_memory(policy, None).unwrap());
        let health = HealthInfo::from_server(&server);
        let router = build_router(
            Arc::new(Mutex::new(server)),
            token.map(str::to_owned),
            health,
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            base,
            client: reqwest::Client::new(),
            task,
        }
    }

    async fn open() -> Self {
        Self::start(false, None).await
    }

    async fn fetch(&self, path: &str) -> reqwest::Response {
        self.client
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .unwrap()
    }

    async fn get(&self, path: &str) -> Value {
        let resp = self.fetch(&format!("/api/{path}")).await;
        assert_eq!(resp.status(), StatusCode::OK, "GET {path}");
        resp.json().await.unwrap()
    }

    async fn try_post(&self, path: &str, body: &Value) -> reqwest::Response {
        self.client
            .post(format!("{}/api/{path}", self.base))
            .json(body)
            .send()
            .await
            .unwrap()
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let resp = self.try_post(path, &body).await;
        assert!(resp.status().is_success(), "POST {path} {body}");
        resp.json().await.unwrap()
    }

    /// Calls a tool the way a connected app does.
    async fn tool(&self, name: &str, arguments: Value) -> Value {
        let resp: Value = self
            .client
            .post(format!("{}/mcp", self.base))
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(resp["result"]["isError"], false, "{name}: {resp}");
        resp
    }

    /// Saves a note the way the page does and returns its id.
    async fn note(&self, slot: usize, text: &str) -> String {
        let receipt = self
            .post(
                "facts",
                json!({
                    "space": "home",
                    "attribute": format!("note1798700000000{slot}"),
                    "value": text,
                    "authority": "owner",
                }),
            )
            .await;
        receipt["fact"]["id"].as_str().unwrap().to_owned()
    }

    async fn live(&self) -> Vec<Value> {
        let facts = self.get("facts?status=live&limit=5000").await;
        facts["facts"].as_array().unwrap().clone()
    }
}

fn id_of(receipt: &Value) -> &str {
    receipt["fact"]["id"].as_str().unwrap()
}

#[tokio::test]
async fn the_page_and_its_files_come_out_of_the_binary() {
    let studio = Studio::start(false, Some("secret-token")).await;

    let page = studio.fetch("/").await;
    assert_eq!(page.status(), StatusCode::OK);
    let policy = page.headers()["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("default-src 'none'"));
    assert!(policy.contains("frame-ancestors 'none'"));
    let html = page.text().await.unwrap();

    // The page can be opened without the token, because it holds no memories.
    let mut files = BTreeSet::new();
    for chunk in html.split("/assets/").skip(1) {
        files.insert(chunk.split('"').next().unwrap());
    }
    assert!(files.contains("js/main.js"));
    for file in files {
        let resp = studio.fetch(&format!("/assets/{file}")).await;
        assert_eq!(resp.status(), StatusCode::OK, "{file}");
        assert_eq!(resp.headers()["cache-control"], "no-cache");
        let tag = resp.headers()["etag"].clone();
        let again = studio
            .client
            .get(format!("{}/assets/{file}", studio.base))
            .header("if-none-match", tag)
            .send()
            .await
            .unwrap();
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED, "{file}");
    }

    let script = studio.fetch("/assets/js/main.js").await;
    let mime = script.headers()["content-type"].to_str().unwrap();
    assert!(mime.starts_with("text/javascript"));

    for path in [
        "/assets/js/nothing.js",
        "/assets/",
        "/assets/..%2FCargo.toml",
    ] {
        let resp = studio.fetch(path).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_server_hands_out_its_address() {
    let setup = Studio::open().await.get("setup").await;
    assert_eq!(setup["command"], Value::Null);
    let address = setup["mcp_url"].as_str().unwrap();
    for client in setup["clients"].as_array().unwrap() {
        assert!(client["snippet"].as_str().unwrap().contains(address));
    }
}

/// `opensecond-memory ui` ends when its window does. An app that was given its address would lose
/// the memory with it, so there every app gets a command of its own.
#[tokio::test]
async fn a_ui_somebody_opened_hands_out_commands_instead_of_its_address() {
    let server = McpServer::new(
        MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap(),
    );
    let health = HealthInfo::from_server(&server);
    let router = build_ui_router(
        Arc::new(Mutex::new(server)),
        Some("secret-token".to_owned()),
        health,
        HttpSecurityConfig::default(),
        SetupOptions {
            db: Some("/data/team.db".to_owned()),
            spaces: vec!["personal".to_owned()],
            embed_url: Some("http://me:s3cret@127.0.0.1:8795/v1/embeddings?key=abc".to_owned()),
            ..SetupOptions::default()
        },
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let setup: Value = reqwest::Client::new()
        .get(format!("{base}/api/setup"))
        .bearer_auth("secret-token")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    task.abort();

    // The password inside the model's address isn't shown either.
    let command = "opensecond-memory mcp --db /data/team.db --space personal \
                   --embed-url http://127.0.0.1:8795/v1/embeddings";
    assert_eq!(setup["command"], command);
    let clients = setup["clients"].as_array().unwrap();
    assert_eq!(clients[0]["label"], "Claude Code");
    assert_eq!(clients.len(), 6);
    for client in clients {
        let text = format!("{} {}", client["snippet"], client["hint"]);
        assert!(text.contains("/data/team.db"), "{text}");
        for never in [base.as_str(), "TOKEN", "s3cret", "abc"] {
            assert!(!text.contains(never), "{never} in {text}");
        }
    }
    assert!(
        clients[0]["hint"]
            .as_str()
            .unwrap()
            .ends_with(&format!("--scope user opensecond-memory -- {command}"))
    );
}

#[tokio::test]
async fn nothing_is_told_without_the_token() {
    let studio = Studio::start(false, Some("secret-token")).await;
    for path in [
        "overview",
        "pulse",
        "map",
        "facts",
        "facts/trail?fact_id=x",
        "graph",
        "lessons",
        "conflicts",
        "history",
        "modules",
        "rollups",
        "setup",
    ] {
        let resp = studio.fetch(&format!("/api/{path}")).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "GET {path}");
    }
    for (path, body) in [
        ("facts", json!({ "value": "x" })),
        ("facts/pin", json!({ "fact_id": "x", "pinned": true })),
        ("facts/revise", json!({ "fact_id": "x", "value": "y" })),
        ("forget", json!({ "fact_id": "x" })),
        ("recall", json!({ "query": "x" })),
        ("ingest", json!({ "text": "x" })),
        (
            "graph/link",
            json!({ "from": "a", "to": "b", "kind": "extends" }),
        ),
        (
            "graph/unlink",
            json!({ "from": "a", "to": "b", "kind": "extends" }),
        ),
        ("lessons", json!({ "rule": "x" })),
        ("lessons/promote", json!({ "lesson_id": 1 })),
        ("lessons/drop", json!({ "lesson_id": 1 })),
        (
            "conflicts/resolve",
            json!({ "conflict_id": "a", "claim_id": "b" }),
        ),
        ("review", json!({ "item_id": "x", "outcome": "boost" })),
        (
            "modules/mode",
            json!({ "module_id": "fts5", "mode": "off" }),
        ),
        ("consolidate", json!({})),
    ] {
        let resp = studio.try_post(path, &body).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "POST {path}");
    }
}

#[tokio::test]
async fn a_readonly_memory_refuses_every_change() {
    let studio = Studio::start(true, None).await;
    assert_eq!(studio.get("overview").await["health"]["readonly"], true);
    for (path, body) in [
        ("facts", json!({ "space": "home", "value": "x" })),
        (
            "facts/revise",
            json!({ "space": "home", "fact_id": "x", "value": "y" }),
        ),
        ("forget", json!({ "space": "home", "fact_id": "x" })),
        ("lessons", json!({ "space": "home", "rule": "x" })),
    ] {
        let resp = studio.try_post(path, &body).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "POST {path}");
    }
}

/// The page gives every note a slot named by one word, `note` and digits. Names of several words
/// would be taken for each other, and a note would replace another that starts the same way.
#[tokio::test]
async fn notes_that_start_alike_never_replace_each_other() {
    let studio = Studio::open().await;
    for i in 0..12 {
        studio
            .note(
                i,
                &format!("When the wind is above five the small boats stay in, case {i}"),
            )
            .await;
        // A script without Latin letters gives the engine no subject to tell notes apart by.
        studio
            .note(100 + i, &format!("لا تنس شراء الخبز من المخبز رقم {i}"))
            .await;
    }
    for i in 0..6 {
        let part = json!({
            "space": "home",
            "subject": "Boat checks",
            "attribute": format!("item1798700000000{i}"),
            "value": format!("Step {i}"),
            "authority": "owner",
        });
        studio.post("facts", part).await;
    }
    assert_eq!(studio.live().await.len(), 30);
}

#[tokio::test]
async fn new_wording_keeps_links_pin_and_the_old_text() {
    let studio = Studio::open().await;
    let bread = studio.note(1, "Bread rests one hour before baking").await;
    let oven = studio.note(2, "The oven needs forty minutes").await;
    let link = json!({ "space": "home", "from": bread, "to": oven, "kind": "requires" });
    studio.post("graph/link", link).await;
    let pin = json!({ "space": "home", "fact_id": bread, "pinned": true });
    studio.post("facts/pin", pin).await;

    let edit = json!({ "space": "home", "fact_id": bread, "value": "Bread rests two hours before baking" });
    let receipt = studio.post("facts/revise", edit).await;
    let newer = id_of(&receipt).to_owned();
    assert_ne!(newer, bread);

    let live = studio.live().await;
    assert_eq!(live.len(), 2);
    let now = live.iter().find(|f| f["id"] == newer.as_str()).unwrap();
    assert_eq!(now["pinned"], true);
    assert!(now["retrievability"].as_f64().unwrap() > 0.99);
    assert!(now["next_due_at"].is_i64());

    let map = studio.get("map").await;
    assert_eq!(map["links"].as_array().unwrap().len(), 1);
    assert_eq!(map["links"][0]["from"], newer.as_str());
    assert_eq!(map["links"][0]["kind"], "requires");

    let trail = studio
        .get(&format!("facts/trail?space=home&fact_id={newer}"))
        .await;
    let texts: Vec<&str> = trail["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["value"].as_str().unwrap())
        .collect();
    assert!(texts.contains(&"Bread rests one hour before baking"));
    assert!(texts.contains(&"Bread rests two hours before baking"));

    // Saving the same words again changes nothing.
    let same = json!({ "space": "home", "fact_id": newer, "value": "Bread rests two hours before baking" });
    assert_eq!(id_of(&studio.post("facts/revise", same).await), newer);
    assert_eq!(studio.live().await.len(), 2);
}

#[tokio::test]
async fn a_link_to_nothing_shows_as_an_idea() {
    let studio = Studio::open().await;
    let lessons = studio.note(1, "Lessons fill up by Thursday").await;
    let link = json!({ "space": "home", "from": lessons, "to": "waiting-list", "kind": "part_of" });
    studio.post("graph/link", link).await;

    let map = studio.get("map").await;
    assert_eq!(map["ideas"][0]["id"], "waiting-list");
    assert_eq!(map["links"][0]["to"], "waiting-list");

    let stored = &map["links"][0]["stored"][0];
    let cut = json!({ "space": "home", "from": stored[0], "to": stored[1], "kind": "part_of" });
    assert_eq!(studio.post("graph/unlink", cut).await["removed"], true);
    let map = studio.get("map").await;
    assert_eq!(map["links"], json!([]));
    assert_eq!(map["ideas"], json!([]));
}

#[tokio::test]
async fn a_person_settles_what_two_apps_say_differently() {
    let studio = Studio::open().await;
    for value in ["The stand is in hall 3", "The stand is in hall 5"] {
        let claim = json!({
            "space": "home",
            "subject": "Boat show",
            "attribute": "stand",
            "value": value,
            "authority": "assistant",
            "valid_from": 1_798_700_000,
        });
        studio.tool("memory_remember", claim).await;
    }

    let overview = studio.get("overview").await;
    let conflict = &overview["attention"]["conflicts"][0];
    let sides = conflict["contenders"].as_array().unwrap();
    assert_eq!(sides.len(), 2);
    assert!(
        studio
            .live()
            .await
            .iter()
            .all(|f| f["status"] == "contested")
    );

    let right = sides
        .iter()
        .find(|side| side["value"] == "The stand is in hall 5")
        .unwrap();
    let answer = json!({
        "space": "home",
        "conflict_id": conflict["conflict_id"],
        "claim_id": right["claim_id"],
    });
    studio.post("conflicts/resolve", answer).await;

    let live = studio.live().await;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0]["value"], "The stand is in hall 5");
    assert_eq!(live[0]["status"], "active");
    assert_eq!(studio.get("conflicts").await["conflicts"], json!([]));

    // The history still names the version that lost.
    let history = studio.get("history").await;
    let titles: Vec<&str> = history["history"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["title"].as_str())
        .collect();
    assert!(titles.contains(&"The stand is in hall 3"), "{titles:?}");
}

#[tokio::test]
async fn an_open_page_notices_what_other_apps_do() {
    let studio = Studio::open().await;
    let key = studio.note(1, "The spare key hangs behind the door").await;
    let before = studio.get("pulse").await;
    assert_eq!(studio.get("pulse").await["stamp"], before["stamp"]);
    assert_eq!(before["used"], json!([]));

    // Looking something up on the page itself is not use by an app.
    let look = json!({ "space": "home", "query": "spare key" });
    assert_eq!(
        studio.post("recall", look).await["hits"][0]["fact"]["id"],
        key.as_str()
    );
    assert_eq!(studio.get("pulse").await["used"], json!([]));

    let query = json!({ "space": "home", "query": "spare key" });
    studio.tool("memory_recall", query).await;
    assert_eq!(studio.get("pulse").await["used"][0]["id"], key.as_str());

    studio.note(2, "Bins go out on Tuesday").await;
    assert_ne!(studio.get("pulse").await["stamp"], before["stamp"]);
}

#[tokio::test]
async fn a_forgotten_memory_can_be_saved_again() {
    let studio = Studio::open().await;
    let id = studio.note(1, "The lift is out of order").await;
    studio
        .post("forget", json!({ "space": "home", "fact_id": id }))
        .await;
    assert_eq!(studio.live().await.len(), 0);

    studio.note(1, "The lift is out of order").await;
    let live = studio.live().await;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0]["status"], "active");
}

#[tokio::test]
async fn a_dry_run_shows_the_facts_without_saving_them() {
    let studio = Studio::open().await;
    let paste = json!({
        "space": "home",
        "text": "Office:\n- The printer is on the second floor\n- Coffee beans are ordered on Mondays",
        "dry_run": true,
    });
    let receipt = studio.post("ingest", paste).await;
    let found = receipt["candidates"].as_array().unwrap();
    assert!(!found.is_empty(), "{receipt}");
    assert!(found.iter().all(|c| c["value"].is_string()));
    assert_eq!(studio.live().await.len(), 0);
}

#[tokio::test]
async fn models_health_reports_missing_when_unconfigured_and_enforces_auth() {
    let authed = Studio::start(false, Some("top-secret")).await;
    let denied = authed.fetch("/api/models/health").await;
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let ok = authed
        .client
        .get(format!("{}/api/models/health", authed.base))
        .header("Authorization", "Bearer top-secret")
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let body: Value = ok.json().await.unwrap();
    assert_eq!(body["required_count"], 3);
    assert_eq!(body["ready_count"], 0);
    assert_eq!(body["all_ready"], false);

    let models = body["models"].as_array().unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["embeddings", "reranker", "memory_model"]);
    for m in models {
        assert_eq!(m["configured"], false);
        assert!(
            matches!(m["status"].as_str(), Some("missing" | "downloaded")),
            "unexpected status: {m}"
        );
        assert!(
            m["download_url"]
                .as_str()
                .unwrap()
                .starts_with("https://huggingface.co/"),
            "missing HF download URL: {m}"
        );
    }
}

#[tokio::test]
async fn models_health_probes_ready_loading_and_unreachable_endpoints() {
    use axum::Router;
    use axum::routing::get;
    use opensecond_memory::embed::EmbedConfig;
    use opensecond_memory::pipeline::MemoryModelConfig;
    use opensecond_memory::pipeline::rerank::RerankConfig;

    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    // 1. Healthy mock server (GET /health -> 200 OK).
    let ready_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ready_addr = ready_listener.local_addr().unwrap();
    let ready_app = Router::new().route(
        "/health",
        get(|| async { axum::Json(json!({"status": "ok"})) }),
    );
    let ready_task = tokio::spawn(async move {
        let _ = axum::serve(ready_listener, ready_app).await;
    });

    // 2. Loading mock server (GET /health -> 503 Service Unavailable).
    let loading_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let loading_addr = loading_listener.local_addr().unwrap();
    let loading_app = Router::new().route(
        "/health",
        get(|| async {
            (
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(json!({"error": {"message": "Loading model"}})),
            )
        }),
    );
    let loading_task = tokio::spawn(async move {
        let _ = axum::serve(loading_listener, loading_app).await;
    });

    // 3. Unreachable port (bind then drop immediately).
    let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead_listener.local_addr().unwrap();
    drop(dead_listener);

    let policy =
        AccessPolicy::from_extended_flags(&[], &["*".to_owned()], Some("home"), false).unwrap();
    let embed_cfg = EmbedConfig {
        url: format!("http://user:secret@{ready_addr}/v1/embeddings?api_key=leak"),
        model: "embeddinggemma-300M".to_owned(),
        api_key: Some("never-expose".to_owned()),
    };
    let engine = MemoryEngine::open_in_memory(policy, Some(embed_cfg))
        .unwrap()
        .with_http_reranker(RerankConfig::new(
            format!("http://{loading_addr}"),
            Some("bge-reranker-v2-m3".to_owned()),
        ))
        .unwrap()
        .with_memory_model(MemoryModelConfig::new(
            format!("http://{dead_addr}"),
            "opensecond-memory-4b-v1",
        ))
        .unwrap();

    let server = McpServer::new(engine);
    let health = HealthInfo::from_server(&server);
    assert!(health.embeddings_enabled);
    assert!(health.reranker_enabled);
    assert!(health.memory_model_enabled);

    let router = build_router(Arc::new(Mutex::new(server)), None, health);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let body: Value = reqwest::Client::new()
        .get(format!("{base}/api/models/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["required_count"], 3);
    assert_eq!(body["ready_count"], 1);
    assert_eq!(body["all_ready"], false);

    let models = body["models"].as_array().unwrap();
    assert_eq!(models[0]["id"], "embeddings");
    assert_eq!(models[0]["status"], "ready");
    assert!(models[0]["latency_ms"].is_u64());
    // Endpoint sanitization: credentials & query params stripped!
    let sanitized = models[0]["endpoint"].as_str().unwrap();
    assert!(
        !sanitized.contains("secret"),
        "leaked credentials: {sanitized}"
    );
    assert!(
        !sanitized.contains("leak"),
        "leaked query params: {sanitized}"
    );
    assert_eq!(sanitized, format!("http://{ready_addr}/v1/embeddings"));

    assert_eq!(models[1]["id"], "reranker");
    assert_eq!(models[1]["status"], "loading");

    assert_eq!(models[2]["id"], "memory_model");
    assert_eq!(models[2]["status"], "unreachable");

    server_task.abort();
    ready_task.abort();
    loading_task.abort();
}

#[tokio::test]
async fn mcp_remember_defaults_to_assistant_and_cannot_overwrite_owner_fact() {
    let studio = Studio::open().await;

    // 1. User saves an authoritative owner fact on `(billing, deploy_day)` via UI.
    let owner_receipt = studio
        .post(
            "facts",
            json!({
                "space": "home",
                "subject": "billing",
                "attribute": "deploy_day",
                "value": "Tuesday",
                "authority": "owner",
            }),
        )
        .await;
    let owner_id = id_of(&owner_receipt).to_owned();

    // 2. An AI agent calls `memory_remember` over MCP omitting `authority`.
    let mcp_resp = studio
        .tool(
            "memory_remember",
            json!({
                "space": "home",
                "subject": "billing",
                "attribute": "deploy_day",
                "value": "Friday",
            }),
        )
        .await;
    let text = mcp_resp["result"]["content"][0]["text"].as_str().unwrap();
    let mcp_receipt: Value = serde_json::from_str(text).unwrap();
    assert_eq!(mcp_receipt["fact"]["authority"], "assistant");
    assert_eq!(mcp_receipt["outcome"], "rejected_by_entrenchment");

    // 3. The owner's fact remains active and untouched.
    let live = studio.live().await;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0]["id"], owner_id);
    assert_eq!(live[0]["value"], "Tuesday");
}

#[tokio::test]
async fn backfill_embeddings_embeds_facts_saved_before_embed_server_connected() {
    use axum::Router;
    use axum::routing::post;
    use opensecond_memory::embed::EmbedConfig;
    use opensecond_memory::types::RememberRequest;

    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("memory.db");
    let policy =
        AccessPolicy::from_extended_flags(&[], &["*".to_owned()], Some("home"), false).unwrap();

    // 1. Save a fact with NO embedder configured.
    {
        let mut engine = MemoryEngine::open(&db_path, policy.clone(), None).unwrap();
        let receipt = engine
            .remember(RememberRequest {
                space: Some("home".to_owned()),
                subject: Some("billing".to_owned()),
                attribute: Some("deploy".to_owned()),
                value: "Deploys go out on Tuesday".to_owned(),
                ..RememberRequest::default()
            })
            .await
            .unwrap();
        assert!(!receipt.embedded);
    }

    // 2. Start a mock OpenAI-compatible `/v1/embeddings` server.
    let embed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let embed_addr = embed_listener.local_addr().unwrap();
    let embed_app = Router::new().route(
        "/v1/embeddings",
        post(|| async { axum::Json(json!({ "data": [{ "embedding": [0.25, 0.5, 0.75] }] })) }),
    );
    let embed_task = tokio::spawn(async move {
        let _ = axum::serve(embed_listener, embed_app).await;
    });

    // 3. Re-open with `--embed-url` and run `backfill_embeddings`.
    let embed_cfg = EmbedConfig {
        url: format!("http://{embed_addr}/v1/embeddings"),
        model: "embeddinggemma-300M".to_owned(),
        api_key: None,
    };
    let engine = MemoryEngine::open(&db_path, policy, Some(embed_cfg)).unwrap();
    let (missing_before, count_before) = engine.list_facts_missing_embeddings(None, 50).unwrap();
    assert_eq!(count_before, 1);
    assert_eq!(missing_before.len(), 1);

    let report = engine.backfill_embeddings(None, 50).await.unwrap();
    assert_eq!(report.embedded, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.remaining, 0);

    let (_, count_after) = engine.list_facts_missing_embeddings(None, 50).unwrap();
    assert_eq!(count_after, 0);

    embed_task.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn subject_without_attribute_keeps_distinct_facts_over_mcp_and_http() {
    let studio = Studio::open().await;

    // Seed a legacy fact sitting explicitly in the old `fact_value` slot to prove new
    // attribute-less writes never overwrite it.
    let legacy_resp = studio
        .tool(
            "memory_remember",
            json!({
                "space": "home",
                "subject": "billing",
                "attribute": "fact_value",
                "value": "Legacy billing note",
                "authority": "owner",
            }),
        )
        .await;
    let legacy_receipt: Value = serde_json::from_str(
        legacy_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(legacy_receipt["outcome"], "expanded");
    assert!(legacy_receipt.get("hint").is_none());

    // 1–4 over MCP: three distinct attribute-less facts on the same subject all expand.
    let r1_resp = studio
        .tool(
            "memory_remember",
            json!({
                "space": "home",
                "subject": "billing",
                "value": "The billing service runs on Postgres 17",
                "authority": "owner",
            }),
        )
        .await;
    let r1: Value =
        serde_json::from_str(r1_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(r1["outcome"], "expanded");
    assert!(r1["hint"].as_str().is_some_and(|h| h.contains("attribute")));

    let r2_resp = studio
        .tool(
            "memory_remember",
            json!({
                "space": "home",
                "subject": "billing",
                "value": "Billing invoices go out on the first of the month",
                "authority": "owner",
            }),
        )
        .await;
    let r2: Value =
        serde_json::from_str(r2_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(r2["outcome"], "expanded");
    assert_ne!(r1["slot_key"], r2["slot_key"]);

    let r3_resp = studio
        .tool(
            "memory_remember",
            json!({
                "space": "home",
                "subject": "billing",
                "value": "The billing repo uses Rust 2024",
            }),
        )
        .await;
    let r3: Value =
        serde_json::from_str(r3_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(r3["outcome"], "expanded");
    assert_eq!(r3["fact"]["authority"], "assistant");

    // Duplicate sentence with the same subject reinforces cleanly and stays one fact.
    let r1_dup_resp = studio
        .tool(
            "memory_remember",
            json!({
                "space": "home",
                "subject": "billing",
                "value": "The billing service runs on Postgres 17",
                "authority": "owner",
            }),
        )
        .await;
    let r1_dup: Value = serde_json::from_str(
        r1_dup_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(r1_dup["outcome"], "reinforced");
    assert_eq!(r1_dup["fact"]["id"], r1["fact"]["id"]);

    // Recall answers the Postgres question accurately, and all 4 facts (legacy + 3 new) stay live.
    let recall_resp = studio
        .tool(
            "memory_recall",
            json!({
                "space": "home",
                "query": "which database does billing run on",
            }),
        )
        .await;
    let recall_body: Value = serde_json::from_str(
        recall_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mcp_hit_values: Vec<&str> = recall_body["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["fact"]["value"].as_str())
        .collect();
    assert!(
        mcp_hit_values.contains(&"The billing service runs on Postgres 17"),
        "expected Postgres fact in MCP recall hits, got: {mcp_hit_values:?}"
    );
    let live_mcp = studio.live().await;
    assert_eq!(live_mcp.len(), 4);
    assert!(
        live_mcp
            .iter()
            .any(|f| f["value"] == "Legacy billing note" && f["attribute"] == "fact_value")
    );

    // Same four-step scenario over HTTP API (`/api/facts` + `/api/recall`) on a separate subject.
    let h1 = studio
        .post(
            "facts",
            json!({
                "space": "home",
                "subject": "payments",
                "value": "The payments service runs on Postgres 17",
                "authority": "owner",
            }),
        )
        .await;
    let h2 = studio
        .post(
            "facts",
            json!({
                "space": "home",
                "subject": "payments",
                "value": "Payments payouts settle on the first of the month",
                "authority": "owner",
            }),
        )
        .await;
    let h3 = studio
        .post(
            "facts",
            json!({
                "space": "home",
                "subject": "payments",
                "value": "The payments repo uses Rust 2024",
                "authority": "assistant",
            }),
        )
        .await;
    assert_eq!(h1["outcome"], "expanded");
    assert_eq!(h2["outcome"], "expanded");
    assert_eq!(h3["outcome"], "expanded");
    assert!(h1["hint"].as_str().is_some_and(|h| h.contains("attribute")));

    let h_recall = studio
        .post(
            "recall",
            json!({
                "space": "home",
                "query": "which database does payments run on",
            }),
        )
        .await;
    let http_hit_values: Vec<&str> = h_recall["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["fact"]["value"].as_str())
        .collect();
    assert!(
        http_hit_values.contains(&"The payments service runs on Postgres 17"),
        "expected Postgres fact in HTTP recall hits, got: {http_hit_values:?}"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn switch_api_pauses_mcp_while_keeping_ui_usable_and_refuses_readonly() {
    let authed = Studio::start(false, Some("secret")).await;
    assert_eq!(
        authed.fetch("/api/switch").await.status(),
        StatusCode::UNAUTHORIZED
    );

    let studio = Studio::open().await;
    let sw = studio.get("switch").await;
    assert_eq!(sw["enabled"], true);

    let mcp_call = |base: String, client: reqwest::Client, body: Value| async move {
        client
            .post(format!("{base}/mcp"))
            .json(&body)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    let init_on = mcp_call(
        studio.base.clone(),
        studio.client.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }),
    )
    .await;
    let intro_on = init_on["result"]["instructions"].as_str().unwrap();
    assert!(intro_on.contains("call memory_remember"));
    assert!(intro_on.contains("shop-app billing"));

    studio
        .post(
            "facts",
            json!({
                "space": "home",
                "subject": "billing",
                "attribute": "database",
                "value": "billing runs on Postgres 17",
                "authority": "owner",
            }),
        )
        .await;
    let stamp_before = studio.get("pulse").await["stamp"]
        .as_str()
        .unwrap()
        .to_owned();

    let turned_off = studio.post("switch", json!({ "enabled": false })).await;
    assert_eq!(turned_off["enabled"], false);

    let pulse_off = studio.get("pulse").await;
    assert_eq!(pulse_off["memory_enabled"], false);
    assert_ne!(pulse_off["stamp"].as_str().unwrap(), stamp_before);

    let overview_off = studio.get("overview").await;
    assert_eq!(overview_off["health"]["memory_enabled"], false);
    let health_off: Value = studio.fetch("/health").await.json().await.unwrap();
    assert_eq!(health_off["memory_enabled"], false);

    let init_off = mcp_call(
        studio.base.clone(),
        studio.client.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }),
    )
    .await;
    let intro_off = init_off["result"]["instructions"].as_str().unwrap();
    assert!(intro_off.contains("switched it off"));
    assert!(!intro_off.contains("call memory_remember"));

    let recalled_off = mcp_call(
        studio.base.clone(),
        studio.client.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "memory_recall",
                "arguments": { "query": "billing database" }
            }
        }),
    )
    .await;
    assert_eq!(recalled_off["result"]["isError"], false);
    let text = recalled_off["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(text.contains("switched their memory off"));
    assert!(!text.contains("Postgres"));

    let facts_off = studio.get("facts?space=home").await;
    assert_eq!(facts_off["facts"].as_array().unwrap().len(), 1);

    let turned_on = studio.post("switch", json!({ "enabled": true })).await;
    assert_eq!(turned_on["enabled"], true);
    let recalled_on = mcp_call(
        studio.base.clone(),
        studio.client.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "memory_recall",
                "arguments": { "query": "billing database" }
            }
        }),
    )
    .await;
    let text_on = recalled_on["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(text_on.contains("Postgres 17"));

    let ro = Studio::start(true, None).await;
    assert_eq!(
        ro.try_post("switch", &json!({ "enabled": false }))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let ro_init = mcp_call(
        ro.base.clone(),
        ro.client.clone(),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }),
    )
    .await;
    let ro_intro = ro_init["result"]["instructions"].as_str().unwrap();
    assert!(ro_intro.contains("memory_recall"));
    assert!(!ro_intro.contains("memory_remember"));
}
