//! Plug-and-play modular memory pipeline orchestrating write-time [`IngestStage`]s and
//! read-time [`Retriever`]s, [`FusionPolicy`], [`Reranker`], and [`AbstentionGate`].
//!
//! # Architecture
//!
//! ```text
//! WRITE PATH:  Fact ──▶ Core SQLite + Scope + Tombstones ──▶ [ IngestStage plugins ]
//!
//! READ PATH:   Query ──▶ [ Primary Retrievers ] ──▶ [ Expansion Retrievers ]
//!                    ──▶ [ FusionPolicy ] ──▶ [ Reranker ] ──▶ [ AbstentionGate ] ──▶ Hits
//! ```
//!
//! Every subsystem supports per-module [`ModuleMode`] (`Off | Shadow | Active`) rollout
//! control and mandatory `on_forget` tombstone broadcasting so new memory subsystems
//! (entity-graph extractors, auto-linkers, living persona compilers, cross-encoder rerankers,
//! calibrated abstention gates) plug in cleanly without modifying core storage, CLI, or MCP.

pub mod abstention;
pub mod bm25;
pub mod chunking;
pub mod consolidator;
pub mod context;
pub mod entity_graph;
pub mod episodic;
pub mod extractor;
pub mod fusion;
pub mod ingest;
pub mod intent;
pub mod ledger;
pub mod multihop;
pub mod persona;
pub mod rerank;
pub mod retrievers;
pub mod timeline;
pub mod verifier;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
pub use crate::pipeline::abstention::{AbstentionGate, PassThroughGate, ThresholdAbstentionGate};
pub use crate::pipeline::bm25::OkapiBm25Subsystem;
pub use crate::pipeline::chunking::{
    PackedMemorySnippet, expand_parent_passage, extract_focused_passage,
    format_contradiction_pair_header, format_persona_header, pack_recall_snippets,
    pack_recall_snippets_ranked, split_turn_chunks,
};
pub use crate::pipeline::consolidator::{
    ConsolidationOutput, ConsolidationSubsystem, HttpConsolidator, compile_rollups_from_episodes,
    consolidate_facts_deterministic, scrub_episode_card_for_facts, scrub_rollup_for_facts,
    select_matching_rollups,
};
pub use crate::pipeline::context::{
    AbstentionDecision, Candidate, ForgetEvent, IngestEvent, ModuleMode, RecallContext,
    RetrieverOutput, RetrieverStage, ShadowObservation, SignalKind, StoreView,
};
pub use crate::pipeline::entity_graph::{EntityGraphConfig, EntityGraphSubsystem};
pub use crate::pipeline::episodic::{EpisodeSummary, EpisodicSubsystem};
pub use crate::pipeline::extractor::{
    AtomicFact, ExtractedSession, ExtractorConfig, HttpFactExtractor, parse_extracted_json,
};
pub use crate::pipeline::fusion::{AdaptiveHybridFusion, FusionPolicy, WeightedRrfFusion};
pub use crate::pipeline::ingest::IngestStage;
pub use crate::pipeline::intent::{
    IntentProfile, QueryIntent, classify_query_intent, decompose_query,
};
pub use crate::pipeline::ledger::CategoryLedgerSubsystem;
pub use crate::pipeline::multihop::{
    IterativeBridgeRetriever, extract_bridge_entities_from_passage,
};
pub use crate::pipeline::persona::{PersonaKind, PersonaSignal, PersonaSubsystem};
pub use crate::pipeline::rerank::{
    HttpReranker, PassThroughReranker, RerankConfig, RerankedText, Reranker,
};
pub use crate::pipeline::retrievers::{
    ConceptGraphRetriever, Fts5Retriever, Retriever, VectorRetriever,
};
pub use crate::pipeline::timeline::{BiTemporalTimelineSubsystem, TimelineEntry};
pub use crate::pipeline::verifier::{
    BoundedRecallVerifier, BoundedVerificationConfig, GapSignal, VerificationPlan,
    VerificationQuery, VerificationQueryKind, VerificationTrace, classify_fact_polarity,
    find_contradiction_pair, inspect_recall_sufficiency,
};
use crate::types::{EpisodeCard, LivingRollup, RecallHit};

const MAX_EXPANSION_SEEDS: usize = 8;

/// Public descriptor for one registered pipeline plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDescriptor {
    /// Stable plugin identifier.
    pub id: String,
    /// Human-readable description of what this plugin does.
    pub description: String,
    /// Active rollout mode (`off`, `shadow`, `active`).
    pub mode: ModuleMode,
}

/// Serializable snapshot of every active subsystem currently plugged into a [`MemoryPipeline`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineManifest {
    /// Registered write-time ingest/forget lifecycle plugins.
    pub ingest_stages: Vec<PluginDescriptor>,
    /// Registered Stage-1 primary retrievers.
    pub primary_retrievers: Vec<PluginDescriptor>,
    /// Registered Stage-1b expansion retrievers (e.g. graph spreading activation).
    pub expansion_retrievers: Vec<PluginDescriptor>,
    /// Active rank/score fusion policy.
    pub fusion: PluginDescriptor,
    /// Active Stage-2 reranker.
    pub reranker: PluginDescriptor,
    /// Active final-stage abstention gate.
    pub abstention_gate: PluginDescriptor,
}

/// Result returned by [`MemoryPipeline::execute_recall`].
#[derive(Debug, Clone)]
pub struct PipelineRecallOutcome {
    /// Final ranked recall hits (empty if the abstention gate abstained).
    pub hits: Vec<RecallHit>,
    /// `true` if any active retriever evaluated dense embeddings.
    pub used_embeddings: bool,
    /// `Some(reason)` when the active [`AbstentionGate`] explicitly abstained.
    pub abstained_reason: Option<String>,
    /// Telemetry collected from any subsystems running in [`ModuleMode::Shadow`].
    pub shadow_observations: Vec<ShadowObservation>,
    /// Bounded Step-2 agentic recall verification trace (empty/untriggered on fast path).
    pub verification: VerificationTrace,
}

/// Composable, plug-and-play memory pipeline hosted by [`crate::store::MemoryEngine`].
#[derive(Debug, Clone)]
pub struct MemoryPipeline {
    ingest_stages: Vec<Arc<dyn IngestStage>>,
    retrievers: Vec<Arc<dyn Retriever>>,
    fusion: Arc<dyn FusionPolicy>,
    reranker: Arc<dyn Reranker>,
    abstention_gate: Arc<dyn AbstentionGate>,
    persona_ref: Option<Arc<PersonaSubsystem>>,
    timeline_ref: Option<Arc<BiTemporalTimelineSubsystem>>,
    consolidation_ref: Option<Arc<ConsolidationSubsystem>>,
    verifier: Option<BoundedRecallVerifier>,
    modes: BTreeMap<String, ModuleMode>,
}

impl Default for MemoryPipeline {
    fn default() -> Self {
        Self::default_standard()
    }
}

impl MemoryPipeline {
    /// Builds the standard built-in pipeline:
    /// `Fts5Retriever` + `VectorRetriever` + `ConceptGraphRetriever` ->
    /// `AdaptiveHybridFusion` -> `PassThroughReranker` -> `PassThroughGate`.
    pub fn default_standard() -> Self {
        Self {
            ingest_stages: Vec::new(),
            retrievers: vec![
                Arc::new(Fts5Retriever),
                Arc::new(VectorRetriever::default()),
                Arc::new(ConceptGraphRetriever::default()),
            ],
            fusion: Arc::new(AdaptiveHybridFusion::default()),
            reranker: Arc::new(PassThroughReranker),
            abstention_gate: Arc::new(PassThroughGate),
            persona_ref: None,
            timeline_ref: None,
            consolidation_ref: None,
            verifier: None,
            modes: BTreeMap::new(),
        }
    }

    /// Builds the multi-subsystem cognitive pipeline combining:
    /// - `Fts5Retriever` (SQLite FTS5 BM25)
    /// - `OkapiBm25Subsystem` (full-document Okapi BM25)
    /// - `VectorRetriever` (optional dense embeddings)
    /// - `ConceptGraphRetriever` (explicit `concept_edges` spreading activation)
    /// - `EntityGraphSubsystem` (auto-linked entity/anchor graph with ADR 0052 lateral-inhibition multi-hop spreading)
    /// - `PersonaSubsystem` (Living Persona Compiler for preferences, health, habits, and updates)
    /// - `EpisodicSubsystem` (Hierarchical Episodic Consolidation for participants, dates, and decisions)
    /// - `BiTemporalTimelineSubsystem` (Chronological arc stratification, contradiction-denial surfacing, and latest-seq recency)
    /// - `CategoryLedgerSubsystem` (Zero-loss additive category-indexed fact ledger for hypernym counting & aggregation)
    /// - `ConsolidationSubsystem` (L0→L1→L2 hierarchical episode cards & living rollups for counting, arcs, and contradictions)
    /// - Intent-aware `AdaptiveHybridFusion`
    pub fn multi_subsystem() -> Self {
        let bm25 = Arc::new(OkapiBm25Subsystem::default());
        let entity_graph = Arc::new(EntityGraphSubsystem::default());
        let persona = Arc::new(PersonaSubsystem::default());
        let episodic = Arc::new(EpisodicSubsystem::default());
        let timeline = Arc::new(BiTemporalTimelineSubsystem::default());
        let ledger = Arc::new(CategoryLedgerSubsystem::default());
        let consolidation = Arc::new(ConsolidationSubsystem::default());
        let mut p = Self::default_standard()
            .with_ingest_stage(Arc::clone(&bm25) as Arc<dyn IngestStage>)
            .with_retriever(bm25 as Arc<dyn Retriever>)
            .with_ingest_stage(Arc::clone(&entity_graph) as Arc<dyn IngestStage>)
            .with_retriever(entity_graph as Arc<dyn Retriever>)
            .with_retriever(Arc::new(IterativeBridgeRetriever::default()))
            .with_ingest_stage(Arc::clone(&persona) as Arc<dyn IngestStage>)
            .with_retriever(Arc::clone(&persona) as Arc<dyn Retriever>)
            .with_ingest_stage(Arc::clone(&episodic) as Arc<dyn IngestStage>)
            .with_retriever(episodic as Arc<dyn Retriever>)
            .with_ingest_stage(Arc::clone(&timeline) as Arc<dyn IngestStage>)
            .with_retriever(Arc::clone(&timeline) as Arc<dyn Retriever>)
            .with_ingest_stage(Arc::clone(&ledger) as Arc<dyn IngestStage>)
            .with_retriever(ledger as Arc<dyn Retriever>)
            .with_ingest_stage(Arc::clone(&consolidation) as Arc<dyn IngestStage>)
            .with_retriever(Arc::clone(&consolidation) as Arc<dyn Retriever>);
        p.persona_ref = Some(persona);
        p.timeline_ref = Some(timeline);
        p.consolidation_ref = Some(consolidation);
        p.verifier = Some(BoundedRecallVerifier::default());
        p
    }

    /// Builds the full cognitive [`Self::multi_subsystem`] pipeline with the calibrated
    /// [`ThresholdAbstentionGate`] enabled so unsupported queries cleanly abstain.
    pub fn multi_subsystem_with_abstention() -> Self {
        Self::multi_subsystem()
            .with_abstention_gate(Arc::new(ThresholdAbstentionGate::calibrated()))
    }

    /// Builds an empty pipeline with no retrievers (useful for clean custom assembly).
    pub fn empty() -> Self {
        Self {
            ingest_stages: Vec::new(),
            retrievers: Vec::new(),
            fusion: Arc::new(AdaptiveHybridFusion::default()),
            reranker: Arc::new(PassThroughReranker),
            abstention_gate: Arc::new(PassThroughGate),
            persona_ref: None,
            timeline_ref: None,
            consolidation_ref: None,
            verifier: None,
            modes: BTreeMap::new(),
        }
    }

    /// Returns the compiled living persona signals for `space` if a [`PersonaSubsystem`] is
    /// registered and active in this pipeline (empty otherwise).
    pub fn compiled_persona(&self, space: &str) -> Vec<PersonaSignal> {
        let Some(ref persona) = self.persona_ref else {
            return Vec::new();
        };
        if self.mode(IngestStage::id(persona.as_ref())) == ModuleMode::Off {
            return Vec::new();
        }
        persona.compiled_profile(space)
    }

    /// Returns the Space-isolated stratified chronological timeline arc if a
    /// [`BiTemporalTimelineSubsystem`] is registered and active in this pipeline.
    pub fn timeline_arc(&self, space: &str, max_entries: usize) -> Vec<TimelineEntry> {
        let Some(ref timeline) = self.timeline_ref else {
            return Vec::new();
        };
        if self.mode(IngestStage::id(timeline.as_ref())) == ModuleMode::Off {
            return Vec::new();
        }
        timeline.timeline_arc(space, max_entries)
    }

    /// Returns matching Level-2 [`LivingRollup`]s for `query` inside `space` if a
    /// [`ConsolidationSubsystem`] is registered and active in this pipeline.
    pub fn matching_rollups(
        &self,
        space: &str,
        query: &str,
        max_rollups: usize,
    ) -> Vec<LivingRollup> {
        let Some(ref consolidation) = self.consolidation_ref else {
            return Vec::new();
        };
        if self.mode(IngestStage::id(consolidation.as_ref())) == ModuleMode::Off {
            return Vec::new();
        }
        consolidation.matching_rollups(space, query, max_rollups)
    }

    /// Loads persisted Level-1 episode cards and Level-2 rollups into the active
    /// [`ConsolidationSubsystem`] for `space` (no-op if no consolidator is registered).
    pub fn load_persisted_consolidation(
        &self,
        space: &str,
        episode_cards: Vec<EpisodeCard>,
        living_rollups: Vec<LivingRollup>,
    ) {
        if let Some(ref consolidation) = self.consolidation_ref {
            consolidation.load_persisted(space, episode_cards, living_rollups);
        }
    }

    /// Returns the active [`ModuleMode`] for `module_id` (defaults to [`ModuleMode::Active`]).
    pub fn mode(&self, module_id: &str) -> ModuleMode {
        self.modes
            .get(module_id)
            .copied()
            .unwrap_or(ModuleMode::Active)
    }

    /// Sets the rollout [`ModuleMode`] (`Off | Shadow | Active`) for any subsystem by ID.
    pub fn set_mode(&mut self, module_id: impl Into<String>, mode: ModuleMode) {
        self.modes.insert(module_id.into(), mode);
    }

    /// Sets the rollout [`ModuleMode`] for any subsystem by ID (builder style).
    #[must_use]
    pub fn with_mode(mut self, module_id: impl Into<String>, mode: ModuleMode) -> Self {
        self.set_mode(module_id, mode);
        self
    }

    /// Attaches a bounded Step-2 [`BoundedRecallVerifier`] to this pipeline (builder style).
    #[must_use]
    pub fn with_verifier(mut self, verifier: BoundedRecallVerifier) -> Self {
        self.verifier = Some(verifier);
        self
    }

    /// Registers a write-time [`IngestStage`] plugin (builder style).
    #[must_use]
    pub fn with_ingest_stage(mut self, stage: Arc<dyn IngestStage>) -> Self {
        self.add_ingest_stage(stage);
        self
    }

    /// Registers a write-time [`IngestStage`] plugin (replaces any existing stage with the same ID).
    pub fn add_ingest_stage(&mut self, stage: Arc<dyn IngestStage>) {
        self.ingest_stages.retain(|s| s.id() != stage.id());
        self.ingest_stages.push(stage);
    }

    /// Removes a write-time [`IngestStage`] plugin by ID. Returns `true` if removed.
    pub fn remove_ingest_stage(&mut self, id: &str) -> bool {
        let before = self.ingest_stages.len();
        self.ingest_stages.retain(|s| s.id() != id);
        self.ingest_stages.len() < before
    }

    /// Registers a read-time [`Retriever`] plugin (builder style).
    #[must_use]
    pub fn with_retriever(mut self, retriever: Arc<dyn Retriever>) -> Self {
        self.add_retriever(retriever);
        self
    }

    /// Registers a read-time [`Retriever`] plugin (replaces any existing retriever with the same ID).
    pub fn add_retriever(&mut self, retriever: Arc<dyn Retriever>) {
        self.retrievers.retain(|r| r.id() != retriever.id());
        self.retrievers.push(retriever);
    }

    /// Removes a read-time [`Retriever`] plugin by ID (useful for ablations). Returns `true` if removed.
    pub fn remove_retriever(&mut self, id: &str) -> bool {
        let before = self.retrievers.len();
        self.retrievers.retain(|r| r.id() != id);
        self.retrievers.len() < before
    }

    /// Replaces the active [`FusionPolicy`] (builder style).
    #[must_use]
    pub fn with_fusion(mut self, fusion: Arc<dyn FusionPolicy>) -> Self {
        self.fusion = fusion;
        self
    }

    /// Returns the registered final-stage abstention gate's identifier.
    #[must_use]
    pub fn abstention_gate_id(&self) -> &str {
        self.abstention_gate.id()
    }

    /// Evaluates the registered final-stage abstention gate directly on `hits` (used after async
    /// Stage-2 HTTP reranking so cross-encoder scores inform abstention decisions).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if the gate fails.
    pub fn evaluate_abstention(
        &self,
        ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<AbstentionDecision, MemoryError> {
        self.abstention_gate.evaluate(ctx, hits)
    }

    /// Replaces the active [`FusionPolicy`].
    pub fn set_fusion(&mut self, fusion: Arc<dyn FusionPolicy>) {
        self.fusion = fusion;
    }

    /// Replaces the active Stage-2 [`Reranker`] (builder style).
    #[must_use]
    pub fn with_reranker(mut self, reranker: Arc<dyn Reranker>) -> Self {
        self.reranker = reranker;
        self
    }

    /// Replaces the active Stage-2 [`Reranker`].
    pub fn set_reranker(&mut self, reranker: Arc<dyn Reranker>) {
        self.reranker = reranker;
    }

    /// Replaces the active [`AbstentionGate`] (builder style).
    #[must_use]
    pub fn with_abstention_gate(mut self, gate: Arc<dyn AbstentionGate>) -> Self {
        self.abstention_gate = gate;
        self
    }

    /// Replaces the active [`AbstentionGate`].
    pub fn set_abstention_gate(&mut self, gate: Arc<dyn AbstentionGate>) {
        self.abstention_gate = gate;
    }

    /// Returns a serializable [`PipelineManifest`] listing every registered subsystem and its mode.
    pub fn manifest(&self) -> PipelineManifest {
        let ingest_stages = self
            .ingest_stages
            .iter()
            .map(|s| PluginDescriptor {
                id: s.id().to_owned(),
                description: s.description().to_owned(),
                mode: self.mode(s.id()),
            })
            .collect();
        let primary_retrievers = self
            .retrievers
            .iter()
            .filter(|r| r.stage() == RetrieverStage::Primary)
            .map(|r| PluginDescriptor {
                id: r.id().to_owned(),
                description: r.description().to_owned(),
                mode: self.mode(r.id()),
            })
            .collect();
        let expansion_retrievers = self
            .retrievers
            .iter()
            .filter(|r| r.stage() == RetrieverStage::Expansion)
            .map(|r| PluginDescriptor {
                id: r.id().to_owned(),
                description: r.description().to_owned(),
                mode: self.mode(r.id()),
            })
            .collect();
        PipelineManifest {
            ingest_stages,
            primary_retrievers,
            expansion_retrievers,
            fusion: PluginDescriptor {
                id: self.fusion.id().to_owned(),
                description: self.fusion.description().to_owned(),
                mode: ModuleMode::Active,
            },
            reranker: PluginDescriptor {
                id: self.reranker.id().to_owned(),
                description: self.reranker.description().to_owned(),
                mode: self.mode(self.reranker.id()),
            },
            abstention_gate: PluginDescriptor {
                id: self.abstention_gate.id().to_owned(),
                description: self.abstention_gate.description().to_owned(),
                mode: self.mode(self.abstention_gate.id()),
            },
        }
    }

    /// Broadcasts a committed remember/reinforce event to every non-`Off` [`IngestStage`].
    ///
    /// # Errors
    ///
    /// Propagates the first [`MemoryError`] returned by any registered stage.
    pub fn notify_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        for stage in &self.ingest_stages {
            if self.mode(stage.id()) == ModuleMode::Off {
                continue;
            }
            stage.on_remember(event)?;
        }
        Ok(())
    }

    /// Broadcasts a tombstone retraction event to EVERY registered [`IngestStage`] regardless
    /// of rollout mode so forgotten memories can never remain cached in dormant subsystems.
    ///
    /// # Errors
    ///
    /// Propagates the first [`MemoryError`] returned by any registered stage.
    pub fn notify_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        for stage in &self.ingest_stages {
            stage.on_forget(event)?;
        }
        Ok(())
    }

    /// Executes the full read-path pipeline:
    /// Primary Retrievers -> Expansion Retrievers -> Fusion -> Reranker -> Truncate -> `AbstentionGate`.
    ///
    /// # Errors
    ///
    /// Propagates any [`MemoryError`] raised by an active or shadowed subsystem.
    #[allow(clippy::too_many_lines)]
    pub fn execute_recall(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
    ) -> Result<PipelineRecallOutcome, MemoryError> {
        let mut outputs: Vec<RetrieverOutput> = Vec::with_capacity(self.retrievers.len());
        let mut shadow_observations: Vec<ShadowObservation> = Vec::new();
        let mut used_embeddings = false;

        // 1. Primary candidate generation (with automatic zero-I/O sub-query fan-out for
        //    compound / multi-session queries so every sub-topic is represented).
        let sub_queries = decompose_query(ctx.query);
        for retriever in self
            .retrievers
            .iter()
            .filter(|r| r.stage() == RetrieverStage::Primary)
        {
            match self.mode(retriever.id()) {
                ModuleMode::Off => {}
                ModuleMode::Shadow => {
                    let out = retriever.retrieve(ctx, store, &[])?;
                    shadow_observations.push(ShadowObservation {
                        module_id: retriever.id().to_owned(),
                        slot: "primary_retriever".to_owned(),
                        item_count: out.candidates.len(),
                        note: None,
                    });
                }
                ModuleMode::Active => {
                    let mut out = retriever.retrieve(ctx, store, &[])?;
                    if out.used_embeddings {
                        used_embeddings = true;
                    }
                    // For lexical retrievers on compound queries, fan out over decomposed sub-queries
                    // and merge highest score per fact so multi-session clauses never miss a sub-topic.
                    if retriever.signal() == SignalKind::Lexical && !sub_queries.is_empty() {
                        let mut merged: BTreeMap<String, crate::pipeline::context::Candidate> =
                            BTreeMap::new();
                        for c in out.candidates {
                            merged.insert(c.fact_id.clone(), c);
                        }
                        for sq in &sub_queries {
                            let sub_ctx = RecallContext {
                                query: sq.as_str(),
                                query_embedding: None,
                                ..ctx.clone()
                            };
                            if let Ok(sub_out) = retriever.retrieve(&sub_ctx, store, &[]) {
                                for mut sc in sub_out.candidates {
                                    // Slightly damp sub-query hits (0.88x) so full-query exact hits stay #1.
                                    sc.score *= 0.88;
                                    merged
                                        .entry(sc.fact_id.clone())
                                        .and_modify(|existing| {
                                            if sc.score > existing.score {
                                                existing.score = sc.score;
                                            }
                                        })
                                        .or_insert(sc);
                                }
                            }
                        }
                        out.candidates = merged.into_values().collect();
                    }
                    outputs.push(out);
                }
            }
        }

        // 2. Build top primary seed scores for Expansion retrievers (e.g. graph spreading).
        let seeds = compute_expansion_seeds(&outputs);

        // 3. Expansion retrievers (e.g. concept-graph spreading activation).
        for retriever in self
            .retrievers
            .iter()
            .filter(|r| r.stage() == RetrieverStage::Expansion)
        {
            match self.mode(retriever.id()) {
                ModuleMode::Off => {}
                ModuleMode::Shadow => {
                    let out = retriever.retrieve(ctx, store, &seeds)?;
                    shadow_observations.push(ShadowObservation {
                        module_id: retriever.id().to_owned(),
                        slot: "expansion_retriever".to_owned(),
                        item_count: out.candidates.len(),
                        note: None,
                    });
                }
                ModuleMode::Active => {
                    let out = retriever.retrieve(ctx, store, &seeds)?;
                    if out.used_embeddings {
                        used_embeddings = true;
                    }
                    outputs.push(out);
                }
            }
        }

        // 4. Fuse multi-retriever candidates with FSRS-5 retention.
        let mut fused = self.fusion.fuse(ctx, store, &outputs)?;

        // 4b. Bounded Step-2 Agentic Recall Verification (`Reflect -> Re-query -> Verify`):
        //     zero extra work on clear ~80% fast-path queries; max 1 extra round (<=2 targeted
        //     Space-scoped micro-queries) when an evidence gap or one-sided contradiction fires.
        let verification = if let Some(ref verifier) = self.verifier {
            match self.mode(verifier.id()) {
                ModuleMode::Off => VerificationTrace::default(),
                ModuleMode::Shadow => {
                    let plan = inspect_recall_sufficiency(ctx.query, &fused, verifier.config);
                    if plan.triggered {
                        shadow_observations.push(ShadowObservation {
                            module_id: verifier.id().to_owned(),
                            slot: "agentic_verifier".to_owned(),
                            item_count: plan.micro_queries.len(),
                            note: Some(format!("signals={:?}", plan.signals)),
                        });
                    }
                    VerificationTrace::default()
                }
                ModuleMode::Active => verifier.verify_and_augment(ctx, store, &mut fused)?,
            }
        } else {
            VerificationTrace::default()
        };

        // 5. Stage-2 reranking.
        let mut reranked = match self.mode(self.reranker.id()) {
            ModuleMode::Off => fused,
            ModuleMode::Shadow => {
                let shadow_hits = self.reranker.rerank(ctx, fused.clone())?;
                shadow_observations.push(ShadowObservation {
                    module_id: self.reranker.id().to_owned(),
                    slot: "reranker".to_owned(),
                    item_count: shadow_hits.len(),
                    note: shadow_hits.first().map(|h| format!("top={}", h.fact.id)),
                });
                fused
            }
            ModuleMode::Active => self.reranker.rerank(ctx, fused)?,
        };
        reranked.truncate(ctx.limit);

        // 6. Final-stage abstention gate.
        match self.mode(self.abstention_gate.id()) {
            ModuleMode::Off => Ok(PipelineRecallOutcome {
                hits: reranked,
                used_embeddings,
                abstained_reason: None,
                shadow_observations,
                verification,
            }),
            ModuleMode::Shadow => {
                let decision = self.abstention_gate.evaluate(ctx, reranked.clone())?;
                let note = match &decision {
                    AbstentionDecision::Accept(h) => Some(format!("accept({})", h.len())),
                    AbstentionDecision::Abstain { reason } => Some(format!("abstain: {reason}")),
                };
                shadow_observations.push(ShadowObservation {
                    module_id: self.abstention_gate.id().to_owned(),
                    slot: "abstention_gate".to_owned(),
                    item_count: reranked.len(),
                    note,
                });
                Ok(PipelineRecallOutcome {
                    hits: reranked,
                    used_embeddings,
                    abstained_reason: None,
                    shadow_observations,
                    verification,
                })
            }
            ModuleMode::Active => match self.abstention_gate.evaluate(ctx, reranked)? {
                AbstentionDecision::Accept(hits) => Ok(PipelineRecallOutcome {
                    hits,
                    used_embeddings,
                    abstained_reason: None,
                    shadow_observations,
                    verification,
                }),
                AbstentionDecision::Abstain { reason } => Ok(PipelineRecallOutcome {
                    hits: Vec::new(),
                    used_embeddings,
                    abstained_reason: Some(reason),
                    shadow_observations,
                    verification,
                }),
            },
        }
    }
}

fn compute_expansion_seeds(outputs: &[RetrieverOutput]) -> Vec<(String, f64)> {
    let mut seed_map: BTreeMap<String, f64> = BTreeMap::new();
    for out in outputs {
        for cand in &out.candidates {
            if cand.signal == SignalKind::Semantic && cand.score < 0.40 {
                continue;
            }
            let entry = seed_map.entry(cand.fact_id.clone()).or_insert(0.0);
            *entry = (*entry + cand.score.max(0.0)).min(1.5);
        }
    }
    let mut seeds: Vec<(String, f64)> = seed_map.into_iter().collect();
    seeds.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    seeds.truncate(MAX_EXPANSION_SEEDS);
    seeds
}
