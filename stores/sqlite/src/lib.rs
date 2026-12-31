//! Swappable SQLite WAL + FTS5 storage backend schema and connection utilities for
//! `opensecond-memory`.

pub mod schema;

use opensecond_memory_sdk::error::MemoryError;
pub use schema::{default_db_path, init_connection};

/// Converts a `rusqlite::Error` into a [`MemoryError::Storage`].
pub fn sqlite_err(err: &rusqlite::Error) -> MemoryError {
    MemoryError::Storage(err.to_string())
}
