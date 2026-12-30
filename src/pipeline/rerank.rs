//! Stage-2 [`Reranker`] plugin trait and default [`PassThroughReranker`].
//!
//! Designed so a neural cross-encoder reranker (local ONNX / HTTP) can drop straight into
//! Stage 2 without touching retrieval, fusion, storage, or MCP code.

use std::fmt;

use crate::error::MemoryError;
use crate::pipeline::context::RecallContext;
use crate::types::RecallHit;

/// Plug-and-play Stage-2 reranker operating on fused candidate [`RecallHit`]s.
pub trait Reranker: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"passthrough"`, `"cross_encoder_bge"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::pipeline::PipelineManifest`].
    fn description(&self) -> &str;

    /// Re-scores and/or re-orders fused candidate hits for `ctx`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if a backing reranker service fails.
    fn rerank(
        &self,
        ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError>;
}

/// Zero-overhead default reranker that preserves fused order verbatim.
#[derive(Debug, Clone, Default)]
pub struct PassThroughReranker;

impl Reranker for PassThroughReranker {
    fn id(&self) -> &'static str {
        "passthrough"
    }

    fn description(&self) -> &'static str {
        "Pass-through Stage-2 reranker (preserves fused ranking with zero latency)"
    }

    fn rerank(
        &self,
        _ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError> {
        Ok(hits)
    }
}
