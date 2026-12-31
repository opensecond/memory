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
             dropped_at INTEGER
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

         COMMIT;",
    )
    .map_err(|e| MemoryError::Storage(e.to_string()))?;

    conn.execute(
        "INSERT OR IGNORE INTO spaces (space, created_at) VALUES (?1, 0)",
        [DEFAULT_SPACE],
    )
    .map_err(|e| MemoryError::Storage(e.to_string()))?;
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
}
