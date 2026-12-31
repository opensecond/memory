//! Integration tests of the Studio: the embedded page and the JSON API behind it.

use std::collections::BTreeSet;
use std::sync::Arc;

use opensecond_memory::mcp::McpServer;
use opensecond_memory::space::AccessPolicy;
use opensecond_memory::store::MemoryEngine;
use opensecond_memory::transport::http::{HealthInfo, build_router};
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
