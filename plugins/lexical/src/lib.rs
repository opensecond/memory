//! Plug-and-play lexical retrieval plugin (`Fts5Retriever` + `OkapiBm25Subsystem`).

pub mod bm25;

use std::sync::Arc;

pub use bm25::OkapiBm25Subsystem;
use opensecond_memory_sdk::context::{
    Candidate, RecallContext, RetrieverOutput, RetrieverStage, SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder, Retriever};

/// Built-in SQLite FTS5 BM25 lexical retriever (with stopword filtering and LIKE fallback).
#[derive(Debug, Clone, Default)]
pub struct Fts5Retriever;

impl Retriever for Fts5Retriever {
    fn id(&self) -> &'static str {
        "fts5"
    }

    fn description(&self) -> &'static str {
        "SQLite FTS5 stopword-filtered BM25 lexical search with LIKE fallback"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Lexical
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        let rows = store.fts_search(ctx.space, ctx.query, ctx.include_superseded)?;
        let candidates = rows
            .into_iter()
            .map(|(fact_id, score)| Candidate {
                fact_id,
                score,
                raw_score: Some(score),
                signal: SignalKind::Lexical,
            })
            .collect();
        Ok(RetrieverOutput {
            retriever_id: self.id().to_owned(),
            signal: SignalKind::Lexical,
            candidates,
            used_embeddings: false,
        })
    }
}

/// Plug-and-play lexical retrieval plugin registering `Fts5Retriever` and optionally
/// `OkapiBm25Subsystem`.
#[derive(Debug, Clone, Copy)]
pub struct LexicalPlugin {
    /// Whether to also attach the full-document in-memory Okapi BM25 subsystem.
    pub include_bm25: bool,
}

impl Default for LexicalPlugin {
    fn default() -> Self {
        Self { include_bm25: true }
    }
}

impl LexicalPlugin {
    /// Lightweight preset registering only [`Fts5Retriever`].
    #[must_use]
    pub const fn fts5_only() -> Self {
        Self {
            include_bm25: false,
        }
    }
}

impl MemoryPlugin for LexicalPlugin {
    fn id(&self) -> &'static str {
        "lexical"
    }

    fn description(&self) -> &'static str {
        "FTS5 and full-document Okapi BM25 lexical retrieval"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder.add_retriever(Arc::new(Fts5Retriever));
        if self.include_bm25 {
            let bm25 = Arc::new(OkapiBm25Subsystem::default());
            builder.add_ingest_stage(Arc::clone(&bm25) as Arc<dyn IngestStage>);
            builder.add_retriever(bm25 as Arc<dyn Retriever>);
        }
    }
}
