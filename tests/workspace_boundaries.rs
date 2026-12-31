//! Permanent architectural boundary tests for the `opensecond-memory` microkernel workspace.
//!
//! Enforces:
//! 1. `crates/memory-sdk` has ZERO I/O, DB, HTTP, async, or CLI dependencies.
//! 2. `crates/memory-kernel` depends ONLY on `memory-sdk` + `opensecond/cognition` (ZERO
//!    `plugins/*`, `stores/*`, DB, HTTP, async, or CLI dependencies).
//! 3. Every `plugins/*` crate depends ONLY on `memory-sdk` (NEVER on `memory-kernel`,
//!    `stores/*`, or sibling `plugins/*` crates).
//! 4. Every `stores/*` crate depends ONLY on `memory-sdk` + its own DB driver (NEVER on
//!    `memory-kernel`, `plugins/*`, or the other DB driver).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn direct_deps(manifest_path: &Path) -> BTreeSet<String> {
    let raw = fs::read_to_string(manifest_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", manifest_path.display()));
    let mut deps = BTreeSet::new();
    let mut in_deps = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            in_deps = trimmed == "[dependencies]";
            continue;
        }
        if in_deps && let Some((key, _)) = trimmed.split_once('=') {
            deps.insert(key.trim().to_owned());
        }
    }
    deps
}

#[test]
fn memory_sdk_is_strictly_zero_io_and_db_free() {
    let deps = direct_deps(&workspace_root().join("crates/memory-sdk/Cargo.toml"));
    let forbidden = [
        "tokio",
        "axum",
        "reqwest",
        "rusqlite",
        "sqlx",
        "clap",
        "opensecond-memory-kernel",
        "opensecond-memory-sqlite",
        "opensecond-memory-postgres",
    ];
    for f in forbidden {
        assert!(
            !deps.contains(f),
            "crates/memory-sdk must NEVER depend on `{f}` (found deps: {deps:?})"
        );
    }
    for d in &deps {
        assert!(
            !d.starts_with("opensecond-memory-plugin-"),
            "crates/memory-sdk must NEVER depend on plugin `{d}`"
        );
    }
}

#[test]
fn memory_kernel_never_depends_on_plugins_stores_or_io() {
    let deps = direct_deps(&workspace_root().join("crates/memory-kernel/Cargo.toml"));
    let forbidden = [
        "tokio",
        "axum",
        "reqwest",
        "rusqlite",
        "sqlx",
        "clap",
        "opensecond-memory-sqlite",
        "opensecond-memory-postgres",
    ];
    for f in forbidden {
        assert!(
            !deps.contains(f),
            "crates/memory-kernel must NEVER depend on `{f}` (found deps: {deps:?})"
        );
    }
    for d in &deps {
        assert!(
            !d.starts_with("opensecond-memory-plugin-"),
            "crates/memory-kernel must remain zero-plugin; found `{d}`"
        );
    }
}

#[test]
fn plugins_depend_only_on_sdk_never_kernel_stores_or_siblings() {
    let plugins_dir = workspace_root().join("plugins");
    let mut count = 0_usize;
    for entry in fs::read_dir(&plugins_dir).expect("plugins/ directory must exist") {
        let entry = entry.unwrap();
        let manifest = entry.path().join("Cargo.toml");
        if !manifest.exists() {
            continue;
        }
        count += 1;
        let name = entry.file_name().to_string_lossy().into_owned();
        let deps = direct_deps(&manifest);
        assert!(
            deps.contains("opensecond-memory-sdk"),
            "plugins/{name} must depend on `opensecond-memory-sdk`"
        );
        for d in &deps {
            assert_ne!(
                d, "opensecond-memory-kernel",
                "plugins/{name} must NEVER depend on `opensecond-memory-kernel`"
            );
            assert!(
                !d.starts_with("opensecond-memory-plugin-"),
                "plugins/{name} must NEVER depend on sibling plugin `{d}`"
            );
            assert!(
                d != "opensecond-memory-sqlite" && d != "opensecond-memory-postgres",
                "plugins/{name} must NEVER depend on storage crate `{d}`"
            );
            assert!(
                d != "rusqlite" && d != "sqlx" && d != "axum" && d != "clap",
                "plugins/{name} must NEVER depend on `{d}`"
            );
        }
    }
    assert!(
        count >= 5,
        "expected at least 5 plug-and-play plugin crates under plugins/, found {count}"
    );
}

#[test]
fn stores_are_isolated_from_each_other_and_from_plugins() {
    let sqlite_deps = direct_deps(&workspace_root().join("stores/sqlite/Cargo.toml"));
    assert!(sqlite_deps.contains("opensecond-memory-sdk"));
    assert!(sqlite_deps.contains("rusqlite"));
    assert!(!sqlite_deps.contains("sqlx"));
    assert!(!sqlite_deps.contains("opensecond-memory-postgres"));
    assert!(!sqlite_deps.contains("opensecond-memory-kernel"));
    assert!(
        sqlite_deps
            .iter()
            .all(|d| !d.starts_with("opensecond-memory-plugin-")),
        "stores/sqlite must NEVER depend on any plugin crate"
    );

    let pg_deps = direct_deps(&workspace_root().join("stores/postgres/Cargo.toml"));
    assert!(pg_deps.contains("opensecond-memory-sdk"));
    assert!(pg_deps.contains("sqlx"));
    assert!(!pg_deps.contains("rusqlite"));
    assert!(!pg_deps.contains("opensecond-memory-sqlite"));
    assert!(!pg_deps.contains("opensecond-memory-kernel"));
    assert!(
        pg_deps
            .iter()
            .all(|d| !d.starts_with("opensecond-memory-plugin-")),
        "stores/postgres must NEVER depend on any plugin crate"
    );

    for ext_store in [
        "stores/blobs/Cargo.toml",
        "stores/vector-qdrant/Cargo.toml",
        "stores/vector-opensearch/Cargo.toml",
        "stores/graph-neo4j/Cargo.toml",
    ] {
        let deps = direct_deps(&workspace_root().join(ext_store));
        assert!(deps.contains("opensecond-memory-sdk"));
        assert!(!deps.contains("rusqlite"));
        assert!(!deps.contains("sqlx"));
        assert!(!deps.contains("opensecond-memory-kernel"));
        assert!(
            deps.iter()
                .all(|d| !d.starts_with("opensecond-memory-plugin-")),
            "{ext_store} must NEVER depend on any plugin crate"
        );
    }
}

#[test]
fn enterprise_foundation_crates_respect_zero_db_and_plugin_isolation() {
    for crate_name in [
        "memory-security",
        "memory-auth",
        "memory-jobs",
        "memory-models",
        "memory-telemetry",
        "memory-mcp",
    ] {
        let deps = direct_deps(&workspace_root().join(format!("crates/{crate_name}/Cargo.toml")));
        assert!(
            deps.contains("opensecond-memory-sdk"),
            "crates/{crate_name} must depend on `opensecond-memory-sdk`"
        );
        for forbidden in [
            "rusqlite",
            "sqlx",
            "axum",
            "clap",
            "opensecond-memory-kernel",
            "opensecond-memory-sqlite",
            "opensecond-memory-postgres",
        ] {
            assert!(
                !deps.contains(forbidden),
                "crates/{crate_name} must NEVER depend on `{forbidden}`"
            );
        }
        assert!(
            deps.iter()
                .all(|d| !d.starts_with("opensecond-memory-plugin-")),
            "crates/{crate_name} must NEVER depend on any plugin crate"
        );
    }
}

#[test]
fn static_security_ratchet_forbids_bare_reqwest_client_new_in_enterprise_crates() {
    // Enterprise crates outside `memory-security` must use `memory_security::ssrf_safe_http_client`
    // rather than constructing unguarded `reqwest::Client::new()` instances.
    for dir_name in [
        "crates/memory-auth/src",
        "crates/memory-jobs/src",
        "crates/memory-models/src",
        "crates/memory-telemetry/src",
        "crates/memory-mcp/src",
        "stores/blobs/src",
    ] {
        let dir = workspace_root().join(dir_name);
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let src = fs::read_to_string(&path).unwrap();
            assert!(
                !src.contains("reqwest::Client::new("),
                "security ratchet: {} must not call bare `reqwest::Client::new()`; use `opensecond_memory_security::ssrf_safe_http_client`",
                path.display()
            );
        }
    }
}
