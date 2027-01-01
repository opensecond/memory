//! Phase 3 end-to-end integration tests:
//! - 3.1 Closed-loop utility feedback (`helpful`, `unused`, `wrong`, `outdated`, AGM supersession,
//!   FSRS-5 reinforcement vs decay, recall hit-rate & utility ratio, MCP global off-switch).
//! - 3.2 Structured Procedural Playbooks (`trigger_signature`, `environment_tags`,
//!   `verified_steps`, `anti_patterns`, outcome ranking, auto-promotion, hook auto-surfacing,
//!   `<10 ms` trivial skip, and 0% stale-lesson leakage after `forget`).
//! - Backward-compatible SQLite schema upgrade from pre-Phase-3 databases.

use std::sync::Arc;
use std::time::Instant;

use opensecond_memory::hooks::{run_session_start, run_user_prompt};
use opensecond_memory::mcp::{MEMORY_OFF_TOOL_TEXT, McpOutcome, McpServer};
use opensecond_memory::schema::init_connection;
use opensecond_memory::space::AccessPolicy;
use opensecond_memory::store::MemoryEngine;
use opensecond_memory::transport::http::{HealthInfo, build_router};
use opensecond_memory::types::{
    AuthorityTier, FactStatus, FeedbackOutcome, FeedbackRequest, ForgetRequest, LessonStatus,
    LogLessonRequest, PlaybookOutcome, RecallRequest, RememberRequest,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

const DAY0: i64 = 1_765_000_000;
const DAY_SECS: i64 = 86_400;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn phase3_closed_loop_utility_feedback_updates_fsrs_revision_and_stats() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();

    let r1 = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                subject: Some("deploy".to_owned()),
                attribute: Some("region".to_owned()),
                value: "Primary production cluster runs in eu-central-1".to_owned(),
                title: Some("Deploy region".to_owned()),
                category: Some("architecture".to_owned()),
                authority: Some(AuthorityTier::Owner),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let r2 = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                subject: Some("cache".to_owned()),
                attribute: Some("engine".to_owned()),
                value: "Legacy memcached runs on port 11211".to_owned(),
                title: Some("Cache engine".to_owned()),
                category: Some("architecture".to_owned()),
                authority: Some(AuthorityTier::Assistant),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let r3 = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                subject: Some("api".to_owned()),
                attribute: Some("port".to_owned()),
                value: "API listens on port 8080".to_owned(),
                title: Some("API port".to_owned()),
                category: Some("architecture".to_owned()),
                authority: Some(AuthorityTier::Owner),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();

    let init_stab = r1.stability_days.expect("initial stability");

    // 1. Helpful feedback 3 days later reinforces FSRS-5 stability & keeps fact active.
    let fb_helpful = engine
        .record_feedback_at(
            FeedbackRequest {
                space: Some("engineering".to_owned()),
                fact_ids: vec![r1.fact.id.clone()],
                outcome: FeedbackOutcome::Helpful,
                reason: Some("Answered deployment region question accurately".to_owned()),
                replacement_value: None,
                query: Some("which region is production deployed in?".to_owned()),
            },
            DAY0 + 3 * DAY_SECS,
        )
        .unwrap();
    assert_eq!(fb_helpful.applied.len(), 1);
    assert_eq!(fb_helpful.applied[0].status_after, FactStatus::Active);
    let reinforced_stab = fb_helpful.applied[0]
        .fsrs_stability_days
        .expect("reinforced stability");
    assert!(
        reinforced_stab > init_stab,
        "helpful feedback should grow FSRS-5 stability ({reinforced_stab} <= {init_stab})"
    );
    assert_eq!(fb_helpful.utility.helpful_count, 1);
    assert!((fb_helpful.utility.hit_rate - 1.0).abs() < 1e-6);

    // 2. Unused feedback logs telemetry without FSRS decay or status change.
    let fb_unused = engine
        .record_feedback_at(
            FeedbackRequest {
                space: None,
                fact_ids: vec![r1.fact.id.clone()],
                outcome: FeedbackOutcome::Unused,
                reason: None,
                replacement_value: None,
                query: None,
            },
            DAY0 + 4 * DAY_SECS,
        )
        .unwrap();
    assert_eq!(fb_unused.applied[0].status_after, FactStatus::Active);
    assert!(fb_unused.applied[0].fsrs_stability_days.is_none());
    assert_eq!(fb_unused.utility.unused_count, 1);
    assert!((fb_unused.utility.hit_rate - 0.5).abs() < 1e-6);
    assert!((fb_unused.utility.utility_ratio - 1.0).abs() < 1e-6);

    // 3. Wrong feedback lowers confidence, marks contested, and removes fact from default active recall.
    let fb_wrong = engine
        .record_feedback_at(
            FeedbackRequest {
                space: Some("engineering".to_owned()),
                fact_ids: vec![r2.fact.id.clone()],
                outcome: FeedbackOutcome::Wrong,
                reason: Some("We removed memcached last quarter".to_owned()),
                replacement_value: None,
                query: Some("memcached port".to_owned()),
            },
            DAY0 + 5 * DAY_SECS,
        )
        .unwrap();
    assert_eq!(fb_wrong.applied[0].status_after, FactStatus::Contested);
    assert!(fb_wrong.applied[0].confidence_after < 0.5);
    assert!(fb_wrong.applied[0].revision_receipt_id.is_some());

    let recall_wrong = engine
        .recall(RecallRequest {
            space: Some("engineering".to_owned()),
            query: "memcached 11211".to_owned(),
            include_superseded: false,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        recall_wrong.hits.iter().all(|h| h.fact.id != r2.fact.id),
        "contested fact flagged wrong must not win default active recall"
    );

    // 4. Outdated feedback with replacement_value triggers AGM supersession.
    let fb_outdated = engine
        .record_feedback_at(
            FeedbackRequest {
                space: Some("engineering".to_owned()),
                fact_ids: vec![r3.fact.id.clone()],
                outcome: FeedbackOutcome::Outdated,
                reason: Some("Port moved to 9090".to_owned()),
                replacement_value: Some("API listens on port 9090".to_owned()),
                query: Some("API port".to_owned()),
            },
            DAY0 + 6 * DAY_SECS,
        )
        .unwrap();
    assert_eq!(fb_outdated.applied[0].status_after, FactStatus::Superseded);
    let new_id = fb_outdated.applied[0]
        .superseded_by_fact_id
        .as_deref()
        .expect("replacement fact id");
    assert_ne!(new_id, r3.fact.id);

    let recall_port = engine
        .recall(RecallRequest {
            space: Some("engineering".to_owned()),
            query: "API port".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        recall_port
            .hits
            .iter()
            .any(|h| h.fact.id == new_id && h.fact.value.contains("9090")),
        "replacement fact should be active in recall"
    );
    assert!(
        recall_port.hits.iter().all(|h| h.fact.id != r3.fact.id),
        "superseded fact must not appear in default recall"
    );

    let stats = engine
        .stats_at(Some("engineering"), DAY0 + 6 * DAY_SECS)
        .unwrap();
    assert_eq!(stats.utility.helpful_count, 1);
    assert_eq!(stats.utility.unused_count, 1);
    assert_eq!(stats.utility.wrong_count, 1);
    assert_eq!(stats.utility.outdated_count, 1);
    assert_eq!(stats.utility.total_feedback, 4);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn phase3_procedural_playbooks_rank_surface_in_hooks_and_zero_leak_after_forget() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();

    // Link a fact so we also verify cascading scrub on fact forget.
    let linked_fact = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                subject: Some("toolchain".to_owned()),
                attribute: Some("strip_bug".to_owned()),
                value: "Rust 1.100 rust-objcopy crashes with SIGABRT on macOS".to_owned(),
                authority: Some(AuthorityTier::Owner),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();

    let pb_good = engine
        .lesson_log_at(
            LogLessonRequest {
                space: Some("engineering".to_owned()),
                rule: "Pass ld64 strip RUSTFLAGS on macOS releases".to_owned(),
                said: None,
                wrong: Some("rust-objcopy SIGABRT left debug paths".to_owned()),
                source: Some("test".to_owned()),
                standing: false,
                trigger_signature: Some("rust-objcopy SIGABRT libLLVM.dylib".to_owned()),
                environment_tags: vec!["macos".to_owned(), "rust".to_owned()],
                verified_steps: vec![
                    "Set RUSTFLAGS=-C strip=symbols -C link-arg=-Wl,-S -C link-arg=-Wl,-x"
                        .to_owned(),
                    "Verify 0 N_OSO entries with nm -a".to_owned(),
                ],
                anti_patterns: vec![
                    "Do not rely on rust-objcopy post-link stripping on macOS Rust 1.100"
                        .to_owned(),
                ],
                source_fact_id: Some(linked_fact.fact.id.clone()),
            },
            DAY0,
        )
        .unwrap();
    assert_eq!(pb_good.status, LessonStatus::Trial);
    assert_eq!(pb_good.version, 1);

    let pb_bad = engine
        .lesson_log_at(
            LogLessonRequest {
                space: Some("engineering".to_owned()),
                rule: "Retry cargo build after rust-objcopy SIGABRT".to_owned(),
                trigger_signature: Some("rust-objcopy SIGABRT libLLVM.dylib".to_owned()),
                environment_tags: vec!["macos".to_owned()],
                verified_steps: vec!["Run cargo clean and retry".to_owned()],
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();

    // Two clean successes auto-promote pb_good from Trial -> Standing; failures demote pb_bad.
    let _ = engine
        .lesson_feedback_at(
            None,
            pb_good.lesson_id,
            PlaybookOutcome::Success,
            None,
            DAY0 + 10,
        )
        .unwrap();
    let promoted = engine
        .lesson_feedback_at(
            None,
            pb_good.lesson_id,
            PlaybookOutcome::Success,
            None,
            DAY0 + 20,
        )
        .unwrap();
    assert_eq!(promoted.status, LessonStatus::Standing);
    assert_eq!(promoted.success_count, 2);
    assert_eq!(promoted.last_verified_at, Some(DAY0 + 20));

    let _ = engine
        .lesson_feedback_at(
            None,
            pb_bad.lesson_id,
            PlaybookOutcome::Failure,
            Some("Still crashed with SIGABRT".to_owned()).as_deref(),
            DAY0 + 30,
        )
        .unwrap();

    // Matching ranks proven standing playbook first.
    let matches = engine
        .match_playbooks(
            None,
            &["*".to_owned()],
            "release build hit rust-objcopy SIGABRT missing libLLVM.dylib",
            &["macos".to_owned(), "rust".to_owned()],
            5,
        )
        .unwrap();
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0].lesson.lesson_id, pb_good.lesson_id);
    assert!(matches[0].score > matches[1].score);

    // Hook session-start surfaces structured playbooks & anti-pattern warnings.
    let start_hook = run_session_start(&engine, Some("engineering"), 1200).unwrap();
    assert!(!start_hook.skipped);
    assert!(start_hook.context.contains("<opensecond-playbooks>"));
    assert!(start_hook.context.contains("DO NOT:"));

    // Hook user-prompt surfaces matching playbook on substantive error prompt.
    let prompt_hook = run_user_prompt(
        &mut engine,
        "How do I fix rust-objcopy SIGABRT libLLVM.dylib on macOS release?",
        Some("engineering"),
        5,
    )
    .await
    .unwrap();
    assert!(!prompt_hook.skipped);
    assert!(prompt_hook.context.contains("<opensecond-playbooks>"));
    assert!(prompt_hook.context.contains("ld64 strip RUSTFLAGS"));

    // Hook user-prompt skips trivial utterances in <10 ms.
    let t0 = Instant::now();
    let trivial = run_user_prompt(&mut engine, "ok thanks!", Some("engineering"), 5)
        .await
        .unwrap();
    assert!(trivial.skipped);
    assert!(
        t0.elapsed().as_millis() < 10,
        "trivial utterance hook took {}ms (>= 10ms)",
        t0.elapsed().as_millis()
    );

    // Forgetting pb_bad directly and forgetting linked_fact cascades scrub to pb_good -> 0% leakage.
    let _ = engine
        .lesson_forget_at(None, pb_bad.lesson_id, DAY0 + 40)
        .unwrap();
    let _ = engine
        .forget_at(
            ForgetRequest {
                space: Some("engineering".to_owned()),
                fact_id: linked_fact.fact.id.clone(),
                reason: Some("toolchain fixed upstream".to_owned()),
            },
            DAY0 + 50,
        )
        .unwrap();

    let after_matches = engine
        .match_playbooks(
            None,
            &["*".to_owned()],
            "rust-objcopy SIGABRT libLLVM.dylib",
            &["macos".to_owned()],
            5,
        )
        .unwrap();
    assert!(
        after_matches.is_empty(),
        "forgotten playbooks must have 0% stale leakage"
    );

    let after_prompt = run_user_prompt(
        &mut engine,
        "rust-objcopy SIGABRT libLLVM.dylib",
        Some("engineering"),
        5,
    )
    .await
    .unwrap();
    assert!(!after_prompt.context.contains("ld64 strip"));
    assert!(!after_prompt.context.contains("rust-objcopy"));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn phase3_mcp_and_http_feedback_and_playbooks_obey_global_switch() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let policy = AccessPolicy::unrestricted(false);
    let mut server = McpServer::new(MemoryEngine::open_in_memory(policy, None).unwrap());

    // Remember via MCP, then send helpful feedback via MCP.
    let rem = server
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "memory_remember",
                "arguments": {
                    "space": "engineering",
                    "subject": "queue",
                    "attribute": "broker",
                    "value": "Queue uses NATS JetStream",
                    "authority": "owner"
                }
            }
        }))
        .await;
    let McpOutcome::Response(rem_resp) = rem else {
        panic!("expected response");
    };
    let rem_payload: Value =
        serde_json::from_str(rem_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let fact_id = rem_payload["fact"]["id"].as_str().unwrap().to_owned();

    let fb = server
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "memory_feedback",
                "arguments": {
                    "fact_ids": [fact_id],
                    "outcome": "helpful",
                    "reason": "exact broker match"
                }
            }
        }))
        .await;
    let McpOutcome::Response(fb_resp) = fb else {
        panic!("expected response");
    };
    let fb_payload: Value =
        serde_json::from_str(fb_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(fb_payload["utility"]["helpful_count"], 1);

    // Switching memory OFF must block memory_feedback cleanly with MEMORY_OFF_TOOL_TEXT.
    server.engine_mut().set_memory_enabled(false).unwrap();
    let fb_off = server
        .handle_value(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "memory_feedback",
                "arguments": {
                    "fact_ids": [fact_id],
                    "outcome": "wrong"
                }
            }
        }))
        .await;
    let McpOutcome::Response(fb_off_resp) = fb_off else {
        panic!("expected response");
    };
    assert_eq!(
        fb_off_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
        MEMORY_OFF_TOOL_TEXT
    );

    // Re-enable and verify HTTP endpoints too.
    server.engine_mut().set_memory_enabled(true).unwrap();
    let health = HealthInfo::from_server(&server);
    let router = build_router(Arc::new(Mutex::new(server)), None, health);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let client = reqwest::Client::new();
    let stats_resp: Value = client
        .get(format!("{base}/api/feedback/stats?space=engineering"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stats_resp["helpful_count"], 1);

    let pb_resp = client
        .post(format!("{base}/api/lessons"))
        .json(&json!({
            "space": "engineering",
            "rule": "Use --locked when building release Docker images",
            "trigger_signature": "Cargo.lock drift in docker build",
            "environment_tags": ["linux", "docker"],
            "verified_steps": ["Pass --locked to cargo build --release"],
            "anti_patterns": ["Do not run cargo update inside CI container"],
            "standing": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(pb_resp.status(), StatusCode::CREATED);
    let pb: Value = pb_resp.json().await.unwrap();
    let lesson_id = pb["lesson_id"].as_i64().unwrap();

    let match_resp: Value = client
        .post(format!("{base}/api/lessons/match"))
        .json(&json!({
            "spaces": ["*"],
            "query": "docker build failed with Cargo.lock drift",
            "environment_tags": ["linux", "docker"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(match_resp["matches"][0]["lesson"]["lesson_id"], lesson_id);

    let forget_resp = client
        .post(format!("{base}/api/lessons/forget"))
        .json(&json!({ "space": "engineering", "lesson_id": lesson_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(forget_resp.status(), StatusCode::OK);

    handle.abort();
}

#[test]
fn legacy_pre_phase3_sqlite_schema_upgrades_losslessly() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    // Simulate a legacy v0.2.3 database with facts & lessons lacking Phase 3 columns.
    conn.execute_batch(
        "CREATE TABLE facts (
             id TEXT PRIMARY KEY NOT NULL,
             space TEXT NOT NULL,
             subject TEXT NOT NULL,
             attribute TEXT NOT NULL,
             value TEXT NOT NULL,
             title TEXT NOT NULL,
             category TEXT NOT NULL,
             authority TEXT NOT NULL,
             source TEXT NOT NULL,
             evidence TEXT,
             slot_key TEXT NOT NULL,
             entity_id TEXT NOT NULL,
             claim_id TEXT NOT NULL,
             status TEXT NOT NULL,
             superseded_by TEXT,
             pinned INTEGER NOT NULL DEFAULT 0,
             valid_from INTEGER NOT NULL,
             valid_until INTEGER,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             last_recalled_at INTEGER,
             tags_json TEXT NOT NULL DEFAULT '[]'
         );
         CREATE TABLE lessons (
             lesson_id INTEGER PRIMARY KEY AUTOINCREMENT,
             space TEXT NOT NULL,
             rule TEXT NOT NULL,
             said TEXT,
             wrong TEXT,
             status TEXT NOT NULL,
             source TEXT NOT NULL,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             promoted_at INTEGER,
             dropped_at INTEGER
         );
         INSERT INTO lessons (space, rule, status, source, created_at, updated_at)
         VALUES ('personal', 'Existing standing rule', 'standing', 'cli', 100, 100);",
    )
    .unwrap();

    init_connection(&conn).unwrap();
    init_connection(&conn).unwrap();

    let qc: String = conn
        .query_row("PRAGMA quick_check;", [], |r| r.get(0))
        .unwrap();
    assert_eq!(qc, "ok");

    let (rule, version, success_count): (String, i64, i64) = conn
        .query_row(
            "SELECT rule, version, success_count FROM lessons WHERE space = 'personal'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(rule, "Existing standing rule");
    assert_eq!(version, 1);
    assert_eq!(success_count, 0);
}
