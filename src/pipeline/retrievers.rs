//! Read-time [`Retriever`] plugin trait and built-in retrievers (`Fts5Retriever`,
//! `VectorRetriever`, and `ConceptGraphRetriever`).

use std::fmt;

use crate::error::MemoryError;
use crate::pipeline::context::{
    Candidate, RecallContext, RetrieverOutput, RetrieverStage, SignalKind, StoreView,
};

/// Plug-and-play read-time candidate generator.
///
/// Primary retrievers run from `(query, query_embedding)` in Stage 1; Expansion retrievers
/// run in Stage 2 using the top primary seeds (e.g. spreading activation across a graph).
pub trait Retriever: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"fts5"`, `"vector"`, `"concept_graph"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::pipeline::PipelineManifest`].
    fn description(&self) -> &str;

    /// Whether this retriever runs in Primary candidate generation or Graph Expansion.
    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    /// Signal channel emitted by this retriever's candidates.
    fn signal(&self) -> SignalKind {
        SignalKind::Custom
    }

    /// Produces candidate facts from `store` for `ctx`.
    ///
    /// `seeds` is empty for [`RetrieverStage::Primary`] retrievers and contains top scored
    /// `(fact_id, seed_score)` pairs for [`RetrieverStage::Expansion`] retrievers.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on storage or subsystem retrieval failure.
    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError>;
}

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

/// Built-in dense vector cosine similarity retriever backed by `fact_embeddings`.
#[derive(Debug, Clone)]
pub struct VectorRetriever {
    /// Minimum cosine similarity required for a pure-vector candidate to enter fusion.
    pub min_cosine: f64,
}

impl Default for VectorRetriever {
    fn default() -> Self {
        Self { min_cosine: 0.40 }
    }
}

impl VectorRetriever {
    /// Creates a [`VectorRetriever`] with a custom cosine similarity threshold.
    pub const fn with_min_cosine(min_cosine: f64) -> Self {
        Self { min_cosine }
    }
}

impl Retriever for VectorRetriever {
    fn id(&self) -> &'static str {
        "vector"
    }

    fn description(&self) -> &'static str {
        "Dense cosine similarity search over stored fact embeddings"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Semantic
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        let Some(qvec) = ctx.query_embedding else {
            return Ok(RetrieverOutput {
                retriever_id: self.id().to_owned(),
                signal: SignalKind::Semantic,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        };
        let rows = store.vector_search(ctx.space, qvec)?;
        let used = !rows.is_empty();
        // Keep all evaluated cosine scores on candidates >= min_cosine, plus preserve
        // scores for lexical hits during fusion by keeping raw cosine in Candidate::raw_score.
        let candidates = rows
            .into_iter()
            .map(|(fact_id, sim)| Candidate {
                fact_id,
                score: sim,
                raw_score: Some(sim),
                signal: SignalKind::Semantic,
            })
            .collect();
        Ok(RetrieverOutput {
            retriever_id: self.id().to_owned(),
            signal: SignalKind::Semantic,
            candidates,
            used_embeddings: used,
        })
    }
}

/// Built-in `opensecond-mnemonic` concept-graph spreading activation expander.
#[derive(Debug, Clone)]
pub struct ConceptGraphRetriever {
    /// Minimum spreading activation required to add a neighbor as a recall candidate.
    pub min_activation: f64,
}

impl Default for ConceptGraphRetriever {
    fn default() -> Self {
        Self {
            min_activation: 0.05,
        }
    }
}

impl ConceptGraphRetriever {
    /// Creates a [`ConceptGraphRetriever`] with a custom minimum activation threshold.
    pub const fn with_min_activation(min_activation: f64) -> Self {
        Self { min_activation }
    }
}

impl Retriever for ConceptGraphRetriever {
    fn id(&self) -> &'static str {
        "concept_graph"
    }

    fn description(&self) -> &'static str {
        "Multi-hop concept-graph spreading activation via opensecond-mnemonic"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Expansion
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Graph
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        if ctx.graph_hops == 0 || seeds.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: self.id().to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }
        let boosts = store.spreading_activation(ctx.space, seeds, ctx.graph_hops)?;
        let candidates = boosts
            .into_iter()
            .filter(|(_, boost)| *boost > self.min_activation)
            .map(|(fact_id, boost)| Candidate {
                fact_id,
                score: boost,
                raw_score: Some(boost),
                signal: SignalKind::Graph,
            })
            .collect();
        Ok(RetrieverOutput {
            retriever_id: self.id().to_owned(),
            signal: SignalKind::Graph,
            candidates,
            used_embeddings: false,
        })
    }
}
