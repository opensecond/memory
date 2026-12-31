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
