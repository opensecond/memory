//! Backward-compatible composition facade re-exporting [`opensecond_memory_sdk`],
//! [`opensecond_memory_kernel`], and the plug-and-play `plugins/*` crates under the
//! canonical `opensecond_memory::pipeline::*` paths.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

pub use opensecond_memory_kernel::{BaselineFusion, MemoryKernel};
pub use opensecond_memory_plugin_graph::{
    ConceptGraphRetriever, EntityGraphConfig, EntityGraphSubsystem, GraphPlugin,
    IterativeBridgeRetriever, entity_graph, extract_bridge_entities_from_passage, multihop,
};
pub use opensecond_memory_plugin_lexical::{
    Fts5Retriever, LexicalPlugin, OkapiBm25Subsystem, bm25,
};
pub use opensecond_memory_plugin_model_4b::{
    AtomicFact, ConsolidationOutput, ConsolidationSubsystem, DEFAULT_MEMORY_MODEL, EpistemicKind,
    ExtractedSession, ExtractorConfig, HttpConsolidator, HttpFactExtractor, HttpMemoryModel,
    MemoryModelConfig, Model4bPlugin, ObservedEvent, ObservedSession, RecallGateDecision,
    apply_recall_gate_hop, compile_rollups_from_episodes, consolidate_facts_deterministic,
    consolidator, extractor, memory_model, parse_extracted_json, parse_or_salvage_observe_json,
    parse_recall_gate_json, scrub_episode_card_for_facts, scrub_rollup_for_facts,
    select_matching_rollups, verifier,
};
pub use opensecond_memory_plugin_rerank::{
    AdaptiveHybridFusion, HttpReranker, RerankConfig, RerankPlugin, RerankedText,
    ThresholdAbstentionGate, WeightedRrfFusion, abstention, fusion, rerank,
};
pub use opensecond_memory_plugin_vector::{VectorPlugin, VectorRetriever};
pub use opensecond_memory_sdk::chunking::{
    self, PackedMemorySnippet, expand_parent_passage, extract_focused_passage,
    pack_recall_snippets, split_turn_chunks,
};
pub use opensecond_memory_sdk::context::{
    self, AbstentionDecision, BoundedVerificationConfig, Candidate, ForgetEvent, IngestEvent,
    ModuleMode, PipelineManifest, PipelineRecallOutcome, PluginDescriptor, RecallContext,
    RecallGateMode, RetrieverOutput, RetrieverStage, ShadowObservation, SignalKind, StoreView,
    VerificationTrace,
};
pub use opensecond_memory_sdk::intent::{
    self, IntentProfile, QueryIntent, classify_query_intent, decompose_query,
};
pub use opensecond_memory_sdk::traits::{
    AbstentionGate, FusionPolicy, IngestStage, MemoryPlugin, PassThroughGate, PassThroughReranker,
    PipelineBuilder, Reranker, Retriever, RollupProvider,
};

/// Re-exported write-time ingest trait module for path compatibility.
pub mod ingest {
    pub use opensecond_memory_sdk::traits::IngestStage;
}

/// Re-exported built-in retrievers module for path compatibility.
pub mod retrievers {
    pub use opensecond_memory_plugin_graph::ConceptGraphRetriever;
    pub use opensecond_memory_plugin_lexical::Fts5Retriever;
    pub use opensecond_memory_plugin_vector::VectorRetriever;
    pub use opensecond_memory_sdk::traits::Retriever;
}

/// Composed plug-and-play [`MemoryKernel`] wrapper providing preset constructors
/// (`default_standard`, `multi_subsystem`, `multi_subsystem_with_abstention`, `empty`)
/// built cleanly from the independent `plugins/*` crates.
#[derive(Debug, Clone)]
pub struct MemoryPipeline(pub MemoryKernel);

impl Default for MemoryPipeline {
    fn default() -> Self {
        Self::default_standard()
    }
}

impl Deref for MemoryPipeline {
    type Target = MemoryKernel;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for MemoryPipeline {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl From<MemoryKernel> for MemoryPipeline {
    fn from(kernel: MemoryKernel) -> Self {
        Self(kernel)
    }
}

impl MemoryPipeline {
    /// Builds the standard built-in pipeline by composing `LexicalPlugin::fts5_only`,
    /// `VectorPlugin`, `GraphPlugin::concept_only`, and `RerankPlugin`.
    pub fn default_standard() -> Self {
        let kernel = MemoryKernel::empty()
            .with_plugin(&LexicalPlugin::fts5_only())
            .with_plugin(&VectorPlugin::default())
            .with_plugin(&GraphPlugin::concept_only())
            .with_plugin(&RerankPlugin::default());
        Self(kernel)
    }

    /// Builds the full cognitive multi-subsystem pipeline by composing all 5 plug-and-play
    /// crates (`LexicalPlugin`, `VectorPlugin`, `GraphPlugin`, `RerankPlugin`, `Model4bPlugin`).
    pub fn multi_subsystem() -> Self {
        let kernel = MemoryKernel::empty()
            .with_plugin(&LexicalPlugin::default())
            .with_plugin(&VectorPlugin::default())
            .with_plugin(&GraphPlugin::default())
            .with_plugin(&RerankPlugin::default())
            .with_plugin(&Model4bPlugin);
        Self(kernel)
    }

    /// Builds [`Self::multi_subsystem`] with the calibrated [`ThresholdAbstentionGate`] enabled.
    pub fn multi_subsystem_with_abstention() -> Self {
        Self::multi_subsystem()
            .with_abstention_gate(Arc::new(ThresholdAbstentionGate::calibrated()))
    }

    /// Builds an empty zero-plugin pipeline (using [`AdaptiveHybridFusion`],
    /// [`PassThroughReranker`], and [`PassThroughGate`]).
    pub fn empty() -> Self {
        Self(MemoryKernel::empty().with_fusion(Arc::new(AdaptiveHybridFusion::default())))
    }

    /// Registers a plug-and-play [`MemoryPlugin`] (builder style).
    #[must_use]
    pub fn with_plugin(mut self, plugin: &impl MemoryPlugin) -> Self {
        self.0.register_plugin(plugin);
        self
    }

    /// Updates the bounded Step-2 recall-gate verification configuration (builder style).
    #[must_use]
    pub fn with_verification_config(mut self, config: BoundedVerificationConfig) -> Self {
        self.0 = self.0.with_verification_config(config);
        self
    }

    /// Sets the rollout [`ModuleMode`] for any subsystem by ID (builder style).
    #[must_use]
    pub fn with_mode(mut self, module_id: impl Into<String>, mode: ModuleMode) -> Self {
        self.0.set_mode(module_id, mode);
        self
    }

    /// Registers a write-time [`IngestStage`] plugin (builder style).
    #[must_use]
    pub fn with_ingest_stage(mut self, stage: Arc<dyn IngestStage>) -> Self {
        self.0.add_ingest_stage(stage);
        self
    }

    /// Registers a read-time [`Retriever`] plugin (builder style).
    #[must_use]
    pub fn with_retriever(mut self, retriever: Arc<dyn Retriever>) -> Self {
        self.0.add_retriever(retriever);
        self
    }

    /// Replaces the active [`FusionPolicy`] (builder style).
    #[must_use]
    pub fn with_fusion(mut self, fusion: Arc<dyn FusionPolicy>) -> Self {
        self.0.set_fusion(fusion);
        self
    }

    /// Replaces the active Stage-2 [`Reranker`] (builder style).
    #[must_use]
    pub fn with_reranker(mut self, reranker: Arc<dyn Reranker>) -> Self {
        self.0.set_reranker(reranker);
        self
    }

    /// Replaces the active [`AbstentionGate`] (builder style).
    #[must_use]
    pub fn with_abstention_gate(mut self, gate: Arc<dyn AbstentionGate>) -> Self {
        self.0.set_abstention_gate(gate);
        self
    }
}
