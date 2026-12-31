//! End-to-end CLI smoke tests and setup snippet validation.

use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_opensecond-memory");

#[test]
#[allow(clippy::too_many_lines)]
fn cli_end_to_end_smoke_and_setup_snippets() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("cli.db");
    let db_str = db.to_str().unwrap();

    // --help
    let help = Command::new(BIN).arg("--help").output().unwrap();
    assert!(help.status.success());
    let help_txt = String::from_utf8_lossy(&help.stdout);
    assert!(help_txt.contains("opensecond-memory"));

    // remember
    let rem = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--space",
            "personal",
            "remember",
            "prefers concise answers",
            "--title",
            "Response Style",
            "--pinned",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        rem.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rem.stderr)
    );
    let rem_json: Value = serde_json::from_slice(&rem.stdout).unwrap();
    assert_eq!(rem_json["outcome"], "expanded");

    // recall
    let recall_out = Command::new(BIN)
        .args([
            "--db", db_str, "--space", "personal", "recall", "concise", "--json",
        ])
        .output()
        .unwrap();
    assert!(recall_out.status.success());
    let recall_json: Value = serde_json::from_slice(&recall_out.stdout).unwrap();
    assert_eq!(recall_json["hits"].as_array().unwrap().len(), 1);

    // profile
    let prof = Command::new(BIN)
        .args(["--db", db_str, "--space", "personal", "profile"])
        .output()
        .unwrap();
    assert!(prof.status.success());
    assert!(String::from_utf8_lossy(&prof.stdout).contains("concise answers"));

    // spaces
    let spaces = Command::new(BIN)
        .args(["--db", db_str, "spaces", "--json"])
        .output()
        .unwrap();
    assert!(spaces.status.success());
    let sp_json: Value = serde_json::from_slice(&spaces.stdout).unwrap();
    assert!(
        sp_json
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["space"] == "personal")
    );

    // graph inspect
    let graph = Command::new(BIN)
        .args([
            "--db", db_str, "--space", "personal", "graph", "inspect", "--json",
        ])
        .output()
        .unwrap();
    assert!(graph.status.success());

    // lessons log + list
    let log = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--space",
            "personal",
            "lessons",
            "log",
            "Run tests before pushing",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(log.status.success());

    let stats = Command::new(BIN)
        .args(["--db", db_str, "--space", "personal", "stats", "--json"])
        .output()
        .unwrap();
    assert!(stats.status.success());
    let stats_json: Value = serde_json::from_slice(&stats.stdout).unwrap();
    assert_eq!(stats_json["active_facts"], 1);
    assert_eq!(stats_json["trial_lessons"], 1);

    // setup snippets for all 6 clients
    for client in ["t3code", "claude", "cursor", "agy", "zed"] {
        let out = Command::new(BIN)
            .args(["setup", client, "--space", "personal", "--readonly"])
            .output()
            .unwrap();
        assert!(out.status.success(), "client {client} failed");
        let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(parsed.is_object());
        let txt = String::from_utf8_lossy(&out.stdout);
        assert!(txt.contains("--space"));
        assert!(txt.contains("--readonly"));
    }

    let codex = Command::new(BIN)
        .args(["setup", "codex", "--space", "personal", "--readonly"])
        .output()
        .unwrap();
    assert!(codex.status.success());
    let codex_txt = String::from_utf8_lossy(&codex.stdout);
    assert!(codex_txt.contains("[mcp_servers.opensecond_memory]"));
    assert!(codex_txt.contains("--readonly"));

    // setup --npx snippets for all 6 clients
    let expected_npx_args: Value =
        serde_json::json!(["-y", "@opensecond/memory", "mcp", "--space", "personal"]);
    for client in ["t3code", "claude", "cursor", "agy"] {
        let out = Command::new(BIN)
            .args(["setup", client, "--npx", "--space", "personal"])
            .output()
            .unwrap();
        assert!(out.status.success(), "client {client} --npx failed");
        let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
        let entry = &parsed["mcpServers"]["opensecond-memory"];
        assert_eq!(entry["command"], "npx");
        assert_eq!(entry["args"], expected_npx_args);
    }

    let zed_npx = Command::new(BIN)
        .args(["setup", "zed", "--npx", "--space", "personal"])
        .output()
        .unwrap();
    assert!(zed_npx.status.success());
    let zed_parsed: Value = serde_json::from_slice(&zed_npx.stdout).unwrap();
    let zed_cmd = &zed_parsed["context_servers"]["opensecond-memory"]["command"];
    assert_eq!(zed_cmd["path"], "npx");
    assert_eq!(zed_cmd["args"], expected_npx_args);

    let codex_npx = Command::new(BIN)
        .args(["setup", "codex", "--npx", "--space", "personal"])
        .output()
        .unwrap();
    assert!(codex_npx.status.success());
    let codex_npx_txt = String::from_utf8_lossy(&codex_npx.stdout);
    assert!(codex_npx_txt.contains("command = \"npx\""));
    assert!(
        codex_npx_txt.contains(
            "args = [\"-y\", \"@opensecond/memory\", \"mcp\", \"--space\", \"personal\"]"
        )
    );

    // Phase 1 & 3 CLI commands: stats --manifest, ingest, import, hook, setup --hooks
    let manifest = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--pipeline",
            "sota",
            "--read-spaces",
            "*",
            "--write-space",
            "personal",
            "stats",
            "--manifest",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(manifest.status.success());
    let manifest_json: Value = serde_json::from_slice(&manifest.stdout).unwrap();
    assert_eq!(manifest_json["multi_space_read"], true);
    assert!(
        manifest_json["manifest"]["expansion_retrievers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "iterative_bridge")
    );

    let ingest_out = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--space",
            "engineering",
            "ingest",
            "- Decided to host local reranker on port 18996 using RTX 4070.",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(ingest_out.status.success());
    let ingest_json: Value = serde_json::from_slice(&ingest_out.stdout).unwrap();
    assert_eq!(ingest_json["stored"], 1);

    // hook user-prompt skips trivial inputs cleanly
    let trivial_hook = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--pipeline",
            "sota",
            "--read-spaces",
            "*",
            "hook",
            "user-prompt",
            "--query",
            "ok thanks",
            "--format",
            "claude",
        ])
        .output()
        .unwrap();
    assert!(trivial_hook.status.success());
    assert_eq!(String::from_utf8_lossy(&trivial_hook.stdout).trim(), "");

    // hook user-prompt recalls across Spaces in Claude Code hook JSON envelope
    let real_hook = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--pipeline",
            "sota",
            "--read-spaces",
            "*",
            "hook",
            "user-prompt",
            "--query",
            "which port does the local reranker use?",
            "--format",
            "claude",
        ])
        .output()
        .unwrap();
    assert!(real_hook.status.success());
    let hook_json: Value = serde_json::from_slice(&real_hook.stdout).unwrap();
    assert_eq!(
        hook_json["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert!(
        hook_json["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("18996")
    );

    // setup claude --hooks includes both mcpServers and hooks
    let claude_hooks = Command::new(BIN)
        .args([
            "setup",
            "claude",
            "--read-spaces",
            "*",
            "--write-space",
            "personal",
            "--pipeline",
            "sota",
            "--hooks",
        ])
        .output()
        .unwrap();
    assert!(claude_hooks.status.success());
    let claude_hooks_json: Value = serde_json::from_slice(&claude_hooks.stdout).unwrap();
    assert!(claude_hooks_json["hooks"]["SessionStart"].is_array());
    assert!(claude_hooks_json["hooks"]["UserPromptSubmit"].is_array());
}

#[test]
fn memory_model_url_without_embed_url_does_not_panic_on_rustls() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("standalone-4b.db");
    let db_str = db.to_str().unwrap();

    // Passing `--memory-model-url` alone (exact Hugging Face card invocation, without `--embed-url`)
    // must initialize cleanly without panicking on a missing rustls crypto provider.
    let out = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "--memory-model-url",
            "http://127.0.0.1:18997",
            "--memory-model",
            "opensecond-memory-4b-v1",
            "stats",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stats with --memory-model-url panicked or failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn subject_without_attribute_keeps_distinct_facts_over_cli() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("cli-missing-attr.db");
    let db_str = db.to_str().unwrap();

    // Seed a legacy `fact_value` record first.
    let legacy = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "remember",
            "Legacy billing record",
            "--subject",
            "billing",
            "--attribute",
            "fact_value",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(legacy.status.success());

    // 1. Postgres fact (owner, no attribute)
    let r1 = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "remember",
            "The billing service runs on Postgres 17",
            "--subject",
            "billing",
            "--authority",
            "owner",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(r1.status.success());
    let j1: Value = serde_json::from_slice(&r1.stdout).unwrap();
    assert_eq!(j1["outcome"], "expanded");
    assert!(j1["hint"].as_str().is_some_and(|h| h.contains("attribute")));

    // 2. Invoices fact (owner, same subject, no attribute) must NOT supersede fact 1.
    let r2 = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "remember",
            "Billing invoices go out on the first of the month",
            "--subject",
            "billing",
            "--authority",
            "owner",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(r2.status.success());
    let j2: Value = serde_json::from_slice(&r2.stdout).unwrap();
    assert_eq!(j2["outcome"], "expanded");

    // 3. Rust fact (assistant, same subject, no attribute) must NOT be rejected.
    let r3 = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "remember",
            "The billing repo uses Rust 2024",
            "--subject",
            "billing",
            "--authority",
            "assistant",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(r3.status.success());
    let j3: Value = serde_json::from_slice(&r3.stdout).unwrap();
    assert_eq!(j3["outcome"], "expanded");

    // Duplicate sentence reinforces instead of duplicating.
    let dup = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "remember",
            "The billing service runs on Postgres 17",
            "--subject",
            "billing",
            "--authority",
            "owner",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(dup.status.success());
    let jdup: Value = serde_json::from_slice(&dup.stdout).unwrap();
    assert_eq!(jdup["outcome"], "reinforced");
    assert_eq!(jdup["fact"]["id"], j1["fact"]["id"]);

    // 4. Recall for "which database does billing run on" includes the Postgres fact (which would
    // have been superseded and missing before this fix), and stats counts all 4 active facts.
    let recall = Command::new(BIN)
        .args([
            "--db",
            db_str,
            "recall",
            "which database does billing run on",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(recall.status.success());
    let jrecall: Value = serde_json::from_slice(&recall.stdout).unwrap();
    let hit_values: Vec<&str> = jrecall["hits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|h| h["fact"]["value"].as_str())
        .collect();
    assert!(
        hit_values.contains(&"The billing service runs on Postgres 17"),
        "expected Postgres fact in recall hits, got: {hit_values:?}"
    );

    let stats = Command::new(BIN)
        .args(["--db", db_str, "stats", "--json"])
        .output()
        .unwrap();
    assert!(stats.status.success());
    let jstats: Value = serde_json::from_slice(&stats.stdout).unwrap();
    assert_eq!(jstats["active_facts"], 4);
}
