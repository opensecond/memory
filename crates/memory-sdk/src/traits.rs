//! Plug-and-play plugin trait contracts for `opensecond-memory`.
//!
//! Every cognitive subsystem (lexical, vector, graph, reranker, local 4B consolidator, etc.)
//! implements one or more of these pure traits and registers itself through [`MemoryPlugin`]
//! without ever importing `opensecond-memory-kernel` or sibling plugins.

use std::fmt;
use std::sync::Arc;

use crate::context::{
    AbstentionDecision, ForgetEvent, IngestEvent, ModuleMode, RecallContext, RetrieverOutput,
    RetrieverStage, SignalKind, StoreView,
};
use crate::error::MemoryError;
use crate::types::{EpisodeCard, LivingRollup, RecallHit};

/// Plug-and-play write-time memory subsystem hook.
///
/// Registered stages receive both [`Self::on_remember`] and [`Self::on_forget`] events so
/// derived indexes stay synchronized with core writes and tombstone retractions.
pub trait IngestStage: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"okapi_bm25"`, `"entity_graph"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::context::PipelineManifest`].
    fn description(&self) -> &str;

    /// Invoked after a fact is committed or reinforced inside a Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if the subsystem fails to index the event.
    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError>;

    /// Invoked after a fact is retracted (forgotten) via tombstone.
    ///
    /// Implementations MUST purge any derived state referencing `event.fact_id` so
    /// forgotten memories can never leak back through summaries, graphs, or caches.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if the subsystem fails to purge the retracted fact.
    fn on_forget(&self, _event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        Ok(())
    }
}

/// Plug-and-play read-time candidate generator.
///
/// Primary retrievers run from `(query, query_embedding)` in Stage 1; Expansion retrievers
/// run in Stage 2 using the top primary seeds (e.g. spreading activation across a graph).
pub trait Retriever: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"fts5"`, `"vector"`, `"concept_graph"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::context::PipelineManifest`].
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

/// Plug-and-play rank/score fusion strategy combining outputs from all active retrievers
/// with FSRS-5 retention and pin weighting.
pub trait FusionPolicy: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"adaptive_hybrid"`, `"weighted_rrf"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::context::PipelineManifest`].
    fn description(&self) -> &str;

    /// Fuses multi-retriever candidate sets into a ranked list of [`RecallHit`]s.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on storage lookup failure.
    fn fuse(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        outputs: &[RetrieverOutput],
    ) -> Result<Vec<RecallHit>, MemoryError>;
}

/// Plug-and-play Stage-2 synchronous reranker operating on fused candidate [`RecallHit`]s.
pub trait Reranker: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"passthrough"`, `"lexical_phrase"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::context::PipelineManifest`].
    fn description(&self) -> &str;

    /// Re-scores and/or re-orders fused candidate hits for `ctx`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if reranking fails.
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

/// Plug-and-play final-stage gate deciding whether fused recall hits carry sufficient evidence
/// to answer the query or whether the memory system should explicitly abstain.
pub trait AbstentionGate: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"passthrough"`, `"threshold_gate"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::context::PipelineManifest`].
    fn description(&self) -> &str;

    /// Evaluates ranked recall hits and returns [`AbstentionDecision::Accept`] or
    /// [`AbstentionDecision::Abstain`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if gate evaluation fails.
    fn evaluate(
        &self,
        ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<AbstentionDecision, MemoryError>;
}

/// Default pass-through gate that never abstains.
#[derive(Debug, Clone, Default)]
pub struct PassThroughGate;

impl AbstentionGate for PassThroughGate {
    fn id(&self) -> &'static str {
        "passthrough"
    }

    fn description(&self) -> &'static str {
        "Pass-through abstention gate (always returns ranked hits)"
    }

    fn evaluate(
        &self,
        _ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<AbstentionDecision, MemoryError> {
        Ok(AbstentionDecision::Accept(hits))
    }
}

/// Optional plugin port for hierarchical Level-1/Level-2 consolidation rollups.
///
/// Decouples `opensecond-memory-kernel` from any concrete consolidator implementation.
pub trait RollupProvider: fmt::Debug + Send + Sync {
    /// Stable module identifier matching the plugin's [`IngestStage::id`] so `ModuleMode::Off`
    /// disables rollup injection cleanly.
    fn id(&self) -> &str;

    /// Selects up to `max_rollups` Level-2 [`LivingRollup`]s inside `space` relevant to `query`.
    fn matching_rollups(&self, space: &str, query: &str, max_rollups: usize) -> Vec<LivingRollup>;

    /// Loads persisted Level-1 episode cards and Level-2 living rollups into memory for `space`.
    fn load_persisted(
        &self,
        space: &str,
        episode_cards: Vec<EpisodeCard>,
        living_rollups: Vec<LivingRollup>,
    );
}

/// Mutable registration target passed to [`MemoryPlugin::register`].
#[derive(Debug, Default)]
pub struct PipelineBuilder {
    /// Write-time ingest stages registered by plugins.
    pub ingest_stages: Vec<Arc<dyn IngestStage>>,
    /// Read-time primary & expansion retrievers registered by plugins.
    pub retrievers: Vec<Arc<dyn Retriever>>,
    /// Optional replacement fusion policy.
    pub fusion: Option<Arc<dyn FusionPolicy>>,
    /// Optional replacement Stage-2 reranker.
    pub reranker: Option<Arc<dyn Reranker>>,
    /// Optional replacement abstention gate.
    pub abstention_gate: Option<Arc<dyn AbstentionGate>>,
    /// Optional Level-1/Level-2 rollup provider.
    pub rollup_provider: Option<Arc<dyn RollupProvider>>,
    /// Optional per-module rollout modes.
    pub modes: Vec<(String, ModuleMode)>,
}

impl PipelineBuilder {
    /// Adds a write-time [`IngestStage`] (replacing any existing stage with the same ID).
    pub fn add_ingest_stage(&mut self, stage: Arc<dyn IngestStage>) -> &mut Self {
        self.ingest_stages.retain(|s| s.id() != stage.id());
        self.ingest_stages.push(stage);
        self
    }

    /// Adds a read-time [`Retriever`] (replacing any existing retriever with the same ID).
    pub fn add_retriever(&mut self, retriever: Arc<dyn Retriever>) -> &mut Self {
        self.retrievers.retain(|r| r.id() != retriever.id());
        self.retrievers.push(retriever);
        self
    }

    /// Sets the active [`FusionPolicy`].
    pub fn set_fusion(&mut self, fusion: Arc<dyn FusionPolicy>) -> &mut Self {
        self.fusion = Some(fusion);
        self
    }

    /// Sets the active Stage-2 [`Reranker`].
    pub fn set_reranker(&mut self, reranker: Arc<dyn Reranker>) -> &mut Self {
        self.reranker = Some(reranker);
        self
    }

    /// Sets the active [`AbstentionGate`].
    pub fn set_abstention_gate(&mut self, gate: Arc<dyn AbstentionGate>) -> &mut Self {
        self.abstention_gate = Some(gate);
        self
    }

    /// Sets the active [`RollupProvider`].
    pub fn set_rollup_provider(&mut self, provider: Arc<dyn RollupProvider>) -> &mut Self {
        self.rollup_provider = Some(provider);
        self
    }

    /// Sets a default [`ModuleMode`] for `module_id`.
    pub fn set_mode(&mut self, module_id: impl Into<String>, mode: ModuleMode) -> &mut Self {
        self.modes.push((module_id.into(), mode));
        self
    }
}

/// Umbrella plug-and-play plugin contract implemented by every cognitive plugin crate.
///
/// Registering a plugin with `MemoryKernel::register` wires all of its ingest stages,
/// retrievers, fusion/rerank/abstention hooks, and rollup providers in one call.
pub trait MemoryPlugin: fmt::Debug + Send + Sync + 'static {
    /// Stable unique plugin identifier (e.g. `"lexical"`, `"vector"`, `"graph"`, `"rerank"`, `"model-4b"`).
    fn id(&self) -> &'static str;

    /// Human-readable summary of what this plugin provides.
    fn description(&self) -> &'static str;

    /// Registers this plugin's stages and hooks into `builder`.
    fn register(&self, builder: &mut PipelineBuilder);
}
