//! PostgreSQL + `pgvector` schema validation, vector formatting, and idempotent DDL helpers.
//!
//! All dynamic schema identifiers are validated against `^[a-z_][a-z0-9_]{0,62}$` before
//! being quoted into DDL or query strings, preventing SQL identifier injection for
//! multi-tenant or plugin-isolated schemas.

use std::fmt::Write as _;

use opensecond_memory_sdk::error::MemoryError;

/// Default PostgreSQL schema used when none is configured.
pub const DEFAULT_SCHEMA: &str = "public";

/// Maximum permitted PostgreSQL identifier length (63 bytes).
pub const MAX_SCHEMA_LEN: usize = 63;

/// Validates a PostgreSQL schema identifier against `^[a-z_][a-z0-9_]{0,62}$`.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `schema` is empty, longer than 63 bytes,
/// starts with a digit or disallowed character, or contains anything outside `[a-z0-9_]`.
pub fn validate_schema_name(schema: &str) -> Result<String, MemoryError> {
    if schema.is_empty() || schema.len() > MAX_SCHEMA_LEN {
        return Err(MemoryError::InvalidInput(format!(
            "invalid postgres schema '{schema}': length must be 1..={MAX_SCHEMA_LEN}"
        )));
    }
    let bytes = schema.as_bytes();
    let first = bytes[0];
    if !(first.is_ascii_lowercase() || first == b'_') {
        return Err(MemoryError::InvalidInput(format!(
            "invalid postgres schema '{schema}': must match ^[a-z_][a-z0-9_]{{0,62}}$"
        )));
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
    {
        return Err(MemoryError::InvalidInput(format!(
            "invalid postgres schema '{schema}': must match ^[a-z_][a-z0-9_]{{0,62}}$"
        )));
    }
    Ok(schema.to_owned())
}

/// Validates and double-quotes a PostgreSQL identifier matching `^[a-z_][a-z0-9_]{0,62}$`.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `ident` fails [`validate_schema_name`].
pub fn quote_ident(ident: &str) -> Result<String, MemoryError> {
    let valid = validate_schema_name(ident)?;
    Ok(format!("\"{valid}\""))
}

/// Formats a dense `f32` slice into a `pgvector` text literal (`[v0,v1,...]`).
///
/// The returned literal is intended to be passed as a bound parameter (`$n::vector`),
/// never interpolated directly into SQL text.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `embedding` is empty or contains non-finite values.
pub fn format_vector_literal(embedding: &[f32]) -> Result<String, MemoryError> {
    if embedding.is_empty() {
        return Err(MemoryError::InvalidInput(
            "embedding vector cannot be empty".to_owned(),
        ));
    }
    let mut out = String::with_capacity(embedding.len() * 10 + 2);
    out.push('[');
    for (idx, value) in embedding.iter().enumerate() {
        if !value.is_finite() {
            return Err(MemoryError::InvalidInput(format!(
                "embedding vector element at index {idx} is not finite"
            )));
        }
        if idx > 0 {
            out.push(',');
        }
        // Writing numbers to a `String` is infallible.
        let _ = write!(&mut out, "{value}");
    }
    out.push(']');
    Ok(out)
}

/// Returns the ordered list of idempotent DDL statements required to initialize the
/// PostgreSQL + `pgvector` schema inside `schema`.
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if `schema` fails [`validate_schema_name`].
#[allow(clippy::too_many_lines)]
pub fn migration_statements(schema: &str) -> Result<Vec<String>, MemoryError> {
    let valid = validate_schema_name(schema)?;
    let q = format!("\"{valid}\"");
    let mut stmts = Vec::with_capacity(9);

    stmts.push("CREATE EXTENSION IF NOT EXISTS vector".to_owned());

    if valid != DEFAULT_SCHEMA {
        stmts.push(format!("CREATE SCHEMA IF NOT EXISTS {q}"));
    }

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.memories (
            id TEXT PRIMARY KEY NOT NULL,
            space_id TEXT NOT NULL,
            content TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'fact',
            status TEXT NOT NULL DEFAULT 'active'
                CHECK (status IN ('active', 'superseded', 'contested', 'retracted', 'held')),
            confidence DOUBLE PRECISION NOT NULL DEFAULT 1.0
                CHECK (confidence >= 0.0 AND confidence <= 1.0),
            valid_from BIGINT NOT NULL,
            ended_at BIGINT,
            superseded_by TEXT,
            metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            fsrs_stability DOUBLE PRECISION,
            fsrs_difficulty DOUBLE PRECISION,
            ts tsvector GENERATED ALWAYS AS (
                to_tsvector(
                    'english',
                    coalesce(content, '') || ' ' ||
                    coalesce(metadata->>'title', '') || ' ' ||
                    coalesce(metadata->>'subject', '')
                )
            ) STORED,
            embedding vector,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS memories_space_status_idx
            ON {q}.memories (space_id, status, updated_at DESC)"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS memories_ts_gin_idx
            ON {q}.memories USING GIN (ts)"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.memory_tombstones (
            space_id TEXT NOT NULL,
            memory_id TEXT NOT NULL,
            reason TEXT,
            forgotten_at BIGINT NOT NULL,
            PRIMARY KEY (space_id, memory_id)
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS memory_tombstones_space_time_idx
            ON {q}.memory_tombstones (space_id, forgotten_at DESC)"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.memory_edges (
            space_id TEXT NOT NULL,
            from_id TEXT NOT NULL,
            to_id TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'relates',
            weight DOUBLE PRECISION NOT NULL DEFAULT 1.0
                CHECK (weight >= 0.0 AND weight <= 10.0),
            metadata JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            created_at BIGINT NOT NULL,
            PRIMARY KEY (space_id, from_id, to_id, kind)
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS memory_edges_space_to_idx
            ON {q}.memory_edges (space_id, to_id)"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.episode_cards (
            id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            seq_start BIGINT NOT NULL,
            seq_end BIGINT NOT NULL,
            occurred_at TEXT NOT NULL DEFAULT '',
            title TEXT NOT NULL,
            summary_md TEXT NOT NULL,
            entities_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            categories_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            items_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            denials_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            source_fact_ids_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            updated_at BIGINT NOT NULL,
            PRIMARY KEY (space_id, id)
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS episode_cards_space_seq_idx
            ON {q}.episode_cards (space_id, seq_start ASC)"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.living_rollups (
            space_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            rollup_key TEXT NOT NULL,
            title TEXT NOT NULL,
            body_md TEXT NOT NULL,
            item_count BIGINT NOT NULL DEFAULT 0,
            source_fact_ids_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            version BIGINT NOT NULL DEFAULT 1,
            updated_at BIGINT NOT NULL,
            PRIMARY KEY (space_id, kind, rollup_key)
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS living_rollups_space_kind_idx
            ON {q}.living_rollups (space_id, kind, updated_at DESC)"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.consolidation_cursors (
            space_id TEXT PRIMARY KEY NOT NULL,
            consolidated_count BIGINT NOT NULL DEFAULT 0,
            last_fact_updated_at BIGINT NOT NULL DEFAULT 0,
            backend TEXT NOT NULL DEFAULT 'heuristic',
            updated_at BIGINT NOT NULL
        )"
    ));

    // Full Cognitive Parity Tables (matching SQLite WAL schema)
    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.cognition_snapshots (
            space_id TEXT PRIMARY KEY NOT NULL,
            ground_json JSONB NOT NULL,
            revision_json JSONB NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.revision_history (
            id TEXT PRIMARY KEY NOT NULL,
            space_id TEXT NOT NULL,
            fact_id TEXT NOT NULL,
            op TEXT NOT NULL,
            summary TEXT NOT NULL,
            details_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            at_secs BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.retention_states (
            fact_id TEXT PRIMARY KEY NOT NULL,
            space_id TEXT NOT NULL,
            stability DOUBLE PRECISION NOT NULL,
            difficulty DOUBLE PRECISION NOT NULL,
            reps BIGINT NOT NULL DEFAULT 0,
            lapses BIGINT NOT NULL DEFAULT 0,
            last_reviewed_at BIGINT NOT NULL,
            next_due_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.lessons (
            id TEXT PRIMARY KEY NOT NULL,
            space_id TEXT NOT NULL,
            rule_text TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'trial',
            confidence DOUBLE PRECISION NOT NULL DEFAULT 0.7,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL,
            promoted_at BIGINT,
            dropped_at BIGINT,
            trigger_signature TEXT,
            environment_tags_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            verified_steps_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            anti_patterns_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            success_count BIGINT NOT NULL DEFAULT 0,
            failure_count BIGINT NOT NULL DEFAULT 0,
            last_verified_at BIGINT,
            version INTEGER NOT NULL DEFAULT 1,
            source_fact_id TEXT
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.recall_feedback (
            feedback_id TEXT PRIMARY KEY NOT NULL,
            space_id TEXT NOT NULL,
            fact_id TEXT NOT NULL,
            outcome TEXT NOT NULL,
            reason TEXT,
            query TEXT,
            confidence_after DOUBLE PRECISION,
            status_after TEXT NOT NULL,
            recorded_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS recall_feedback_space_fact_idx
            ON {q}.recall_feedback (space_id, fact_id, recorded_at DESC)"
    ));

    stmts.push(format!(
        "ALTER TABLE {q}.memories
            ADD COLUMN IF NOT EXISTS helpful_count BIGINT NOT NULL DEFAULT 0,
            ADD COLUMN IF NOT EXISTS unused_count BIGINT NOT NULL DEFAULT 0,
            ADD COLUMN IF NOT EXISTS wrong_count BIGINT NOT NULL DEFAULT 0,
            ADD COLUMN IF NOT EXISTS outdated_count BIGINT NOT NULL DEFAULT 0,
            ADD COLUMN IF NOT EXISTS last_feedback_at BIGINT"
    ));

    stmts.push(format!(
        "ALTER TABLE {q}.lessons
            ADD COLUMN IF NOT EXISTS dropped_at BIGINT,
            ADD COLUMN IF NOT EXISTS trigger_signature TEXT,
            ADD COLUMN IF NOT EXISTS environment_tags_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            ADD COLUMN IF NOT EXISTS verified_steps_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            ADD COLUMN IF NOT EXISTS anti_patterns_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            ADD COLUMN IF NOT EXISTS success_count BIGINT NOT NULL DEFAULT 0,
            ADD COLUMN IF NOT EXISTS failure_count BIGINT NOT NULL DEFAULT 0,
            ADD COLUMN IF NOT EXISTS last_verified_at BIGINT,
            ADD COLUMN IF NOT EXISTS version INTEGER NOT NULL DEFAULT 1,
            ADD COLUMN IF NOT EXISTS source_fact_id TEXT"
    ));

    // Enterprise Multi-Tenancy, ReBAC, API Keys, Settings & Audit
    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.organizations (
            id TEXT PRIMARY KEY NOT NULL,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            settings_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.workspaces (
            id TEXT PRIMARY KEY NOT NULL,
            org_id TEXT,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            storage_quota_bytes BIGINT NOT NULL DEFAULT 10737418240,
            storage_used_bytes BIGINT NOT NULL DEFAULT 0,
            settings_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.users (
            id TEXT PRIMARY KEY NOT NULL,
            email TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL DEFAULT '',
            password_hash TEXT,
            oidc_sub TEXT,
            is_system_admin BOOLEAN NOT NULL DEFAULT FALSE,
            status TEXT NOT NULL DEFAULT 'active',
            last_workspace_id TEXT,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.rebac_tuples (
            object_type TEXT NOT NULL,
            object_id TEXT NOT NULL,
            relation TEXT NOT NULL,
            subject_type TEXT NOT NULL,
            subject_id TEXT NOT NULL,
            caveat_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            zookie_version BIGINT NOT NULL DEFAULT 1,
            created_at BIGINT NOT NULL,
            PRIMARY KEY (object_type, object_id, relation, subject_type, subject_id)
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.api_keys (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT,
            name TEXT NOT NULL,
            key_hash TEXT NOT NULL UNIQUE,
            prefix TEXT NOT NULL,
            scope_json JSONB NOT NULL,
            capabilities_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            expires_at BIGINT,
            revoked_at BIGINT,
            last_used_at BIGINT,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.audit_events (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            principal_id TEXT NOT NULL,
            principal_role TEXT NOT NULL,
            action TEXT NOT NULL,
            resource_type TEXT NOT NULL,
            resource_id TEXT NOT NULL,
            outcome TEXT NOT NULL,
            details_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            receipt_signature TEXT,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS audit_events_ws_time_idx
            ON {q}.audit_events (workspace_id, created_at DESC)"
    ));

    // Documents, Chunks, Revisions, Blobs, Wiki & Connectors
    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.resource_blobs (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            backend_id TEXT NOT NULL,
            backend_kind TEXT NOT NULL DEFAULT 'local',
            object_key TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            mime TEXT NOT NULL,
            size_bytes BIGINT NOT NULL,
            ref_count BIGINT NOT NULL DEFAULT 1,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.documents (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            folder_path TEXT NOT NULL DEFAULT '',
            title TEXT NOT NULL,
            source_type TEXT NOT NULL,
            datasource_id TEXT,
            external_id TEXT,
            file_hash TEXT NOT NULL DEFAULT '',
            blob_id TEXT,
            parse_status TEXT NOT NULL DEFAULT 'pending',
            current_attempt BIGINT NOT NULL DEFAULT 1,
            pending_subtasks INTEGER NOT NULL DEFAULT 0,
            classification_tier TEXT NOT NULL DEFAULT 'internal',
            profile_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            custom_metadata_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.document_chunks (
            id TEXT PRIMARY KEY NOT NULL,
            document_id TEXT NOT NULL REFERENCES {q}.documents(id) ON DELETE CASCADE,
            space_id TEXT NOT NULL,
            attempt BIGINT NOT NULL DEFAULT 1,
            chunk_type TEXT NOT NULL DEFAULT 'text',
            parent_chunk_id TEXT,
            prev_chunk_id TEXT,
            next_chunk_id TEXT,
            context_header TEXT NOT NULL DEFAULT '',
            content TEXT NOT NULL,
            source_content TEXT NOT NULL,
            content_revision BIGINT NOT NULL DEFAULT 1,
            source_locators_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            generated_questions_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            metadata_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            status TEXT NOT NULL DEFAULT 'ready',
            embedding vector,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.chunk_revisions (
            id TEXT PRIMARY KEY NOT NULL,
            chunk_id TEXT NOT NULL REFERENCES {q}.document_chunks(id) ON DELETE CASCADE,
            revision BIGINT NOT NULL,
            content TEXT NOT NULL,
            editor_principal TEXT NOT NULL,
            created_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.wiki_pages (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            slug TEXT NOT NULL,
            folder_id TEXT,
            page_type TEXT NOT NULL DEFAULT 'concept',
            title TEXT NOT NULL,
            body_md TEXT NOT NULL,
            source_refs_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            in_links_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            out_links_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            contribution_version BIGINT NOT NULL DEFAULT 0,
            version BIGINT NOT NULL DEFAULT 1,
            status TEXT NOT NULL DEFAULT 'published',
            updated_at BIGINT NOT NULL,
            UNIQUE (workspace_id, space_id, slug)
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.wiki_page_contributions (
            id TEXT PRIMARY KEY NOT NULL,
            page_id TEXT NOT NULL REFERENCES {q}.wiki_pages(id) ON DELETE CASCADE,
            source_document_id TEXT NOT NULL,
            body_md TEXT NOT NULL,
            updated_at BIGINT NOT NULL,
            UNIQUE (page_id, source_document_id)
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.data_sources (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            name TEXT NOT NULL,
            connector_type TEXT NOT NULL,
            config_ciphertext TEXT NOT NULL,
            schedule_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            conflict_strategy TEXT NOT NULL DEFAULT 'overwrite',
            status TEXT NOT NULL DEFAULT 'active',
            cursor_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            last_sync_at BIGINT,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.sync_logs (
            id TEXT PRIMARY KEY NOT NULL,
            datasource_id TEXT NOT NULL REFERENCES {q}.data_sources(id) ON DELETE CASCADE,
            workspace_id TEXT NOT NULL,
            status TEXT NOT NULL,
            items_total INTEGER NOT NULL DEFAULT 0,
            items_created INTEGER NOT NULL DEFAULT 0,
            items_updated INTEGER NOT NULL DEFAULT 0,
            items_deleted INTEGER NOT NULL DEFAULT 0,
            items_skipped INTEGER NOT NULL DEFAULT 0,
            items_failed INTEGER NOT NULL DEFAULT 0,
            errors_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            started_at BIGINT NOT NULL,
            finished_at BIGINT
        )"
    ));

    // Models, Governance, Durable Jobs & Enterprise Channels
    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.models (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT,
            is_builtin BOOLEAN NOT NULL DEFAULT FALSE,
            model_type TEXT NOT NULL,
            provider TEXT NOT NULL,
            protocol TEXT NOT NULL,
            endpoint TEXT NOT NULL,
            model_name TEXT NOT NULL,
            credentials_ciphertext TEXT,
            capabilities_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            max_concurrency INTEGER NOT NULL DEFAULT 32,
            pricing_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            created_at BIGINT NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.model_governance_policies (
            workspace_id TEXT PRIMARY KEY NOT NULL,
            revision BIGINT NOT NULL DEFAULT 1,
            budgets_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            failover_routes_json JSONB NOT NULL DEFAULT '[]'::jsonb,
            pricing_overrides_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.model_usage_days (
            workspace_id TEXT NOT NULL,
            day_utc TEXT NOT NULL,
            dimension_key TEXT NOT NULL,
            calls BIGINT NOT NULL DEFAULT 0,
            tokens BIGINT NOT NULL DEFAULT 0,
            cost_micros BIGINT NOT NULL DEFAULT 0,
            PRIMARY KEY (workspace_id, day_utc, dimension_key)
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.durable_jobs (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            space_id TEXT,
            pool TEXT NOT NULL,
            task_type TEXT NOT NULL,
            state TEXT NOT NULL,
            fence_token BIGINT NOT NULL DEFAULT 0,
            lease_holder TEXT,
            lease_expires_at BIGINT,
            attempts INTEGER NOT NULL DEFAULT 0,
            max_retries INTEGER NOT NULL DEFAULT 3,
            envelope_json JSONB NOT NULL,
            updated_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE INDEX IF NOT EXISTS durable_jobs_pool_state_idx
            ON {q}.durable_jobs (pool, state, updated_at ASC)"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.durable_dead_letters (
            job_id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            pool TEXT NOT NULL,
            envelope_json JSONB NOT NULL,
            error TEXT NOT NULL,
            attempts INTEGER NOT NULL,
            failed_at BIGINT NOT NULL
        )"
    ));

    stmts.push(format!(
        "CREATE TABLE IF NOT EXISTS {q}.evaluation_runs (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            dataset_name TEXT NOT NULL,
            status TEXT NOT NULL,
            metrics_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            security_json JSONB NOT NULL DEFAULT '{{}}'::jsonb,
            created_at BIGINT NOT NULL,
            finished_at BIGINT
        )"
    ));

    Ok(stmts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_validation_accepts_safe_identifiers() {
        assert_eq!(validate_schema_name("public").unwrap(), "public");
        assert_eq!(validate_schema_name("_internal").unwrap(), "_internal");
        assert_eq!(
            validate_schema_name("tenant_01_mem").unwrap(),
            "tenant_01_mem"
        );
        let max_len = format!("a{}", "b".repeat(MAX_SCHEMA_LEN - 1));
        assert_eq!(validate_schema_name(&max_len).unwrap(), max_len);
    }

    #[test]
    fn schema_validation_rejects_unsafe_or_malformed_identifiers() {
        assert!(validate_schema_name("").is_err());
        assert!(validate_schema_name("Public").is_err());
        assert!(validate_schema_name("1tenant").is_err());
        assert!(validate_schema_name("tenant-a").is_err());
        assert!(validate_schema_name("tenant.a").is_err());
        assert!(validate_schema_name("tenant; DROP TABLE memories;--").is_err());
        assert!(validate_schema_name("tenant\"quoted").is_err());
        assert!(validate_schema_name(" public").is_err());
        assert!(validate_schema_name("public ").is_err());
        let too_long = "a".repeat(MAX_SCHEMA_LEN + 1);
        assert!(validate_schema_name(&too_long).is_err());
    }

    #[test]
    fn quote_ident_wraps_valid_name_only() {
        assert_eq!(quote_ident("mem_plugin").unwrap(), "\"mem_plugin\"");
        assert!(quote_ident("mem\"bad").is_err());
    }

    #[test]
    fn migration_statements_include_vector_and_custom_schema() {
        let public_stmts = migration_statements("public").unwrap();
        assert!(
            public_stmts
                .iter()
                .any(|s| s == "CREATE EXTENSION IF NOT EXISTS vector")
        );
        assert!(!public_stmts.iter().any(|s| s.starts_with("CREATE SCHEMA")));
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".memories"))
        );
        assert!(public_stmts.iter().any(|s| s.contains("USING GIN (ts)")));
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".memory_tombstones"))
        );
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".memory_edges"))
        );
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".episode_cards"))
        );
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".living_rollups"))
        );
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".consolidation_cursors"))
        );
        assert!(
            public_stmts
                .iter()
                .any(|s| s.contains("\"public\".recall_feedback"))
        );

        let custom_stmts = migration_statements("plugin_memory").unwrap();
        assert!(
            custom_stmts
                .iter()
                .any(|s| s == "CREATE SCHEMA IF NOT EXISTS \"plugin_memory\"")
        );
        assert!(
            custom_stmts
                .iter()
                .any(|s| s.contains("\"plugin_memory\".memories"))
        );
    }

    #[test]
    fn vector_literal_formatting_validates_values() {
        assert_eq!(
            format_vector_literal(&[0.5, -1.25, 0.0]).unwrap(),
            "[0.5,-1.25,0]"
        );
        assert_eq!(format_vector_literal(&[1.0]).unwrap(), "[1]");
        assert!(format_vector_literal(&[]).is_err());
        assert!(format_vector_literal(&[0.1, f32::NAN]).is_err());
        assert!(format_vector_literal(&[f32::INFINITY]).is_err());
        assert!(format_vector_literal(&[f32::NEG_INFINITY]).is_err());
    }
}
