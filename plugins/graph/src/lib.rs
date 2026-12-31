//! Plug-and-play graph expansion plugin (`ConceptGraphRetriever`, ADR-0052 `EntityGraphSubsystem`,
//! and `IterativeBridgeRetriever`).

pub mod entity_graph;
pub mod multihop;

use std::sync::Arc;

pub use entity_graph::{EntityGraphConfig, EntityGraphSubsystem};
pub use multihop::{IterativeBridgeRetriever, extract_bridge_entities_from_passage};
use opensecond_memory_sdk::context::{
    Candidate, RecallContext, RetrieverOutput, RetrieverStage, SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder, Retriever};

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

/// Plug-and-play graph expansion plugin registering `ConceptGraphRetriever`,
/// `EntityGraphSubsystem`, and `IterativeBridgeRetriever`.
#[derive(Debug, Clone, Copy)]
pub struct GraphPlugin {
    /// Whether to attach `EntityGraphSubsystem` and `IterativeBridgeRetriever` in addition to
    /// `ConceptGraphRetriever`.
    pub include_entity_and_bridge: bool,
}

impl Default for GraphPlugin {
    fn default() -> Self {
        Self {
            include_entity_and_bridge: true,
        }
    }
}

impl GraphPlugin {
    /// Lightweight preset registering only [`ConceptGraphRetriever`].
    #[must_use]
    pub const fn concept_only() -> Self {
        Self {
            include_entity_and_bridge: false,
        }
    }
}

impl MemoryPlugin for GraphPlugin {
    fn id(&self) -> &'static str {
        "graph"
    }

    fn description(&self) -> &'static str {
        "ConceptGraph, ADR-0052 lateral-inhibition EntityGraph, and IterativeBridge expansion"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder.add_retriever(Arc::new(ConceptGraphRetriever::default()));
        if self.include_entity_and_bridge {
            let entity_graph = Arc::new(EntityGraphSubsystem::default());
            builder.add_ingest_stage(Arc::clone(&entity_graph) as Arc<dyn IngestStage>);
            builder.add_retriever(entity_graph as Arc<dyn Retriever>);
            builder.add_retriever(Arc::new(IterativeBridgeRetriever::default()));
        }
    }
}
