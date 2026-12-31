//! `opensecond-memory`: standalone local-first AI agent memory and MCP server built
//! directly on `opensecond/cognition` (`opensecond-ground`, `opensecond-revision`,
//! `opensecond-mnemonic`, and `opensecond-scope`) plus local SQLite WAL + FTS5.

pub mod affinity;
#[cfg(feature = "sqlite")]
pub mod cli;
pub mod cognition;
pub mod embed;
pub mod error;
#[cfg(feature = "sqlite")]
pub mod hooks;
#[cfg(feature = "sqlite")]
pub mod ingest_ops;
#[cfg(feature = "sqlite")]
pub mod mcp;
pub mod mnemonic;
pub mod pipeline;
#[cfg(feature = "postgres")]
pub mod postgres_schema;
#[cfg(feature = "postgres")]
pub mod postgres_store;
#[cfg(feature = "sqlite")]
pub mod schema;
pub mod setup;
pub mod space;
#[cfg(feature = "sqlite")]
pub mod store;
#[cfg(feature = "sqlite")]
pub mod transport;
pub mod types;

pub use error::MemoryError;
#[cfg(feature = "sqlite")]
pub use mcp::{McpOutcome, McpServer};
pub use pipeline::{MemoryPipeline, PipelineManifest, context::ModuleMode};
#[cfg(feature = "postgres")]
pub use postgres_store::{
    PostgresEdgeInput, PostgresEdgeRecord, PostgresMemoryRecord, PostgresMemoryStore,
    PostgresRememberRequest, PostgresSearchHit, PostgresTombstoneRecord,
};
pub use space::AccessPolicy;
#[cfg(feature = "sqlite")]
pub use store::MemoryEngine;
