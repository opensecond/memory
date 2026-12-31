//! `opensecond-memory-plugin-doc-ingest`: Pure-Rust document ingestion, pre-parse `ArchiveGuard`,
//! Adaptive 3-tier & Parent-Child chunking, atomic reparse fencing, inline OCC chunk revisions,
//! and optional `sidecars/docreader` wire contract.

pub mod archive_guard;
pub mod chunker;
pub mod parser;
pub mod revision;
pub mod sidecar;

use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};

pub use archive_guard::{ArchiveGuard, ArchiveGuardPolicy, SniffedFormat, ZipEntryData};
pub use chunker::{AdaptiveChunker, ChunkDebugReport, ChunkingPolicy, DocumentProfile};
pub use parser::{IngestPolicy, LocalRustParser, ParsedBlock, ParsedDocument, ParserEngine};
pub use revision::{DiffLine, ReparseFence, diff_lines, edit_chunk_occ, revert_chunk_to_revision};
pub use sidecar::{
    SidecarImageArtifact, SidecarParseRequest, SidecarParseResponse, SidecarParsedBlock,
};

/// Plug-and-play plugin descriptor for document ingestion.
#[derive(Debug, Clone, Default)]
pub struct DocIngestPlugin;

impl MemoryPlugin for DocIngestPlugin {
    fn id(&self) -> &'static str {
        "doc_ingest"
    }

    fn description(&self) -> &'static str {
        "Multi-format pure-Rust document ingestion, ArchiveGuard, Adaptive 3-tier & Parent-Child chunking, and OCC revisions"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}
