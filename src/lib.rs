//! `opensecond-memory`: standalone local-first AI agent memory & MCP server built as a
//! multi-crate microkernel workspace (`crates/memory-sdk`, `crates/memory-kernel`,
//! `stores/{sqlite,postgres}`, and plug-and-play `plugins/*`).
//!
//! This root crate acts as the composition root, CLI binary, and 100% backward-compatible
//! library facade so embedded consumers can depend on `opensecond-memory` with
//! `default-features = false` (zero `rusqlite` / `libsqlite3-sys` conflict).

pub use opensecond_memory_auth as auth;
pub use opensecond_memory_blobs as blobs;
pub use opensecond_memory_graph_neo4j as graph_neo4j;
pub use opensecond_memory_jobs as jobs;
pub use opensecond_memory_kernel::{cognition, mnemonic};
pub use opensecond_memory_mcp as mcp_endpoints;
pub use opensecond_memory_models as models;
pub use opensecond_memory_plugin_agentic_rag as agentic_rag;
pub use opensecond_memory_plugin_connector_bridge as connector_bridge;
pub use opensecond_memory_plugin_data_tables as data_tables;
pub use opensecond_memory_plugin_doc_ingest as doc_ingest;
pub use opensecond_memory_plugin_eval_runner as eval_runner;
pub use opensecond_memory_plugin_faq_qa as faq_qa;
pub use opensecond_memory_plugin_im_bridge as im_bridge;
pub use opensecond_memory_plugin_multimodal as multimodal;
pub use opensecond_memory_plugin_personalization as personalization;
pub use opensecond_memory_plugin_privacy_redact as privacy_redact;
pub use opensecond_memory_plugin_rag_chat as rag_chat;
pub use opensecond_memory_plugin_vector::{affinity, embed};
pub use opensecond_memory_plugin_web_search as web_search;
pub use opensecond_memory_plugin_wiki as wiki;
#[cfg(feature = "postgres")]
pub use opensecond_memory_postgres::{schema as postgres_schema, store as postgres_store};
pub use opensecond_memory_sdk::{enterprise, error, procedural, space, types};
pub use opensecond_memory_security as security;
#[cfg(feature = "sqlite")]
pub use opensecond_memory_sqlite::schema;
pub use opensecond_memory_telemetry as telemetry;
pub use opensecond_memory_vector_opensearch as vector_opensearch;
pub use opensecond_memory_vector_qdrant as vector_qdrant;

#[cfg(feature = "sqlite")]
pub mod cli;
#[cfg(feature = "sqlite")]
pub mod hooks;
#[cfg(feature = "sqlite")]
pub mod ingest_ops;
#[cfg(feature = "sqlite")]
pub mod mcp;
pub mod pipeline;
pub mod setup;
#[cfg(feature = "sqlite")]
pub mod store;
#[cfg(feature = "sqlite")]
pub mod transport;

pub use error::MemoryError;
#[cfg(feature = "sqlite")]
pub use mcp::{McpOutcome, McpServer};
pub use opensecond_memory_kernel::MemoryKernel;
pub use opensecond_memory_sdk::traits::MemoryPlugin;
pub use pipeline::{MemoryPipeline, PipelineManifest, context::ModuleMode};
#[cfg(feature = "postgres")]
pub use postgres_store::{
    PostgresEdgeInput, PostgresEdgeRecord, PostgresMemoryRecord, PostgresMemoryStore,
    PostgresRememberRequest, PostgresSearchHit, PostgresTombstoneRecord,
};
pub use space::AccessPolicy;
#[cfg(feature = "sqlite")]
pub use store::MemoryEngine;
