//! Swappable PostgreSQL multi-tenant storage backend for `opensecond-memory` (zero SQLite
//! dependency).

pub mod schema;
pub mod store;

pub use schema::{
    DEFAULT_SCHEMA, MAX_SCHEMA_LEN, format_vector_literal, migration_statements, quote_ident,
    validate_schema_name,
};
pub use store::{
    PostgresEdgeInput, PostgresEdgeRecord, PostgresMemoryRecord, PostgresMemoryStore,
    PostgresRememberRequest, PostgresSearchHit, PostgresTombstoneRecord,
};
