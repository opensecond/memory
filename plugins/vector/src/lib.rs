//! Plug-and-play dense vector embedding client, cosine retriever, and map affinity plugin.

pub mod affinity;
pub mod embed;

use std::sync::Arc;

pub use embed::{EmbedClient, EmbedConfig, cosine_similarity, decode_vector, encode_vector};
use opensecond_memory_sdk::context::{
    Candidate, RecallContext, RetrieverOutput, RetrieverStage, SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder, Retriever};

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

/// Plug-and-play vector retrieval plugin registering [`VectorRetriever`].
#[derive(Debug, Clone, Copy)]
pub struct VectorPlugin {
    /// Minimum cosine similarity threshold.
    pub min_cosine: f64,
}

impl Default for VectorPlugin {
    fn default() -> Self {
        Self { min_cosine: 0.40 }
    }
}

impl MemoryPlugin for VectorPlugin {
    fn id(&self) -> &'static str {
        "vector"
    }

    fn description(&self) -> &'static str {
        "Dense semantic vector retrieval"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder.add_retriever(Arc::new(VectorRetriever::with_min_cosine(self.min_cosine)));
    }
}
