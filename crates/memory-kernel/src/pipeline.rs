//! Zero-plugin [`MemoryKernel`] orchestrator coordinating write-time [`IngestStage`]s and
//! read-time [`Retriever`]s, [`FusionPolicy`], [`Reranker`], [`AbstentionGate`], and
//! optional [`RollupProvider`] plugins strictly through [`opensecond_memory_sdk`] traits.

use std::collections::BTreeMap;
use std::sync::Arc;

use opensecond_memory_sdk::context::{
    AbstentionDecision, BoundedVerificationConfig, Candidate, ForgetEvent, IngestEvent, ModuleMode,
    PipelineManifest, PipelineRecallOutcome, PluginDescriptor, RecallContext, RetrieverOutput,
    RetrieverStage, ShadowObservation, SignalKind, StoreView, VerificationTrace,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::intent::decompose_query;
use opensecond_memory_sdk::traits::{
    AbstentionGate, FusionPolicy, IngestStage, MemoryPlugin, PassThroughGate, PassThroughReranker,
    PipelineBuilder, Reranker, Retriever, RollupProvider,
};
use opensecond_memory_sdk::types::{EpisodeCard, FactStatus, LivingRollup, RecallHit};

const MAX_EXPANSION_SEEDS: usize = 8;

/// Minimal zero-plugin fallback [`FusionPolicy`] used by [`MemoryKernel::empty`] so the
/// microkernel boots and executes recall cleanly even with **0** plugins registered.
#[derive(Debug, Clone, Default)]
pub struct BaselineFusion;

impl FusionPolicy for BaselineFusion {
    fn id(&self) -> &'static str {
        "baseline_fusion"
    }

    fn description(&self) -> &'static str {
        "Zero-plugin kernel baseline fusion (orders candidates by highest score and FSRS-5 retention)"
    }

    fn fuse(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        outputs: &[RetrieverOutput],
    ) -> Result<Vec<RecallHit>, MemoryError> {
        let mut best: BTreeMap<String, (f64, f64, f64, Option<f64>)> = BTreeMap::new();
        for out in outputs {
            for cand in &out.candidates {
                let entry = best
                    .entry(cand.fact_id.clone())
                    .or_insert((0.0, 0.0, 0.0, None));
                entry.0 = entry.0.max(cand.score.max(0.0));
                match cand.signal {
                    SignalKind::Lexical => entry.1 = entry.1.max(cand.score.max(0.0)),
                    SignalKind::Graph => entry.2 = entry.2.max(cand.score.max(0.0)),
                    SignalKind::Semantic => {
                        entry.3 = Some(entry.3.map_or(cand.score, |v| v.max(cand.score)));
                    }
                    SignalKind::Custom => {}
                }
            }
        }
        if best.is_empty() {
            for fact_id in store.recent_fact_ids(ctx.space, ctx.limit, ctx.include_superseded)? {
                best.entry(fact_id).or_insert((0.1, 0.0, 0.0, None));
            }
        }
        let mut hits = Vec::with_capacity(best.len());
        for (fact_id, (score, lex, graph, emb)) in best {
            let Some(fact) = store.get_fact(ctx.space, &fact_id)? else {
                continue;
            };
            if !ctx.include_superseded
                && !matches!(fact.status, FactStatus::Active | FactStatus::Contested)
            {
                continue;
            }
            let (ret, health) = store.retention_for(ctx.space, &fact_id, ctx.now_secs)?;
            let ret_mult = 0.88 + 0.12 * ret.unwrap_or(1.0);
            let pin_bonus = if fact.pinned { 0.10 } else { 0.0 };
            hits.push(RecallHit {
                fact,
                score: score * ret_mult + pin_bonus,
                lexical_score: lex,
                graph_activation: graph,
                embedding_score: emb,
                retrievability: ret,
                health,
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.fact.id.cmp(&b.fact.id))
        });
        Ok(hits)
    }
}

/// Composable, plug-and-play microkernel pipeline holding **zero** concrete plugin types.
///
/// Every subsystem plugs in via [`MemoryPlugin`] or the typed slot methods, supports live
/// [`ModuleMode`] (`Off | Shadow | Active`) switching, and receives mandatory `on_forget`
/// tombstone broadcasts.
#[derive(Debug, Clone)]
pub struct MemoryKernel {
    ingest_stages: Vec<Arc<dyn IngestStage>>,
    retrievers: Vec<Arc<dyn Retriever>>,
    fusion: Arc<dyn FusionPolicy>,
    reranker: Arc<dyn Reranker>,
    abstention_gate: Arc<dyn AbstentionGate>,
    rollup_provider: Option<Arc<dyn RollupProvider>>,
    verification_config: BoundedVerificationConfig,
    modes: BTreeMap<String, ModuleMode>,
}

impl Default for MemoryKernel {
    fn default() -> Self {
        Self::empty()
    }
}

impl MemoryKernel {
    /// Builds an empty microkernel with **0** plugins registered (only [`BaselineFusion`],
    /// [`PassThroughReranker`], and [`PassThroughGate`]).
    pub fn empty() -> Self {
        Self {
            ingest_stages: Vec::new(),
            retrievers: Vec::new(),
            fusion: Arc::new(BaselineFusion),
            reranker: Arc::new(PassThroughReranker),
            abstention_gate: Arc::new(PassThroughGate),
            rollup_provider: None,
            verification_config: BoundedVerificationConfig::default(),
            modes: BTreeMap::new(),
        }
    }

    /// Registers a plug-and-play [`MemoryPlugin`] crate, installing all of its stages,
    /// retrievers, fusion/reranker/abstention policies, and rollup providers.
    pub fn register_plugin(&mut self, plugin: &impl MemoryPlugin) -> &mut Self {
        let mut builder = PipelineBuilder::default();
        plugin.register(&mut builder);
        for stage in builder.ingest_stages {
            self.add_ingest_stage(stage);
        }
        for retriever in builder.retrievers {
            self.add_retriever(retriever);
        }
        if let Some(fusion) = builder.fusion {
            self.fusion = fusion;
        }
        if let Some(reranker) = builder.reranker {
            self.reranker = reranker;
        }
        if let Some(gate) = builder.abstention_gate {
            self.abstention_gate = gate;
        }
        if let Some(provider) = builder.rollup_provider {
            self.rollup_provider = Some(provider);
        }
        for (id, mode) in builder.modes {
            self.modes.insert(id, mode);
        }
        self
    }

    /// Registers a [`MemoryPlugin`] (builder style).
    #[must_use]
    pub fn with_plugin(mut self, plugin: &impl MemoryPlugin) -> Self {
        self.register_plugin(plugin);
        self
    }

    /// Registers an optional Level-1/Level-2 [`RollupProvider`] (builder style).
    #[must_use]
    pub fn with_rollup_provider(mut self, provider: Arc<dyn RollupProvider>) -> Self {
        self.rollup_provider = Some(provider);
        self
    }

    /// Replaces the active [`RollupProvider`].
    pub fn set_rollup_provider(&mut self, provider: Option<Arc<dyn RollupProvider>>) {
        self.rollup_provider = provider;
    }

    /// Returns matching Level-2 [`LivingRollup`]s for `query` inside `space` if a
    /// [`RollupProvider`] is registered and active.
    pub fn matching_rollups(
        &self,
        space: &str,
        query: &str,
        max_rollups: usize,
    ) -> Vec<LivingRollup> {
        let Some(ref provider) = self.rollup_provider else {
            return Vec::new();
        };
        if self.mode(provider.id()) == ModuleMode::Off {
            return Vec::new();
        }
        provider.matching_rollups(space, query, max_rollups)
    }

    /// Loads persisted Level-1 episode cards and Level-2 rollups into the active
    /// [`RollupProvider`] for `space` (no-op if none is registered).
    pub fn load_persisted_consolidation(
        &self,
        space: &str,
        episode_cards: Vec<EpisodeCard>,
        living_rollups: Vec<LivingRollup>,
    ) {
        if let Some(ref provider) = self.rollup_provider {
            provider.load_persisted(space, episode_cards, living_rollups);
        }
    }

    /// Returns the bounded Step-2 recall-gate verification configuration.
    #[must_use]
    pub const fn verification_config(&self) -> BoundedVerificationConfig {
        self.verification_config
    }

    /// Updates the bounded Step-2 recall-gate verification configuration (builder style).
    #[must_use]
    pub const fn with_verification_config(mut self, config: BoundedVerificationConfig) -> Self {
        self.verification_config = config;
        self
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

    /// Removes a read-time [`Retriever`] plugin by ID. Returns `true` if removed.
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

    /// Returns the registered final-stage abstention gate's identifier.
    #[must_use]
    pub fn abstention_gate_id(&self) -> &str {
        self.abstention_gate.id()
    }

    /// Evaluates the registered final-stage abstention gate directly on `hits`.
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
                    if retriever.signal() == SignalKind::Lexical && !sub_queries.is_empty() {
                        let mut merged: BTreeMap<String, Candidate> = BTreeMap::new();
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

        let seeds = compute_expansion_seeds(&outputs);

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

        let fused = self.fusion.fuse(ctx, store, &outputs)?;
        let verification = VerificationTrace::default();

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
