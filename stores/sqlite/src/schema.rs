//! SQLite WAL + FTS5 schema initialization and default DB path resolution.

use std::path::PathBuf;

use rusqlite::Connection;

use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::space::DEFAULT_SPACE;

/// Default path of the local SQLite database, relative to the home folder.
pub const DEFAULT_DB_REL: &str = ".opensecond-memory/memory.db";

/// Resolves the database path from `OPENSECOND_MEMORY_DB` or `~/.opensecond-memory/memory.db`.
///
/// The home folder is `HOME`, or `USERPROFILE` where `HOME` isn't set, which is the normal case on
/// Windows. Without either, the database is `memory.db` in the current folder.
pub fn default_db_path() -> PathBuf {
    db_path_from(|name| std::env::var(name).ok())
}

fn db_path_from(var: impl Fn(&str) -> Option<String>) -> PathBuf {
    let set = |name: &str| var(name).filter(|value| !value.trim().is_empty());
    if let Some(explicit) = set("OPENSECOND_MEMORY_DB") {
        return PathBuf::from(explicit.trim());
    }
    set("HOME").or_else(|| set("USERPROFILE")).map_or_else(
        || PathBuf::from("memory.db"),
        |home| PathBuf::from(home).join(DEFAULT_DB_REL),
    )
}

/// Applies SQLite pragmas (WAL, foreign keys, busy timeout) and creates all schema objects.
///
/// # Errors
///
/// Returns [`MemoryError::Storage`] if any pragma or DDL statement fails.
#[allow(clippy::too_many_lines)]
pub fn init_connection(conn: &Connection) -> Result<(), MemoryError> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
    .map_err(|e| MemoryError::Storage(e.to_string()))?;

    conn.execute_batch(
        "BEGIN;

         CREATE TABLE IF NOT EXISTS memory_meta (
             key TEXT PRIMARY KEY NOT NULL,
             value TEXT NOT NULL
         );

         INSERT OR IGNORE INTO memory_meta (key, value) VALUES ('schema_version', '1');

         CREATE TABLE IF NOT EXISTS spaces (
             space TEXT PRIMARY KEY NOT NULL,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS facts (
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

         CREATE INDEX IF NOT EXISTS facts_space_status_idx
             ON facts (space, status, updated_at DESC);
         CREATE INDEX IF NOT EXISTS facts_space_slot_idx
             ON facts (space, slot_key, status);
         CREATE INDEX IF NOT EXISTS facts_claim_idx
             ON facts (claim_id);

         CREATE VIRTUAL TABLE IF NOT EXISTS facts_fts USING fts5(
             fact_id UNINDEXED,
             space UNINDEXED,
             title,
             subject,
             attribute,
             value,
             tags,
             tokenize = 'unicode61'
         );

         CREATE TABLE IF NOT EXISTS fact_embeddings (
             fact_id TEXT PRIMARY KEY NOT NULL REFERENCES facts(id) ON DELETE CASCADE,
             space TEXT NOT NULL,
             model TEXT NOT NULL,
             dims INTEGER NOT NULL,
             vector_blob BLOB NOT NULL,
             updated_at INTEGER NOT NULL
         );

         CREATE INDEX IF NOT EXISTS fact_embeddings_space_idx
             ON fact_embeddings (space);

         CREATE TABLE IF NOT EXISTS cognition_snapshots (
             space TEXT PRIMARY KEY NOT NULL,
             ground_json TEXT NOT NULL,
             revision_json TEXT NOT NULL,
             claim_to_fact_json TEXT NOT NULL,
             seq INTEGER NOT NULL DEFAULT 0,
             updated_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS revision_history (
             receipt_id TEXT PRIMARY KEY NOT NULL,
             space TEXT NOT NULL,
             fact_id TEXT,
             claim_id TEXT NOT NULL,
             slot_key TEXT NOT NULL,
             outcome TEXT NOT NULL,
             authority TEXT NOT NULL,
             source TEXT NOT NULL,
             evidence TEXT,
             superseded_fact_ids_json TEXT NOT NULL DEFAULT '[]',
             incumbent_fact_id TEXT,
             conflict_id TEXT,
             reason TEXT NOT NULL,
             at_secs INTEGER NOT NULL
         );

         CREATE INDEX IF NOT EXISTS revision_history_space_time_idx
             ON revision_history (space, at_secs DESC, receipt_id DESC);
         CREATE INDEX IF NOT EXISTS revision_history_space_fact_idx
             ON revision_history (space, fact_id, at_secs DESC);

         CREATE TABLE IF NOT EXISTS concepts (
             space TEXT NOT NULL,
             concept_id TEXT NOT NULL,
             fact_id TEXT,
             title TEXT NOT NULL,
             intuition TEXT NOT NULL,
             formal_anchor TEXT,
             where_it_breaks TEXT,
             topics_json TEXT NOT NULL DEFAULT '[]',
             sources_json TEXT NOT NULL DEFAULT '[]',
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space, concept_id)
         );

         CREATE INDEX IF NOT EXISTS concepts_space_fact_idx
             ON concepts (space, fact_id);

         CREATE TABLE IF NOT EXISTS concept_edges (
             space TEXT NOT NULL,
             from_concept_id TEXT NOT NULL,
             to_concept_id TEXT NOT NULL,
             link_kind TEXT NOT NULL,
             weight REAL NOT NULL DEFAULT 1.0,
             rationale TEXT,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space, from_concept_id, to_concept_id, link_kind),
             FOREIGN KEY (space, from_concept_id) REFERENCES concepts(space, concept_id) ON DELETE CASCADE,
             FOREIGN KEY (space, to_concept_id) REFERENCES concepts(space, concept_id) ON DELETE CASCADE
         );

         CREATE TABLE IF NOT EXISTS retention_states (
             space TEXT NOT NULL,
             item_id TEXT NOT NULL,
             title TEXT NOT NULL,
             difficulty REAL,
             stability REAL,
             last_retrievability REAL,
             last_review_at INTEGER,
             next_due_at INTEGER,
             review_count INTEGER NOT NULL DEFAULT 0,
             lapses INTEGER NOT NULL DEFAULT 0,
             last_outcome TEXT,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space, item_id)
         );

         CREATE TABLE IF NOT EXISTS retention_reviews (
             review_id TEXT PRIMARY KEY NOT NULL,
             space TEXT NOT NULL,
             item_id TEXT NOT NULL,
             outcome TEXT NOT NULL,
             rating TEXT NOT NULL,
             elapsed_days REAL NOT NULL,
             retrievability_before REAL NOT NULL,
             difficulty_after REAL NOT NULL,
             stability_after REAL NOT NULL,
             scheduled_interval_days REAL NOT NULL,
             note TEXT,
             reviewed_at INTEGER NOT NULL
         );

         CREATE INDEX IF NOT EXISTS retention_reviews_space_item_idx
             ON retention_reviews (space, item_id, reviewed_at DESC);

         CREATE TABLE IF NOT EXISTS recall_feedback (
             feedback_id TEXT PRIMARY KEY NOT NULL,
             space TEXT NOT NULL,
             fact_id TEXT NOT NULL,
             outcome TEXT NOT NULL,
             reason TEXT,
             query TEXT,
             confidence_after REAL,
             status_after TEXT NOT NULL,
             recorded_at INTEGER NOT NULL
         );

         CREATE INDEX IF NOT EXISTS recall_feedback_space_fact_idx
             ON recall_feedback (space, fact_id, recorded_at DESC);
         CREATE INDEX IF NOT EXISTS recall_feedback_space_time_idx
             ON recall_feedback (space, recorded_at DESC);

         CREATE TABLE IF NOT EXISTS lessons (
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
             dropped_at INTEGER,
             trigger_signature TEXT,
             environment_tags_json TEXT NOT NULL DEFAULT '[]',
             verified_steps_json TEXT NOT NULL DEFAULT '[]',
             anti_patterns_json TEXT NOT NULL DEFAULT '[]',
             success_count INTEGER NOT NULL DEFAULT 0,
             failure_count INTEGER NOT NULL DEFAULT 0,
             last_verified_at INTEGER,
             version INTEGER NOT NULL DEFAULT 1,
             source_fact_id TEXT
         );

         CREATE INDEX IF NOT EXISTS lessons_space_status_idx
             ON lessons (space, status, lesson_id ASC);

         CREATE TABLE IF NOT EXISTS episode_cards (
             id TEXT NOT NULL,
             space TEXT NOT NULL,
             session_id TEXT NOT NULL,
             seq_start INTEGER NOT NULL,
             seq_end INTEGER NOT NULL,
             occurred_at TEXT NOT NULL DEFAULT '',
             title TEXT NOT NULL,
             summary_md TEXT NOT NULL,
             entities_json TEXT NOT NULL DEFAULT '[]',
             categories_json TEXT NOT NULL DEFAULT '[]',
             items_json TEXT NOT NULL DEFAULT '[]',
             denials_json TEXT NOT NULL DEFAULT '[]',
             source_fact_ids_json TEXT NOT NULL DEFAULT '[]',
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space, id)
         );

         CREATE INDEX IF NOT EXISTS episode_cards_space_seq_idx
             ON episode_cards (space, seq_start ASC);

         CREATE TABLE IF NOT EXISTS living_rollups (
             space TEXT NOT NULL,
             kind TEXT NOT NULL,
             rollup_key TEXT NOT NULL,
             title TEXT NOT NULL,
             body_md TEXT NOT NULL,
             item_count INTEGER NOT NULL DEFAULT 0,
             source_fact_ids_json TEXT NOT NULL DEFAULT '[]',
             version INTEGER NOT NULL DEFAULT 1,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (space, kind, rollup_key)
         );

         CREATE INDEX IF NOT EXISTS living_rollups_space_kind_idx
             ON living_rollups (space, kind, updated_at DESC);

         CREATE TABLE IF NOT EXISTS consolidation_cursors (
             space TEXT PRIMARY KEY NOT NULL,
             consolidated_count INTEGER NOT NULL DEFAULT 0,
             last_fact_updated_at INTEGER NOT NULL DEFAULT 0,
             backend TEXT NOT NULL DEFAULT 'heuristic',
             updated_at INTEGER NOT NULL
         );

         -- Enterprise Multi-Tenancy, ReBAC, API Keys, Settings & Audit
         CREATE TABLE IF NOT EXISTS organizations (
             id TEXT PRIMARY KEY NOT NULL,
             slug TEXT NOT NULL UNIQUE,
             name TEXT NOT NULL,
             settings_json TEXT NOT NULL DEFAULT '{}',
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS workspaces (
             id TEXT PRIMARY KEY NOT NULL,
             org_id TEXT,
             slug TEXT NOT NULL UNIQUE,
             name TEXT NOT NULL,
             storage_quota_bytes INTEGER NOT NULL DEFAULT 10737418240,
             storage_used_bytes INTEGER NOT NULL DEFAULT 0,
             settings_json TEXT NOT NULL DEFAULT '{}',
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS users (
             id TEXT PRIMARY KEY NOT NULL,
             email TEXT NOT NULL UNIQUE,
             display_name TEXT NOT NULL DEFAULT '',
             password_hash TEXT,
             oidc_sub TEXT,
             is_system_admin INTEGER NOT NULL DEFAULT 0,
             status TEXT NOT NULL DEFAULT 'active',
             last_workspace_id TEXT,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS rebac_tuples (
             object_type TEXT NOT NULL,
             object_id TEXT NOT NULL,
             relation TEXT NOT NULL,
             subject_type TEXT NOT NULL,
             subject_id TEXT NOT NULL,
             caveat_json TEXT NOT NULL DEFAULT '{}',
             zookie_version INTEGER NOT NULL DEFAULT 1,
             created_at INTEGER NOT NULL,
             PRIMARY KEY (object_type, object_id, relation, subject_type, subject_id)
         );

         CREATE TABLE IF NOT EXISTS api_keys (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT,
             name TEXT NOT NULL,
             key_hash TEXT NOT NULL UNIQUE,
             prefix TEXT NOT NULL,
             scope_json TEXT NOT NULL,
             capabilities_json TEXT NOT NULL DEFAULT '[]',
             expires_at INTEGER,
             revoked_at INTEGER,
             last_used_at INTEGER,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS audit_events (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             principal_id TEXT NOT NULL,
             principal_role TEXT NOT NULL,
             action TEXT NOT NULL,
             resource_type TEXT NOT NULL,
             resource_id TEXT NOT NULL,
             outcome TEXT NOT NULL,
             details_json TEXT NOT NULL DEFAULT '{}',
             receipt_signature TEXT,
             created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS audit_events_ws_time_idx
             ON audit_events (workspace_id, created_at DESC);

         CREATE TABLE IF NOT EXISTS system_settings (
             key TEXT PRIMARY KEY NOT NULL,
             value_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL
         );

         -- Enterprise Documents, Chunks, Revisions, Blobs, Wiki & Connectors
         CREATE TABLE IF NOT EXISTS resource_blobs (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             backend_id TEXT NOT NULL,
             backend_kind TEXT NOT NULL DEFAULT 'local',
             object_key TEXT NOT NULL,
             sha256 TEXT NOT NULL,
             mime TEXT NOT NULL,
             size_bytes INTEGER NOT NULL,
             ref_count INTEGER NOT NULL DEFAULT 1,
             created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS resource_blobs_ws_sha_idx
             ON resource_blobs (workspace_id, sha256);

         CREATE TABLE IF NOT EXISTS documents (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             space TEXT NOT NULL,
             folder_path TEXT NOT NULL DEFAULT '',
             title TEXT NOT NULL,
             source_type TEXT NOT NULL,
             datasource_id TEXT,
             external_id TEXT,
             file_hash TEXT NOT NULL DEFAULT '',
             blob_id TEXT,
             parse_status TEXT NOT NULL DEFAULT 'pending',
             current_attempt INTEGER NOT NULL DEFAULT 1,
             pending_subtasks INTEGER NOT NULL DEFAULT 0,
             classification_tier TEXT NOT NULL DEFAULT 'internal',
             profile_json TEXT NOT NULL DEFAULT '{}',
             custom_metadata_json TEXT NOT NULL DEFAULT '{}',
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS documents_ws_space_idx
             ON documents (workspace_id, space, updated_at DESC);

         CREATE TABLE IF NOT EXISTS document_chunks (
             id TEXT PRIMARY KEY NOT NULL,
             document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
             space TEXT NOT NULL,
             attempt INTEGER NOT NULL DEFAULT 1,
             chunk_type TEXT NOT NULL DEFAULT 'text',
             parent_chunk_id TEXT,
             prev_chunk_id TEXT,
             next_chunk_id TEXT,
             context_header TEXT NOT NULL DEFAULT '',
             content TEXT NOT NULL,
             source_content TEXT NOT NULL,
             content_revision INTEGER NOT NULL DEFAULT 1,
             source_locators_json TEXT NOT NULL DEFAULT '[]',
             generated_questions_json TEXT NOT NULL DEFAULT '[]',
             metadata_json TEXT NOT NULL DEFAULT '{}',
             status TEXT NOT NULL DEFAULT 'ready',
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS document_chunks_doc_attempt_idx
             ON document_chunks (document_id, attempt, status);

         CREATE TABLE IF NOT EXISTS chunk_revisions (
             id TEXT PRIMARY KEY NOT NULL,
             chunk_id TEXT NOT NULL REFERENCES document_chunks(id) ON DELETE CASCADE,
             revision INTEGER NOT NULL,
             content TEXT NOT NULL,
             editor_principal TEXT NOT NULL,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS wiki_pages (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             space TEXT NOT NULL,
             slug TEXT NOT NULL,
             folder_id TEXT,
             page_type TEXT NOT NULL DEFAULT 'concept',
             title TEXT NOT NULL,
             body_md TEXT NOT NULL,
             source_refs_json TEXT NOT NULL DEFAULT '[]',
             in_links_json TEXT NOT NULL DEFAULT '[]',
             out_links_json TEXT NOT NULL DEFAULT '[]',
             contribution_version INTEGER NOT NULL DEFAULT 0,
             version INTEGER NOT NULL DEFAULT 1,
             status TEXT NOT NULL DEFAULT 'published',
             updated_at INTEGER NOT NULL,
             UNIQUE (workspace_id, space, slug)
         );

         CREATE TABLE IF NOT EXISTS wiki_page_contributions (
             id TEXT PRIMARY KEY NOT NULL,
             page_id TEXT NOT NULL REFERENCES wiki_pages(id) ON DELETE CASCADE,
             source_document_id TEXT NOT NULL,
             body_md TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             UNIQUE (page_id, source_document_id)
         );

         CREATE TABLE IF NOT EXISTS wiki_page_revisions (
             id TEXT PRIMARY KEY NOT NULL,
             page_id TEXT NOT NULL REFERENCES wiki_pages(id) ON DELETE CASCADE,
             version INTEGER NOT NULL,
             body_md TEXT NOT NULL,
             editor_principal TEXT NOT NULL,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS data_sources (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             space TEXT NOT NULL,
             name TEXT NOT NULL,
             connector_type TEXT NOT NULL,
             config_ciphertext TEXT NOT NULL,
             schedule_json TEXT NOT NULL DEFAULT '{}',
             conflict_strategy TEXT NOT NULL DEFAULT 'overwrite',
             status TEXT NOT NULL DEFAULT 'active',
             cursor_json TEXT NOT NULL DEFAULT '{}',
             last_sync_at INTEGER,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS sync_logs (
             id TEXT PRIMARY KEY NOT NULL,
             datasource_id TEXT NOT NULL REFERENCES data_sources(id) ON DELETE CASCADE,
             workspace_id TEXT NOT NULL,
             status TEXT NOT NULL,
             items_total INTEGER NOT NULL DEFAULT 0,
             items_created INTEGER NOT NULL DEFAULT 0,
             items_updated INTEGER NOT NULL DEFAULT 0,
             items_deleted INTEGER NOT NULL DEFAULT 0,
             items_skipped INTEGER NOT NULL DEFAULT 0,
             items_failed INTEGER NOT NULL DEFAULT 0,
             errors_json TEXT NOT NULL DEFAULT '[]',
             started_at INTEGER NOT NULL,
             finished_at INTEGER
         );

         -- Personalization, Models, FinOps Governance, Durable Jobs & Channels
         CREATE TABLE IF NOT EXISTS memory_doc_affinity (
             workspace_id TEXT NOT NULL,
             principal_id TEXT NOT NULL,
             document_id TEXT NOT NULL,
             hit_count INTEGER NOT NULL DEFAULT 1,
             last_cited_at INTEGER NOT NULL,
             PRIMARY KEY (workspace_id, principal_id, document_id)
         );

         CREATE TABLE IF NOT EXISTS memory_topic_stats (
             workspace_id TEXT NOT NULL,
             principal_id TEXT NOT NULL,
             topic_key TEXT NOT NULL,
             label TEXT NOT NULL,
             aliases_json TEXT NOT NULL DEFAULT '[]',
             hit_count INTEGER NOT NULL DEFAULT 1,
             promoted_fact_id TEXT,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (workspace_id, principal_id, topic_key)
         );

         CREATE TABLE IF NOT EXISTS models (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT,
             is_builtin INTEGER NOT NULL DEFAULT 0,
             model_type TEXT NOT NULL,
             provider TEXT NOT NULL,
             protocol TEXT NOT NULL,
             endpoint TEXT NOT NULL,
             model_name TEXT NOT NULL,
             credentials_ciphertext TEXT,
             capabilities_json TEXT NOT NULL DEFAULT '{}',
             max_concurrency INTEGER NOT NULL DEFAULT 32,
             pricing_json TEXT NOT NULL DEFAULT '{}',
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS model_governance_policies (
             workspace_id TEXT PRIMARY KEY NOT NULL,
             revision INTEGER NOT NULL DEFAULT 1,
             budgets_json TEXT NOT NULL DEFAULT '[]',
             failover_routes_json TEXT NOT NULL DEFAULT '[]',
             pricing_overrides_json TEXT NOT NULL DEFAULT '{}',
             updated_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS model_usage_events (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             model_id TEXT NOT NULL,
             purpose TEXT NOT NULL,
             principal_id TEXT NOT NULL,
             status TEXT NOT NULL,
             input_tokens INTEGER NOT NULL DEFAULT 0,
             output_tokens INTEGER NOT NULL DEFAULT 0,
             cost_micros INTEGER NOT NULL DEFAULT 0,
             currency TEXT NOT NULL DEFAULT 'USD',
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS model_usage_days (
             workspace_id TEXT NOT NULL,
             day_utc TEXT NOT NULL,
             dimension_key TEXT NOT NULL,
             calls INTEGER NOT NULL DEFAULT 0,
             tokens INTEGER NOT NULL DEFAULT 0,
             cost_micros INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (workspace_id, day_utc, dimension_key)
         );

         CREATE TABLE IF NOT EXISTS model_circuits (
             workspace_id TEXT NOT NULL,
             route_id TEXT NOT NULL,
             model_id TEXT NOT NULL,
             consecutive_failures INTEGER NOT NULL DEFAULT 0,
             open_until INTEGER,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (workspace_id, route_id, model_id)
         );

         CREATE TABLE IF NOT EXISTS durable_jobs (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             space TEXT,
             pool TEXT NOT NULL,
             task_type TEXT NOT NULL,
             state TEXT NOT NULL,
             fence_token INTEGER NOT NULL DEFAULT 0,
             lease_holder TEXT,
             lease_expires_at INTEGER,
             attempts INTEGER NOT NULL DEFAULT 0,
             max_retries INTEGER NOT NULL DEFAULT 3,
             envelope_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS durable_jobs_pool_state_idx
             ON durable_jobs (pool, state, updated_at ASC);

         CREATE TABLE IF NOT EXISTS durable_checkpoints (
             id TEXT PRIMARY KEY NOT NULL,
             job_id TEXT NOT NULL REFERENCES durable_jobs(id) ON DELETE CASCADE,
             seq INTEGER NOT NULL,
             step_label TEXT NOT NULL,
             digest_hex TEXT NOT NULL,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS durable_dead_letters (
             job_id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             pool TEXT NOT NULL,
             envelope_json TEXT NOT NULL,
             error TEXT NOT NULL,
             attempts INTEGER NOT NULL,
             failed_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS mcp_endpoints (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             name TEXT NOT NULL,
             token_hash TEXT NOT NULL UNIQUE,
             space_allowlist_json TEXT NOT NULL DEFAULT '[]',
             tool_groups_json TEXT NOT NULL DEFAULT '[]',
             rpm_limit INTEGER NOT NULL DEFAULT 60,
             enabled INTEGER NOT NULL DEFAULT 1,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS embed_channels (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             space TEXT NOT NULL,
             name TEXT NOT NULL,
             publish_token_hash TEXT NOT NULL UNIQUE,
             allowed_origins_json TEXT NOT NULL DEFAULT '[]',
             theme_json TEXT NOT NULL DEFAULT '{}',
             rate_limit_per_min INTEGER NOT NULL DEFAULT 30,
             rate_limit_per_day INTEGER NOT NULL DEFAULT 10000,
             enabled INTEGER NOT NULL DEFAULT 1,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS webhooks (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             channel_id TEXT,
             url TEXT NOT NULL,
             secret_ciphertext TEXT NOT NULL,
             events_json TEXT NOT NULL DEFAULT '[]',
             enabled INTEGER NOT NULL DEFAULT 1,
             created_at INTEGER NOT NULL
         );

         CREATE TABLE IF NOT EXISTS evaluation_runs (
             id TEXT PRIMARY KEY NOT NULL,
             workspace_id TEXT NOT NULL,
             space TEXT NOT NULL,
             dataset_name TEXT NOT NULL,
             status TEXT NOT NULL,
             metrics_json TEXT NOT NULL DEFAULT '{}',
             security_json TEXT NOT NULL DEFAULT '{}',
             created_at INTEGER NOT NULL,
             finished_at INTEGER
         );

         COMMIT;",
    )
    .map_err(|e| MemoryError::Storage(e.to_string()))?;

    conn.execute(
        "INSERT OR IGNORE INTO spaces (space, created_at) VALUES (?1, 0)",
        [DEFAULT_SPACE],
    )
    .map_err(|e| MemoryError::Storage(e.to_string()))?;

    // Idempotent column upgrades for existing SQLite databases (v0.1 / v0.2.x -> Phase 3).
    for (table, col, def) in [
        ("facts", "confidence", "REAL NOT NULL DEFAULT 0.9"),
        ("facts", "helpful_count", "INTEGER NOT NULL DEFAULT 0"),
        ("facts", "unused_count", "INTEGER NOT NULL DEFAULT 0"),
        ("facts", "wrong_count", "INTEGER NOT NULL DEFAULT 0"),
        ("facts", "outdated_count", "INTEGER NOT NULL DEFAULT 0"),
        ("facts", "last_feedback_at", "INTEGER"),
        ("lessons", "trigger_signature", "TEXT"),
        (
            "lessons",
            "environment_tags_json",
            "TEXT NOT NULL DEFAULT '[]'",
        ),
        (
            "lessons",
            "verified_steps_json",
            "TEXT NOT NULL DEFAULT '[]'",
        ),
        (
            "lessons",
            "anti_patterns_json",
            "TEXT NOT NULL DEFAULT '[]'",
        ),
        ("lessons", "success_count", "INTEGER NOT NULL DEFAULT 0"),
        ("lessons", "failure_count", "INTEGER NOT NULL DEFAULT 0"),
        ("lessons", "last_verified_at", "INTEGER"),
        ("lessons", "version", "INTEGER NOT NULL DEFAULT 1"),
        ("lessons", "source_fact_id", "TEXT"),
    ] {
        ensure_column(conn, table, col, def)?;
    }
    Ok(())
}

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), MemoryError> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&pragma)
        .map_err(|e| MemoryError::Storage(e.to_string()))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| MemoryError::Storage(e.to_string()))?;
    while let Some(row) = rows
        .next()
        .map_err(|e| MemoryError::Storage(e.to_string()))?
    {
        let name: String = row
            .get(1)
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        if name == column {
            return Ok(());
        }
    }
    drop(rows);
    drop(stmt);
    let alter = format!("ALTER TABLE {table} ADD COLUMN {column} {definition}");
    conn.execute(&alter, [])
        .map_err(|e| MemoryError::Storage(e.to_string()))?;
    // Materialize non-null float defaults into existing rows so older SQLite PRAGMA quick_check
    // never flags pre-upgrade rows after adding REAL NOT NULL DEFAULT columns.
    if table == "facts" && column == "confidence" {
        conn.execute(
            "UPDATE facts SET confidence = COALESCE(confidence, 0.9)",
            [],
        )
        .map_err(|e| MemoryError::Storage(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path_with(vars: &[(&str, &str)]) -> PathBuf {
        db_path_from(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn database_path_is_the_same_from_every_folder() {
        let in_home = PathBuf::from("home").join(DEFAULT_DB_REL);
        let in_profile = PathBuf::from("profile").join(DEFAULT_DB_REL);
        assert_eq!(path_with(&[("HOME", "home")]), in_home);
        // Windows sets USERPROFILE and usually not HOME.
        assert_eq!(path_with(&[("USERPROFILE", "profile")]), in_profile);
        assert_eq!(
            path_with(&[("HOME", " "), ("USERPROFILE", "profile")]),
            in_profile
        );
        assert_eq!(
            path_with(&[("HOME", "home"), ("USERPROFILE", "profile")]),
            in_home
        );
    }

    #[test]
    fn an_explicit_path_comes_first() {
        assert_eq!(
            path_with(&[("OPENSECOND_MEMORY_DB", " data/m.db "), ("HOME", "home")]),
            PathBuf::from("data/m.db")
        );
        assert_eq!(path_with(&[]), PathBuf::from("memory.db"));
    }

    #[test]
    fn enterprise_sqlite_schema_initializes_all_tables_idempotently() {
        let conn = Connection::open_in_memory().unwrap();
        init_connection(&conn).unwrap();
        init_connection(&conn).unwrap();
        for table in [
            "organizations",
            "workspaces",
            "users",
            "rebac_tuples",
            "api_keys",
            "audit_events",
            "resource_blobs",
            "documents",
            "document_chunks",
            "chunk_revisions",
            "wiki_pages",
            "wiki_page_contributions",
            "data_sources",
            "sync_logs",
            "memory_doc_affinity",
            "memory_topic_stats",
            "models",
            "model_governance_policies",
            "model_usage_days",
            "model_circuits",
            "durable_jobs",
            "durable_dead_letters",
            "mcp_endpoints",
            "embed_channels",
            "webhooks",
            "evaluation_runs",
            "recall_feedback",
        ] {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing enterprise table '{table}'");
        }
    }
}
