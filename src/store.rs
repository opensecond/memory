//! Unified local SQLite memory engine combining `opensecond-scope`, `opensecond-ground`,
//! `opensecond-revision`, `opensecond-mnemonic`, FTS5 BM25 search, lessons/corrections,
//! and optional local HTTP embeddings.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use opensecond_mnemonic::{
    Concept, ConceptLink, ConceptState, Parameters, QueuePolicy, SECONDS_PER_DAY, SourceRef,
    Timestamp as MnemonicTimestamp, queue,
};
use rusqlite::{Connection, OptionalExtension, params};

use crate::affinity::{
    AffinityBasis, AffinityView, MAX_AFFINITY_ITEMS, embedding_pairs, word_pairs,
};
use crate::cognition::{SpaceCognition, SpaceCognitionSnapshot};
use crate::embed::{EmbedClient, EmbedConfig, cosine_similarity, decode_vector, encode_vector};
use crate::error::MemoryError;
use crate::mnemonic::{
    adjusted_confidence_after_feedback, apply_review, build_graph_view, compute_utility_stats,
    evaluate_retention, feedback_to_fsrs_rating, health_str, initial_review, link_kind_str,
    make_concept_state, parse_link_kind, parse_review_outcome, spreading_activation,
};
use crate::pipeline::abstention::AbstentionGate;
use crate::pipeline::consolidator::{
    ConsolidationOutput, consolidate_facts_deterministic, scrub_episode_card_for_facts,
    scrub_rollup_for_facts, select_matching_rollups,
};
use crate::pipeline::context::{ForgetEvent, IngestEvent, ModuleMode, RecallContext, StoreView};
use crate::pipeline::extractor::{ExtractorConfig, HttpFactExtractor};
use crate::pipeline::fusion::FusionPolicy;
use crate::pipeline::ingest::IngestStage;
use crate::pipeline::memory_model::{HttpMemoryModel, MemoryModelConfig};
use crate::pipeline::rerank::{HttpReranker, RerankConfig, Reranker};
use crate::pipeline::retrievers::Retriever;
use crate::pipeline::verifier::apply_recall_gate_hop;
use crate::pipeline::{MemoryPipeline, PipelineManifest, PipelineRecallOutcome};
use crate::procedural::{is_structured_playbook, normalize_env_tags};
use crate::schema::init_connection;
use crate::space::AccessPolicy;
use crate::types::{
    AuthorityTier, ConceptEdgeView, ConceptNodeView, ConflictView, ConsolidationCursor,
    ConsolidationReport, EpisodeCard, EpisodeItem, FactFeedbackItemResult, FactRecord, FactStatus,
    FactTrail, FactUtilityStats, FeedbackOutcome, FeedbackReceipt, FeedbackRequest, ForgetReceipt,
    ForgetRequest, GraphLinkRequest, GraphUpsertConceptRequest, GraphView, LessonRecord,
    LessonStatus, LivingRollup, LogLessonRequest, MemoryStats, PlaybookMatch, PlaybookOutcome,
    ProfileView, RecallHit, RecallRequest, RecallResponse, RememberReceipt, RememberRequest,
    RetentionItemView, RetentionReviewReceipt, RevisionHistoryEntry, RollupKind, RollupsView,
    SpaceSummary,
};

trait SqliteResultExt<T> {
    fn db(self) -> Result<T, MemoryError>;
}

impl<T> SqliteResultExt<T> for Result<T, rusqlite::Error> {
    fn db(self) -> Result<T, MemoryError> {
        self.map_err(|e| MemoryError::Storage(e.to_string()))
    }
}

/// Most facts one listing returns per Space.
pub const MAX_LISTED_FACTS: usize = 5_000;

const MEMORY_ENABLED_META_KEY: &str = "memory_enabled";
const MAX_AUTO_REINFORCE: usize = 5;
const DEFAULT_MAX_PROFILE_TOKENS: usize = 1500;

/// Returns current Unix timestamp in seconds.
pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// One active fact missing an embedding vector for the currently configured embedding model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEmbeddingFact {
    /// Fact identifier.
    pub fact_id: String,
    /// Owning Space name.
    pub space: String,
    /// Preformatted text passed to the embedding endpoint.
    pub text: String,
}

/// Summary returned by [`MemoryEngine::backfill_embeddings`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EmbeddingBackfillReport {
    /// Number of previously unembedded active facts that now have vectors.
    pub embedded: usize,
    /// Number of facts whose embedding requests failed.
    pub failed: usize,
    /// Active facts still missing embeddings after this pass.
    pub remaining: usize,
}

/// Core local-first memory engine backed by SQLite WAL + FTS5 and a plug-and-play
/// [`MemoryPipeline`].
#[derive(Debug)]
pub struct MemoryEngine {
    conn: Connection,
    policy: AccessPolicy,
    embed: Option<EmbedClient>,
    params: Parameters,
    queue_policy: QueuePolicy,
    db_path: Option<PathBuf>,
    cognition_cache: RefCell<BTreeMap<String, SpaceCognition>>,
    dirty_cognition: RefCell<BTreeMap<String, i64>>,
    deferred_cognition_flush: bool,
    pipeline: MemoryPipeline,
    http_reranker: Option<HttpReranker>,
    http_extractor: Option<HttpFactExtractor>,
    memory_model: Option<HttpMemoryModel>,
}

impl Drop for MemoryEngine {
    fn drop(&mut self) {
        let _ = self.flush_cognition();
    }
}

impl MemoryEngine {
    /// Opens (or creates) a SQLite-backed memory database at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Io`], [`MemoryError::Storage`], or [`MemoryError::Embedding`].
    pub fn open(
        path: impl AsRef<Path>,
        policy: AccessPolicy,
        embed_cfg: Option<EmbedConfig>,
    ) -> Result<Self, MemoryError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&path).db()?;
        init_connection(&conn)?;
        let embed = embed_cfg.map(EmbedClient::new).transpose()?;
        Ok(Self {
            conn,
            policy,
            embed,
            params: Parameters::default(),
            queue_policy: QueuePolicy::default(),
            db_path: Some(path),
            cognition_cache: RefCell::new(BTreeMap::new()),
            dirty_cognition: RefCell::new(BTreeMap::new()),
            deferred_cognition_flush: false,
            pipeline: MemoryPipeline::default_standard(),
            http_reranker: None,
            http_extractor: None,
            memory_model: None,
        })
    }

    /// Opens an isolated in-memory SQLite database (useful for tests).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] or [`MemoryError::Embedding`].
    pub fn open_in_memory(
        policy: AccessPolicy,
        embed_cfg: Option<EmbedConfig>,
    ) -> Result<Self, MemoryError> {
        let conn = Connection::open_in_memory().db()?;
        init_connection(&conn)?;
        let embed = embed_cfg.map(EmbedClient::new).transpose()?;
        Ok(Self {
            conn,
            policy,
            embed,
            params: Parameters::default(),
            queue_policy: QueuePolicy::default(),
            db_path: None,
            cognition_cache: RefCell::new(BTreeMap::new()),
            dirty_cognition: RefCell::new(BTreeMap::new()),
            deferred_cognition_flush: true,
            pipeline: MemoryPipeline::default_standard(),
            http_reranker: None,
            http_extractor: None,
            memory_model: None,
        })
    }

    /// Attaches an optional async HTTP cross-encoder reranker (`/v1/rerank`, ADR 0052)
    /// executed during [`Self::recall`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the HTTP client fails to initialize.
    pub fn with_http_reranker(mut self, cfg: RerankConfig) -> Result<Self, MemoryError> {
        self.http_reranker = Some(HttpReranker::new(cfg)?);
        Ok(self)
    }

    /// Attaches an optional async HTTP write-time fact extractor (`/v1/chat/completions`)
    /// used by `ingest` and `hook session-end`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the HTTP client fails to initialize.
    pub fn with_http_extractor(mut self, cfg: ExtractorConfig) -> Result<Self, MemoryError> {
        self.http_extractor = Some(HttpFactExtractor::new(cfg)?);
        Ok(self)
    }

    /// Attaches an optional local cognitive memory model client (`[OBSERVE]`, `[REFLECT]`,
    /// `[RECALL_GATE]`, e.g. `opensecond-memory-4b-v1`) powering async consolidation and
    /// read-time recall routing.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] or [`MemoryError::Storage`] if configuration fails.
    pub fn with_memory_model(mut self, cfg: MemoryModelConfig) -> Result<Self, MemoryError> {
        self.memory_model = Some(HttpMemoryModel::new(cfg)?);
        Ok(self)
    }

    /// Borrows the optional local cognitive memory model client, if configured.
    #[must_use]
    pub const fn memory_model(&self) -> Option<&HttpMemoryModel> {
        self.memory_model.as_ref()
    }

    /// Returns `true` when a local cognitive memory model client is configured.
    #[must_use]
    pub const fn has_memory_model(&self) -> bool {
        self.memory_model.is_some()
    }

    /// Borrows the optional async HTTP fact extractor, if configured.
    #[must_use]
    pub const fn http_extractor(&self) -> Option<&HttpFactExtractor> {
        self.http_extractor.as_ref()
    }

    /// Borrows the optional dense HTTP embedding client, if configured.
    #[must_use]
    pub const fn embed_client(&self) -> Option<&EmbedClient> {
        self.embed.as_ref()
    }

    /// Borrows the optional Stage-2 HTTP cross-encoder reranker, if configured.
    #[must_use]
    pub const fn http_reranker(&self) -> Option<&HttpReranker> {
        self.http_reranker.as_ref()
    }

    /// Returns `true` when dense HTTP embeddings are configured.
    #[must_use]
    pub const fn has_embeddings(&self) -> bool {
        self.embed.is_some()
    }

    /// Returns `true` when an HTTP Stage-2 cross-encoder reranker is configured.
    #[must_use]
    pub const fn has_http_reranker(&self) -> bool {
        self.http_reranker.is_some()
    }

    /// Returns `true` when an HTTP write-time fact extractor is configured.
    #[must_use]
    pub const fn has_http_extractor(&self) -> bool {
        self.http_extractor.is_some()
    }

    /// Hydrates all registered in-memory [`IngestStage`] subsystems (e.g. `OkapiBm25Subsystem`,
    /// `EntityGraphSubsystem`, `ConsolidationSubsystem`) by replaying existing active facts
    /// from SQLite across every Space.
    ///
    /// Call after attaching a multi-subsystem [`MemoryPipeline`] to an existing on-disk database.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on SQLite read or stage failure.
    pub fn hydrate_pipeline(&self) -> Result<usize, MemoryError> {
        if self.pipeline.manifest().ingest_stages.is_empty() {
            return Ok(0);
        }
        let spaces = self.list_db_spaces()?;
        let mut hydrated = 0_usize;
        for space in spaces {
            let active = self.list_active_facts(&space)?;
            for fact in &active {
                self.pipeline.notify_remember(&IngestEvent {
                    space: &space,
                    fact,
                    outcome: "hydrated",
                    superseded_fact_ids: &[],
                    now_secs: fact.updated_at,
                })?;
                hydrated += 1;
            }
            let persisted_cards = self.load_episode_cards_raw(&space)?;
            let persisted_rollups = self.load_living_rollups_raw(&space, None)?;
            if !persisted_cards.is_empty() || !persisted_rollups.is_empty() {
                self.pipeline.load_persisted_consolidation(
                    &space,
                    persisted_cards,
                    persisted_rollups,
                );
            }
        }
        Ok(hydrated)
    }

    /// Lists all active facts in `space` (crate-internal helper for write-gate & ingest).
    pub(crate) fn list_active_facts_in_space(
        &self,
        space: &str,
    ) -> Result<Vec<FactRecord>, MemoryError> {
        self.list_active_facts(space)
    }

    /// Lists all distinct Space names persisted in SQLite.
    pub(crate) fn list_db_spaces(&self) -> Result<Vec<String>, MemoryError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT space FROM spaces
             UNION
             SELECT DISTINCT space FROM facts
             UNION
             SELECT DISTINCT space FROM concepts
             UNION
             SELECT DISTINCT space FROM lessons",
            )
            .db()?;
        let mut db_spaces = Vec::new();
        for row in stmt.query_map([], |r| r.get::<_, String>(0)).db()? {
            db_spaces.push(row.db()?);
        }
        Ok(db_spaces)
    }

    /// Borrows the active plug-and-play [`MemoryPipeline`].
    pub const fn pipeline(&self) -> &MemoryPipeline {
        &self.pipeline
    }

    /// Mutably borrows the active [`MemoryPipeline`] for runtime plugin registration or mode toggling.
    pub fn pipeline_mut(&mut self) -> &mut MemoryPipeline {
        &mut self.pipeline
    }

    /// Returns a serializable [`PipelineManifest`] describing every active subsystem and its mode.
    pub fn pipeline_manifest(&self) -> PipelineManifest {
        self.pipeline.manifest()
    }

    /// Replaces the entire [`MemoryPipeline`] (builder style) and hydrates registered
    /// in-memory ingest stages from any existing active SQLite facts.
    #[must_use]
    pub fn with_pipeline(mut self, pipeline: MemoryPipeline) -> Self {
        self.pipeline = pipeline;
        if let Err(err) = self.hydrate_pipeline() {
            tracing::warn!("pipeline hydration from SQLite failed: {err}");
        }
        self
    }

    /// Registers a write-time [`IngestStage`] subsystem (builder style).
    #[must_use]
    pub fn with_ingest_stage(mut self, stage: Arc<dyn IngestStage>) -> Self {
        self.pipeline.add_ingest_stage(stage);
        self
    }

    /// Registers a read-time [`Retriever`] subsystem (builder style).
    #[must_use]
    pub fn with_retriever(mut self, retriever: Arc<dyn Retriever>) -> Self {
        self.pipeline.add_retriever(retriever);
        self
    }

    /// Removes a read-time [`Retriever`] subsystem by ID (builder style; useful for ablations).
    #[must_use]
    pub fn without_retriever(mut self, retriever_id: &str) -> Self {
        let _ = self.pipeline.remove_retriever(retriever_id);
        self
    }

    /// Replaces the active [`FusionPolicy`] (builder style).
    #[must_use]
    pub fn with_fusion(mut self, fusion: Arc<dyn FusionPolicy>) -> Self {
        self.pipeline.set_fusion(fusion);
        self
    }

    /// Replaces the active Stage-2 [`Reranker`] (builder style).
    #[must_use]
    pub fn with_reranker(mut self, reranker: Arc<dyn Reranker>) -> Self {
        self.pipeline.set_reranker(reranker);
        self
    }

    /// Replaces the active final-stage [`AbstentionGate`] (builder style).
    #[must_use]
    pub fn with_abstention_gate(mut self, gate: Arc<dyn AbstentionGate>) -> Self {
        self.pipeline.set_abstention_gate(gate);
        self
    }

    /// Sets the rollout [`ModuleMode`] (`Off | Shadow | Active`) for any subsystem by ID.
    pub fn set_module_mode(&mut self, module_id: impl Into<String>, mode: ModuleMode) {
        self.pipeline.set_mode(module_id, mode);
    }

    /// Controls whether per-Space cognition snapshots are flushed to SQLite immediately on every
    /// mutation (`false`, default for file-backed DBs) or deferred until [`Self::flush_cognition`]
    /// or [`Drop`] (`true`, default for in-memory DBs and ideal for high-volume batch ingestion).
    pub fn set_deferred_cognition_flush(&mut self, deferred: bool) {
        self.deferred_cognition_flush = deferred;
    }

    /// Persists any cached dirty per-Space cognition snapshots to SQLite.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if serialization or SQLite write fails.
    pub fn flush_cognition(&self) -> Result<(), MemoryError> {
        let dirty: Vec<(String, i64)> = {
            let mut dirty_map = self.dirty_cognition.borrow_mut();
            let entries = dirty_map.iter().map(|(k, &v)| (k.clone(), v)).collect();
            dirty_map.clear();
            entries
        };
        if dirty.is_empty() {
            return Ok(());
        }
        let cache = self.cognition_cache.borrow();
        for (space, now_secs) in dirty {
            if let Some(cog) = cache.get(&space) {
                self.write_cognition_snapshot(&space, cog, now_secs)?;
            }
        }
        Ok(())
    }

    /// Borrows the active [`AccessPolicy`].
    pub const fn policy(&self) -> &AccessPolicy {
        &self.policy
    }

    /// Returns the filesystem path of the SQLite database, if file-backed.
    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// Returns matching Level-2 [`LivingRollup`]s for `query` inside `space` (combining persisted
    /// SQLite rollups with the live [`crate::pipeline::ConsolidationSubsystem`]).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if `space` is not authorized by [`AccessPolicy`] or SQLite fails.
    pub fn matching_rollups(
        &self,
        space: Option<&str>,
        query: &str,
        max_rollups: usize,
    ) -> Result<Vec<LivingRollup>, MemoryError> {
        let space = self.policy.resolve_space(space)?;
        let from_pipeline = self.pipeline.matching_rollups(&space, query, max_rollups);
        if !from_pipeline.is_empty() {
            return Ok(from_pipeline);
        }
        let persisted = self.load_living_rollups_raw(&space, None)?;
        Ok(select_matching_rollups(&persisted, query, max_rollups))
    }

    /// Lists persisted Level-1 [`EpisodeCard`]s, Level-2 [`LivingRollup`]s, and consolidation
    /// cursors for one Space or across all visible Spaces (`space = Some("*")` or `None`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on unauthorized Space or SQLite failure.
    pub fn list_rollups(
        &self,
        space: Option<&str>,
        kind: Option<RollupKind>,
    ) -> Result<RollupsView, MemoryError> {
        let (label, target_spaces) = match space.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("*") => ("*".to_owned(), self.visible_spaces()?),
            Some(sp) => {
                let resolved = self.policy.resolve_space(Some(sp))?;
                (resolved.clone(), vec![resolved])
            }
        };

        let mut episode_cards = Vec::new();
        let mut living_rollups = Vec::new();
        let mut cursors = Vec::new();
        for sp in &target_spaces {
            episode_cards.extend(self.load_episode_cards_raw(sp)?);
            living_rollups.extend(self.load_living_rollups_raw(sp, kind)?);
            if let Some(c) = self.load_consolidation_cursor_raw(sp)? {
                cursors.push(c);
            }
        }
        Ok(RollupsView {
            space: label,
            episode_cards,
            living_rollups,
            cursors,
        })
    }

    /// Runs hierarchical consolidation (`L0 -> L1 -> L2`) for `space` using the configured
    /// local cognitive memory model (`[OBSERVE]` + `[REFLECT]`) when attached, falling back to
    /// lightweight deterministic consolidation offline.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on unauthorized Space, read-only refusal (when `!dry_run`), or
    /// SQLite failure.
    pub async fn consolidate_space_async(
        &mut self,
        space: Option<&str>,
        dry_run: bool,
        include_rollups: bool,
    ) -> Result<ConsolidationReport, MemoryError> {
        self.consolidate_space_async_at(space, dry_run, include_rollups, now_unix_secs())
            .await
    }

    /// Runs model-backed (or offline fallback) hierarchical consolidation at `now_secs`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on unauthorized Space, read-only refusal (when `!dry_run`), or
    /// SQLite failure.
    pub async fn consolidate_space_async_at(
        &mut self,
        space: Option<&str>,
        dry_run: bool,
        include_rollups: bool,
        now_secs: i64,
    ) -> Result<ConsolidationReport, MemoryError> {
        let resolved = if dry_run {
            self.policy.resolve_space(space)?
        } else {
            self.policy.resolve_write_space(space)?
        };
        let active = self.list_active_facts(&resolved)?;
        if let Some(model) = self.memory_model.clone() {
            let out = model.consolidate_facts(&resolved, &active, now_secs).await;
            let backend = model.backend_label();
            self.persist_consolidation_output_at(
                Some(&resolved),
                &backend,
                &out,
                active.len(),
                dry_run,
                include_rollups,
                now_secs,
            )
        } else {
            let out = consolidate_facts_deterministic(&resolved, &active, now_secs);
            self.persist_consolidation_output_at(
                Some(&resolved),
                "deterministic",
                &out,
                active.len(),
                dry_run,
                include_rollups,
                now_secs,
            )
        }
    }

    /// Runs deterministic hierarchical consolidation (`L0 -> L1 -> L2`) for `space` at the current
    /// wall-clock timestamp.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only / Space refusal or SQLite error.
    pub fn consolidate_space(
        &mut self,
        space: Option<&str>,
        dry_run: bool,
        include_rollups: bool,
    ) -> Result<ConsolidationReport, MemoryError> {
        self.consolidate_space_at(space, dry_run, include_rollups, now_unix_secs())
    }

    /// Runs deterministic hierarchical consolidation (`L0 -> L1 -> L2`) for `space` at `now_secs`.
    ///
    /// When `dry_run` is `true`, computes and returns the report without mutating SQLite or the
    /// live pipeline cache (permitted even in read-only mode).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on unauthorized Space, read-only refusal (when `!dry_run`), or
    /// SQLite failure.
    pub fn consolidate_space_at(
        &mut self,
        space: Option<&str>,
        dry_run: bool,
        include_rollups: bool,
        now_secs: i64,
    ) -> Result<ConsolidationReport, MemoryError> {
        let resolved = if dry_run {
            self.policy.resolve_space(space)?
        } else {
            self.policy.resolve_write_space(space)?
        };
        let active = self.list_active_facts(&resolved)?;
        let out = consolidate_facts_deterministic(&resolved, &active, now_secs);
        self.persist_consolidation_output_at(
            Some(&resolved),
            "heuristic",
            &out,
            active.len(),
            dry_run,
            include_rollups,
            now_secs,
        )
    }

    /// Persists a precomputed [`ConsolidationOutput`] (e.g. from deterministic or async HTTP LLM
    /// consolidation) into SQLite `episode_cards`, `living_rollups`, and `consolidation_cursors`
    /// and loads it into the live [`MemoryPipeline`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on unauthorized Space, read-only refusal (when `!dry_run`), or
    /// SQLite failure.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn persist_consolidation_output_at(
        &mut self,
        space: Option<&str>,
        backend: &str,
        out: &ConsolidationOutput,
        facts_scanned: usize,
        dry_run: bool,
        include_rollups: bool,
        now_secs: i64,
    ) -> Result<ConsolidationReport, MemoryError> {
        let resolved = if dry_run {
            self.policy.resolve_space(space)?
        } else {
            self.policy.resolve_write_space(space)?
        };

        let mut rollup_counts: BTreeMap<String, usize> = BTreeMap::new();
        for r in &out.living_rollups {
            *rollup_counts.entry(r.kind.as_str().to_owned()).or_insert(0) += 1;
        }

        if !dry_run {
            let tx = self.conn.transaction().db()?;
            tx.execute(
                "DELETE FROM episode_cards WHERE space = ?1",
                params![resolved],
            )
            .db()?;
            tx.execute(
                "DELETE FROM living_rollups WHERE space = ?1",
                params![resolved],
            )
            .db()?;

            for card in &out.episode_cards {
                #[allow(clippy::cast_possible_wrap)]
                tx.execute(
                    "INSERT INTO episode_cards (
                        id, space, session_id, seq_start, seq_end, occurred_at, title,
                        summary_md, entities_json, categories_json, items_json, denials_json,
                        source_fact_ids_json, updated_at
                     ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                        ?8, ?9, ?10, ?11, ?12, ?13, ?14
                     )",
                    params![
                        card.id,
                        resolved,
                        card.session_id,
                        card.seq_start as i64,
                        card.seq_end as i64,
                        card.occurred_at,
                        card.title,
                        card.summary_md,
                        serde_json::to_string(&card.entities)?,
                        serde_json::to_string(&card.categories)?,
                        serde_json::to_string(&card.items)?,
                        serde_json::to_string(&card.denials)?,
                        serde_json::to_string(&card.source_fact_ids)?,
                        card.updated_at,
                    ],
                )
                .db()?;
            }

            for rollup in &out.living_rollups {
                #[allow(clippy::cast_possible_wrap)]
                tx.execute(
                    "INSERT INTO living_rollups (
                        space, kind, rollup_key, title, body_md, item_count,
                        source_fact_ids_json, version, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        resolved,
                        rollup.kind.as_str(),
                        rollup.rollup_key,
                        rollup.title,
                        rollup.body_md,
                        rollup.item_count as i64,
                        serde_json::to_string(&rollup.source_fact_ids)?,
                        rollup.version as i64,
                        rollup.updated_at,
                    ],
                )
                .db()?;
            }

            let max_updated = out
                .episode_cards
                .iter()
                .map(|c| c.updated_at)
                .max()
                .unwrap_or(0);
            #[allow(clippy::cast_possible_wrap)]
            tx.execute(
                "INSERT INTO consolidation_cursors (
                    space, consolidated_count, last_fact_updated_at, backend, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(space) DO UPDATE SET
                    consolidated_count = excluded.consolidated_count,
                    last_fact_updated_at = excluded.last_fact_updated_at,
                    backend = excluded.backend,
                    updated_at = excluded.updated_at",
                params![
                    resolved,
                    facts_scanned as i64,
                    max_updated,
                    backend,
                    now_secs
                ],
            )
            .db()?;
            tx.commit().db()?;

            self.pipeline.load_persisted_consolidation(
                &resolved,
                out.episode_cards.clone(),
                out.living_rollups.clone(),
            );
        }

        Ok(ConsolidationReport {
            space: resolved,
            backend: backend.to_owned(),
            dry_run,
            facts_scanned,
            episode_cards: out.episode_cards.len(),
            living_rollups: out.living_rollups.len(),
            rollup_counts,
            rollups: if include_rollups {
                out.living_rollups.clone()
            } else {
                Vec::new()
            },
            consolidated_at: now_secs,
        })
    }

    fn scrub_consolidation_for_facts(
        &self,
        space: &str,
        dead_fact_ids: &[&str],
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        if dead_fact_ids.is_empty() {
            return Ok(());
        }
        let dead: BTreeSet<&str> = dead_fact_ids.iter().copied().collect();

        // Scrub L1 episode_cards immediately.
        let cards = self.load_episode_cards_raw(space)?;
        for card in cards {
            if !card
                .source_fact_ids
                .iter()
                .any(|id| dead.contains(id.as_str()))
            {
                continue;
            }
            if let Some(updated) = scrub_episode_card_for_facts(&card, &dead, now_secs) {
                self.conn
                    .execute(
                        "UPDATE episode_cards
                     SET categories_json = ?1, items_json = ?2, denials_json = ?3,
                         source_fact_ids_json = ?4, updated_at = ?5
                     WHERE space = ?6 AND id = ?7",
                        params![
                            serde_json::to_string(&updated.categories)?,
                            serde_json::to_string(&updated.items)?,
                            serde_json::to_string(&updated.denials)?,
                            serde_json::to_string(&updated.source_fact_ids)?,
                            updated.updated_at,
                            space,
                            updated.id,
                        ],
                    )
                    .db()?;
            } else {
                self.conn
                    .execute(
                        "DELETE FROM episode_cards WHERE space = ?1 AND id = ?2",
                        params![space, card.id],
                    )
                    .db()?;
            }
        }

        // Scrub L2 living_rollups immediately (stripping every line referencing fact:<dead_id>).
        let rollups = self.load_living_rollups_raw(space, None)?;
        for rollup in rollups {
            if !rollup
                .source_fact_ids
                .iter()
                .any(|id| dead.contains(id.as_str()))
            {
                continue;
            }
            if let Some(updated) = scrub_rollup_for_facts(&rollup, &dead, now_secs) {
                #[allow(clippy::cast_possible_wrap)]
                self.conn
                    .execute(
                        "UPDATE living_rollups
                     SET body_md = ?1, item_count = ?2, source_fact_ids_json = ?3,
                         version = ?4, updated_at = ?5
                     WHERE space = ?6 AND kind = ?7 AND rollup_key = ?8",
                        params![
                            updated.body_md,
                            updated.item_count as i64,
                            serde_json::to_string(&updated.source_fact_ids)?,
                            updated.version as i64,
                            updated.updated_at,
                            space,
                            updated.kind.as_str(),
                            updated.rollup_key,
                        ],
                    )
                    .db()?;
            } else {
                self.conn
                    .execute(
                        "DELETE FROM living_rollups
                     WHERE space = ?1 AND kind = ?2 AND rollup_key = ?3",
                        params![space, rollup.kind.as_str(), rollup.rollup_key],
                    )
                    .db()?;
            }
        }
        Ok(())
    }

    fn load_episode_cards_raw(&self, space: &str) -> Result<Vec<EpisodeCard>, MemoryError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, space, session_id, seq_start, seq_end, occurred_at, title, summary_md,
                    entities_json, categories_json, items_json, denials_json, source_fact_ids_json,
                    updated_at
             FROM episode_cards
             WHERE space = ?1
             ORDER BY seq_start ASC, id ASC",
            )
            .db()?;
        let rows = stmt
            .query_map(params![space], |row| {
                let entities_s: String = row.get(8)?;
                let cats_s: String = row.get(9)?;
                let items_s: String = row.get(10)?;
                let denials_s: String = row.get(11)?;
                let src_s: String = row.get(12)?;
                #[allow(clippy::cast_sign_loss)]
                Ok(EpisodeCard {
                    id: row.get(0)?,
                    space: row.get(1)?,
                    session_id: row.get(2)?,
                    seq_start: row.get::<_, i64>(3)?.max(0) as u64,
                    seq_end: row.get::<_, i64>(4)?.max(0) as u64,
                    occurred_at: row.get(5)?,
                    title: row.get(6)?,
                    summary_md: row.get(7)?,
                    entities: serde_json::from_str(&entities_s).unwrap_or_default(),
                    categories: serde_json::from_str(&cats_s).unwrap_or_default(),
                    items: serde_json::from_str::<Vec<EpisodeItem>>(&items_s).unwrap_or_default(),
                    denials: serde_json::from_str(&denials_s).unwrap_or_default(),
                    source_fact_ids: serde_json::from_str(&src_s).unwrap_or_default(),
                    updated_at: row.get(13)?,
                })
            })
            .db()?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.db()?);
        }
        Ok(out)
    }

    fn load_living_rollups_raw(
        &self,
        space: &str,
        kind: Option<RollupKind>,
    ) -> Result<Vec<LivingRollup>, MemoryError> {
        let mut out = Vec::new();
        let sql = if kind.is_some() {
            "SELECT space, kind, rollup_key, title, body_md, item_count, source_fact_ids_json,
                    version, updated_at
             FROM living_rollups
             WHERE space = ?1 AND kind = ?2
             ORDER BY item_count DESC, rollup_key ASC"
        } else {
            "SELECT space, kind, rollup_key, title, body_md, item_count, source_fact_ids_json,
                    version, updated_at
             FROM living_rollups
             WHERE space = ?1
             ORDER BY kind ASC, item_count DESC, rollup_key ASC"
        };
        let mut stmt = self.conn.prepare(sql).db()?;
        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Option<LivingRollup>> {
            let kind_s: String = row.get(1)?;
            let Ok(parsed_kind) = kind_s.parse::<RollupKind>() else {
                return Ok(None);
            };
            let src_s: String = row.get(6)?;
            #[allow(clippy::cast_sign_loss)]
            Ok(Some(LivingRollup {
                space: row.get(0)?,
                kind: parsed_kind,
                rollup_key: row.get(2)?,
                title: row.get(3)?,
                body_md: row.get(4)?,
                item_count: usize::try_from(row.get::<_, i64>(5)?.max(0)).unwrap_or(0),
                source_fact_ids: serde_json::from_str(&src_s).unwrap_or_default(),
                version: row.get::<_, i64>(7)?.max(1) as u64,
                updated_at: row.get(8)?,
            }))
        };
        if let Some(k) = kind {
            for r in stmt.query_map(params![space, k.as_str()], map_row).db()? {
                if let Some(rollup) = r.db()? {
                    out.push(rollup);
                }
            }
        } else {
            for r in stmt.query_map(params![space], map_row).db()? {
                if let Some(rollup) = r.db()? {
                    out.push(rollup);
                }
            }
        }
        Ok(out)
    }

    fn load_consolidation_cursor_raw(
        &self,
        space: &str,
    ) -> Result<Option<ConsolidationCursor>, MemoryError> {
        self.conn
            .query_row(
                "SELECT space, consolidated_count, last_fact_updated_at, backend, updated_at
                 FROM consolidation_cursors
                 WHERE space = ?1",
                params![space],
                |row| {
                    Ok(ConsolidationCursor {
                        space: row.get(0)?,
                        consolidated_count: usize::try_from(row.get::<_, i64>(1)?.max(0))
                            .unwrap_or(0),
                        last_fact_updated_at: row.get(2)?,
                        backend: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .optional()
            .db()
    }

    /// Grounds, revises, persists, and optionally embeds a new memory fact.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on policy refusal, invalid input, cognition error, or storage failure.
    pub async fn remember(&mut self, req: RememberRequest) -> Result<RememberReceipt, MemoryError> {
        let now_secs = now_unix_secs();
        let embed_client = self.embed.clone();
        let mut receipt = self.remember_at(req, now_secs)?;
        if let Some(client) = embed_client
            && receipt.fact.status == FactStatus::Active
        {
            let text = embedding_text(&receipt.fact);
            match client.embed(&text).await {
                Ok(vec) => {
                    self.store_embedding(
                        &receipt.fact.id,
                        &receipt.fact.space,
                        client.model(),
                        &vec,
                        now_secs,
                    )?;
                    receipt.embedded = true;
                }
                Err(err) => {
                    tracing::warn!("optional embedding failed for {}: {err}", receipt.fact.id);
                }
            }
        }
        Ok(receipt)
    }

    /// Saves new wording for an active fact as its next version, on the owner's authority.
    ///
    /// The slot, category, tags, pin, expiry, and concept-graph edges carry over, and the old
    /// wording stays in [`Self::fact_trail`]. Saving the same wording again changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on policy refusal, a missing or no longer active fact, an empty
    /// value, or storage failure.
    pub async fn revise(
        &mut self,
        space_opt: Option<&str>,
        fact_id: &str,
        value: &str,
    ) -> Result<RememberReceipt, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let fact_id = fact_id.trim();
        let old = self.get_fact_raw(&space, fact_id)?.ok_or_else(|| {
            MemoryError::NotFound(format!("fact '{fact_id}' not found in space '{space}'"))
        })?;
        if old.status != FactStatus::Active {
            return Err(MemoryError::InvalidInput(format!(
                "fact '{fact_id}' is {} and cannot be revised",
                old.status.as_str()
            )));
        }
        // A title that was cut from the old wording would no longer describe the new one.
        let title = (old.title != short_title(&old.value)).then_some(old.title);
        let receipt = self
            .remember(RememberRequest {
                space: Some(old.space),
                subject: Some(old.subject),
                attribute: Some(old.attribute),
                value: value.to_owned(),
                title,
                category: Some(old.category),
                authority: Some(AuthorityTier::Owner),
                source: Some("ui".to_owned()),
                evidence: None,
                tags: old.tags,
                pinned: old.pinned,
                valid_from: None,
                valid_until: old.valid_until,
                links: Vec::new(),
            })
            .await?;
        if receipt.fact.id != old.id {
            self.move_edges(&space, &old.id, &receipt.fact.id, now_unix_secs())?;
        }
        Ok(receipt)
    }

    /// Stores a memory fact deterministically at `now_secs` (without network calls).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on policy refusal, invalid input, cognition error, or storage failure.
    #[allow(clippy::too_many_lines)]
    pub fn remember_at(
        &mut self,
        req: RememberRequest,
        now_secs: i64,
    ) -> Result<RememberReceipt, MemoryError> {
        let space = self.policy.resolve_write_space(req.space.as_deref())?;
        let value = req.value.trim().to_owned();
        if value.is_empty() {
            return Err(MemoryError::InvalidInput(
                "memory value cannot be empty".to_owned(),
            ));
        }

        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(|| short_title(&value), str::to_owned);
        let explicit_subject = req
            .subject
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let explicit_attr = req
            .attribute
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let subject = explicit_subject.map_or_else(|| title.clone(), str::to_owned);
        let missing_attr_hint = if explicit_attr.is_none() {
            Some(
                "Stored in an independent note slot because no attribute was provided. Pass an explicit attribute (e.g. \"database\", \"schedule\") for facts that should be replaced when updated later."
                    .to_owned(),
            )
        } else {
            None
        };
        let raw_attr_owned = if let Some(attr) = explicit_attr {
            attr.to_owned()
        } else {
            // Missing attribute (whether or not a subject was provided): assign a deterministic
            // content-hashed slot so distinct facts on the same subject never overwrite each
            // other, while identical repeats still reinforce cleanly.
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in value.as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            format!("note_{h:016x}")
        };
        let raw_attr = raw_attr_owned.as_str();
        let category = req
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("general")
            .to_ascii_lowercase();
        let authority = req.authority.unwrap_or_default();
        let source = req
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("mcp")
            .to_owned();
        let evidence = req
            .evidence
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let tags: Vec<String> = req
            .tags
            .into_iter()
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        // Validate any requested graph links up front so cross-space targets refuse cleanly.
        let mut parsed_links = Vec::with_capacity(req.links.len());
        for link in &req.links {
            let target = link.to.trim();
            if target.is_empty() {
                return Err(MemoryError::InvalidInput(
                    "link target concept id cannot be empty".to_owned(),
                ));
            }
            let kind = parse_link_kind(&link.kind)?;
            let weight = link.weight.unwrap_or(1.0);
            if !weight.is_finite() || !(0.1..=2.0).contains(&weight) {
                return Err(MemoryError::InvalidInput(
                    "edge weight must be finite and within 0.1..=2.0".to_owned(),
                ));
            }
            self.ensure_concept_not_foreign(&space, target)?;
            parsed_links.push((target.to_owned(), kind, weight, link.rationale.clone()));
        }

        self.ensure_space_row(&space, now_secs)?;
        let fact_id = self.next_fact_id(&space, &category, &title)?;

        let belief = self.with_cognition_mut(&space, now_secs, |cog| {
            cog.record_fact(
                &fact_id,
                &subject,
                raw_attr,
                &value,
                authority,
                &source,
                evidence.as_deref(),
                req.valid_from,
                req.valid_until,
                now_secs,
            )
        })?;
        self.insert_revision_history(&belief.history_entry)?;

        if let Some(existing_id) = belief.reinforced_fact_id.as_deref()
            && let Some(mut existing) = self.get_fact_raw(&space, existing_id)?
        {
            existing.updated_at = now_secs;
            if req.pinned && !existing.pinned {
                existing.pinned = true;
            }
            self.conn
                .execute(
                    "UPDATE facts SET updated_at = ?1, pinned = ?2 WHERE id = ?3 AND space = ?4",
                    params![
                        now_secs,
                        i64::from(existing.pinned),
                        existing.id,
                        existing.space
                    ],
                )
                .db()?;
            let (r, stab) = self.reinforce_item_internal(
                &space,
                &existing.id,
                &existing.title,
                "reinforce",
                now_secs,
            )?;
            self.pipeline.notify_remember(&IngestEvent {
                space: &space,
                fact: &existing,
                outcome: &belief.outcome,
                superseded_fact_ids: &[],
                now_secs,
            })?;
            return Ok(RememberReceipt {
                fact: existing,
                outcome: belief.outcome,
                slot_key: belief.slot_key,
                entity_id: belief.entity_id,
                claim_id: belief.claim_id,
                superseded_fact_ids: Vec::new(),
                conflict_id: None,
                incumbent_fact_id: None,
                retrievability: r,
                stability_days: stab,
                embedded: false,
                hint: missing_attr_hint,
            });
        }

        let superseded_by = belief.incumbent_fact_id.clone();
        let fact = FactRecord {
            id: fact_id.clone(),
            space: space.clone(),
            subject,
            attribute: belief.attribute.clone(),
            value,
            title,
            category,
            authority,
            source,
            evidence,
            slot_key: belief.slot_key.clone(),
            entity_id: belief.entity_id.clone(),
            claim_id: belief.claim_id.clone(),
            status: belief.status,
            superseded_by,
            pinned: req.pinned,
            valid_from: belief.valid_from,
            valid_until: req.valid_until,
            created_at: now_secs,
            updated_at: now_secs,
            last_recalled_at: None,
            tags,
        };

        let tags_json = serde_json::to_string(&fact.tags)?;
        self.conn
            .execute(
                "INSERT INTO facts (
                id, space, subject, attribute, value, title, category, authority, source,
                evidence, slot_key, entity_id, claim_id, status, superseded_by, pinned,
                valid_from, valid_until, created_at, updated_at, last_recalled_at, tags_json
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21, ?22
             )",
                params![
                    fact.id,
                    fact.space,
                    fact.subject,
                    fact.attribute,
                    fact.value,
                    fact.title,
                    fact.category,
                    fact.authority.as_str(),
                    fact.source,
                    fact.evidence,
                    fact.slot_key,
                    fact.entity_id,
                    fact.claim_id,
                    fact.status.as_str(),
                    fact.superseded_by,
                    i64::from(fact.pinned),
                    fact.valid_from,
                    fact.valid_until,
                    fact.created_at,
                    fact.updated_at,
                    fact.last_recalled_at,
                    tags_json,
                ],
            )
            .db()?;

        for old_id in &belief.superseded_fact_ids {
            self.conn
                .execute(
                    "UPDATE facts SET status = 'superseded', superseded_by = ?1, updated_at = ?2
                 WHERE space = ?3 AND id = ?4",
                    params![fact.id, now_secs, space, old_id],
                )
                .db()?;
            self.delete_fts_row(&space, old_id)?;
        }
        if !belief.superseded_fact_ids.is_empty() {
            let dead_refs: Vec<&str> = belief
                .superseded_fact_ids
                .iter()
                .map(String::as_str)
                .collect();
            self.scrub_consolidation_for_facts(&space, &dead_refs, now_secs)?;
        }
        for peer_id in &belief.contested_fact_ids {
            self.conn
                .execute(
                    "UPDATE facts SET status = 'contested', updated_at = ?1
                 WHERE space = ?2 AND id = ?3",
                    params![now_secs, space, peer_id],
                )
                .db()?;
        }

        if matches!(fact.status, FactStatus::Active | FactStatus::Contested) {
            self.upsert_fts_row(&fact)?;
        }

        let (retrievability, stability_days) =
            if matches!(fact.status, FactStatus::Active | FactStatus::Contested) {
                self.sync_concept_for_fact(&fact, now_secs)?;
                let init = self.ensure_initial_retention(
                    &space,
                    &fact.id,
                    &fact.title,
                    fact.pinned,
                    now_secs,
                )?;
                for (target, kind, weight, rationale) in parsed_links {
                    self.ensure_concept_exists_or_create(&space, &target, &target, now_secs)?;
                    self.upsert_edge_row(
                        &space,
                        &fact.id,
                        &target,
                        link_kind_str(kind),
                        weight,
                        rationale.as_deref(),
                        now_secs,
                    )?;
                }
                init
            } else {
                (None, None)
            };

        self.pipeline.notify_remember(&IngestEvent {
            space: &space,
            fact: &fact,
            outcome: &belief.outcome,
            superseded_fact_ids: &belief.superseded_fact_ids,
            now_secs,
        })?;

        Ok(RememberReceipt {
            fact,
            outcome: belief.outcome,
            slot_key: belief.slot_key,
            entity_id: belief.entity_id,
            claim_id: belief.claim_id,
            superseded_fact_ids: belief.superseded_fact_ids,
            conflict_id: belief.conflict_id,
            incumbent_fact_id: belief.incumbent_fact_id,
            retrievability,
            stability_days,
            embedded: false,
            hint: missing_attr_hint,
        })
    }

    /// Runs hybrid recall combining FTS5 BM25, optional HTTP embeddings, concept-graph
    /// spreading activation, optional Stage-2 HTTP cross-encoder reranking, and FSRS-5
    /// retention weighting across one or multiple permitted Spaces.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    #[allow(clippy::too_many_lines)]
    pub async fn recall(&mut self, req: RecallRequest) -> Result<RecallResponse, MemoryError> {
        let now_secs = now_unix_secs();
        let db_spaces = self.list_db_spaces()?;
        let target_spaces =
            self.policy
                .resolve_read_spaces(req.space.as_deref(), &req.spaces, db_spaces)?;
        let final_limit = req.limit.unwrap_or(10).clamp(1, 50);
        let stage1_limit = if self.http_reranker.is_some() {
            final_limit.clamp(25, 50)
        } else {
            final_limit
        };
        let active_norm = req
            .active_space
            .as_deref()
            .and_then(|s| crate::space::normalize_space(s).ok());
        let should_reinforce = !self.policy.is_readonly() && req.reinforce.unwrap_or(true);

        let query_vec = if let Some(client) = self.embed.clone()
            && !req.query.trim().is_empty()
        {
            match client.embed(req.query.trim()).await {
                Ok(v) => Some(v),
                Err(err) => {
                    tracing::warn!("optional query embedding failed: {err}");
                    None
                }
            }
        } else {
            None
        };

        let is_multi = target_spaces.len() > 1;
        let defer_gate = self.http_reranker.is_some() || is_multi;
        let gate_id = self.pipeline.abstention_gate_id().to_owned();
        let prev_gate_mode = self.pipeline.mode(&gate_id);
        if defer_gate {
            self.pipeline.set_mode(&gate_id, ModuleMode::Off);
        }

        let mut resp = if is_multi {
            let mut merged_hits = Vec::new();
            let mut used_embeddings = false;
            let mut err_out = None;
            for sp in &target_spaces {
                let mut per_req = req.clone();
                per_req.space = Some(sp.clone());
                per_req.spaces.clear();
                per_req.limit = Some(stage1_limit);
                per_req.reinforce = Some(false);
                match self.recall_at(per_req, now_secs, query_vec.as_deref()) {
                    Ok(per_resp) => {
                        used_embeddings |= per_resp.used_embeddings;
                        for mut hit in per_resp.hits {
                            if active_norm
                                .as_deref()
                                .is_some_and(|act| hit.fact.space == act)
                            {
                                hit.score *= 1.10;
                            }
                            merged_hits.push(hit);
                        }
                    }
                    Err(err) => {
                        err_out = Some(err);
                        break;
                    }
                }
            }
            self.pipeline.set_mode(&gate_id, prev_gate_mode);
            if let Some(err) = err_out {
                return Err(err);
            }
            merged_hits.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.fact.space.cmp(&b.fact.space))
                    .then_with(|| a.fact.id.cmp(&b.fact.id))
            });
            merged_hits.truncate(stage1_limit);
            RecallResponse {
                space: "*".to_owned(),
                searched_spaces: target_spaces.clone(),
                query: req.query.trim().to_owned(),
                hits: merged_hits,
                reinforced: false,
                used_embeddings,
                reranked: false,
                abstained: false,
                abstained_reason: None,
            }
        } else {
            let mut single_req = req.clone();
            single_req.space = target_spaces.first().cloned();
            single_req.spaces.clear();
            single_req.limit = Some(stage1_limit);
            if defer_gate {
                single_req.reinforce = Some(false);
            }
            let res = self.recall_at(single_req, now_secs, query_vec.as_deref());
            if defer_gate {
                self.pipeline.set_mode(&gate_id, prev_gate_mode);
            }
            res?
        };

        if let Some(model) = self.memory_model.clone()
            && !resp.query.is_empty()
            && !resp.hits.is_empty()
        {
            let summaries: Vec<String> = resp
                .hits
                .iter()
                .take(self.pipeline.verification_config().inspect_top_n)
                .map(|h| format!("{}: {}", h.fact.title, h.fact.value))
                .collect();
            let has_card = target_spaces.iter().any(|sp| {
                !self
                    .load_living_rollups_raw(sp, None)
                    .unwrap_or_default()
                    .is_empty()
            });
            if let Some(decision) = model.route_recall(&resp.query, &summaries, has_card).await
                && decision.need_hops == 1
                && !decision.q2.trim().is_empty()
            {
                let vcfg = self.pipeline.verification_config();
                let mut extra_hits = Vec::new();
                for sp in &target_spaces {
                    let ctx = RecallContext {
                        space: sp.as_str(),
                        query: resp.query.trim(),
                        limit: final_limit,
                        graph_hops: req.graph_hops.unwrap_or(1).min(3),
                        include_superseded: req.include_superseded,
                        now_secs,
                        query_embedding: query_vec.as_deref(),
                    };
                    let mut sp_hits: Vec<RecallHit> = resp
                        .hits
                        .iter()
                        .filter(|h| h.fact.space == *sp)
                        .cloned()
                        .collect();
                    let before_len = sp_hits.len();
                    let view = EngineStoreView::new(self);
                    if let Ok(_trace) =
                        apply_recall_gate_hop(&ctx, &view, &decision, vcfg, &mut sp_hits)
                    {
                        extra_hits.extend(sp_hits.into_iter().skip(before_len));
                    }
                }
                if !extra_hits.is_empty() {
                    let existing_ids: BTreeSet<String> =
                        resp.hits.iter().map(|h| h.fact.id.clone()).collect();
                    for eh in extra_hits {
                        if !existing_ids.contains(&eh.fact.id) {
                            resp.hits.push(eh);
                        }
                    }
                }
            }
        }

        if let Some(reranker) = self.http_reranker.clone()
            && !resp.query.is_empty()
            && !resp.hits.is_empty()
        {
            if resp.hits.len() > 1 {
                match reranker.rerank_hits(&resp.query, resp.hits.clone()).await {
                    Ok(reranked) => {
                        resp.hits = reranked;
                        resp.reranked = true;
                    }
                    Err(err) => {
                        tracing::warn!("optional HTTP reranker failed: {err}");
                    }
                }
            } else if let Some(only_hit) = resp.hits.first_mut() {
                let candidates = [(
                    only_hit.fact.title.clone(),
                    only_hit.fact.value.clone(),
                    only_hit.score,
                )];
                match reranker.rerank_scored_texts(&resp.query, &candidates).await {
                    Ok((scored, _)) => {
                        if let Some(first) = scored.first() {
                            only_hit.score = first.score;
                            resp.reranked = true;
                        }
                    }
                    Err(err) => {
                        tracing::warn!("optional HTTP reranker failed on single hit: {err}");
                    }
                }
            }
        }

        if defer_gate && self.pipeline.mode(&gate_id) == ModuleMode::Active {
            let ctx_space = target_spaces
                .first()
                .map_or(self.policy.default_space(), String::as_str);
            let ctx = RecallContext {
                space: ctx_space,
                query: resp.query.trim(),
                limit: final_limit,
                graph_hops: req.graph_hops.unwrap_or(1).min(3),
                include_superseded: req.include_superseded,
                now_secs,
                query_embedding: query_vec.as_deref(),
            };
            if let crate::pipeline::AbstentionDecision::Abstain { reason } =
                self.pipeline.evaluate_abstention(&ctx, resp.hits.clone())?
            {
                resp.hits.clear();
                resp.abstained = true;
                resp.abstained_reason = Some(reason);
            }
        }

        resp.hits.truncate(final_limit);

        if defer_gate && should_reinforce && !resp.hits.is_empty() {
            let mut reinforced = false;
            for hit in resp.hits.iter_mut().take(MAX_AUTO_REINFORCE) {
                if hit.fact.status != FactStatus::Active {
                    continue;
                }
                if self
                    .policy
                    .resolve_write_space(Some(&hit.fact.space))
                    .is_err()
                {
                    continue;
                }
                let (new_r, _) = self.reinforce_item_internal(
                    &hit.fact.space,
                    &hit.fact.id,
                    &hit.fact.title,
                    "recall",
                    now_secs,
                )?;
                self.conn
                    .execute(
                        "UPDATE facts SET last_recalled_at = ?1 WHERE space = ?2 AND id = ?3",
                        params![now_secs, hit.fact.space, hit.fact.id],
                    )
                    .db()?;
                hit.fact.last_recalled_at = Some(now_secs);
                hit.retrievability = new_r;
                reinforced = true;
            }
            resp.reinforced = reinforced;
        }

        if resp.searched_spaces.is_empty() {
            resp.searched_spaces = target_spaces;
        }
        Ok(resp)
    }

    /// Deterministic hybrid recall executed at `now_secs` with optional precomputed query vector.
    ///
    /// Delegates candidate generation, graph expansion, fusion, Stage-2 reranking, and abstention
    /// gating to the registered plug-and-play [`MemoryPipeline`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    #[allow(clippy::needless_pass_by_value)]
    pub fn recall_at(
        &mut self,
        req: RecallRequest,
        now_secs: i64,
        query_embedding: Option<&[f32]>,
    ) -> Result<RecallResponse, MemoryError> {
        let (resp, _outcome) = self.recall_at_with_outcome(req, now_secs, query_embedding)?;
        Ok(resp)
    }

    /// Executes deterministic recall and also returns the raw [`PipelineRecallOutcome`]
    /// (including `abstained_reason` and any `ModuleMode::Shadow` telemetry observations).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    #[allow(clippy::needless_pass_by_value)]
    pub fn recall_at_with_outcome(
        &mut self,
        req: RecallRequest,
        now_secs: i64,
        query_embedding: Option<&[f32]>,
    ) -> Result<(RecallResponse, PipelineRecallOutcome), MemoryError> {
        let space = self.policy.resolve_space(req.space.as_deref())?;
        let limit = req.limit.unwrap_or(10).clamp(1, 50);
        let hops = req.graph_hops.unwrap_or(1).clamp(0, 3);
        let query = req.query.trim().to_owned();

        let ctx = RecallContext {
            space: &space,
            query: &query,
            query_embedding,
            limit,
            graph_hops: hops,
            include_superseded: req.include_superseded,
            now_secs,
        };
        let view = EngineStoreView::new(self);
        let mut outcome = self.pipeline.execute_recall(&ctx, &view)?;
        drop(view);

        let should_reinforce = !self.policy.is_readonly()
            && req.reinforce.unwrap_or(true)
            && self.policy.resolve_write_space(Some(&space)).is_ok();
        let mut reinforced = false;
        if should_reinforce {
            for hit in outcome.hits.iter_mut().take(MAX_AUTO_REINFORCE) {
                if hit.fact.status == FactStatus::Active {
                    let (new_r, _) = self.reinforce_item_internal(
                        &space,
                        &hit.fact.id,
                        &hit.fact.title,
                        "recall",
                        now_secs,
                    )?;
                    self.conn
                        .execute(
                            "UPDATE facts SET last_recalled_at = ?1 WHERE space = ?2 AND id = ?3",
                            params![now_secs, space, hit.fact.id],
                        )
                        .db()?;
                    hit.fact.last_recalled_at = Some(now_secs);
                    hit.retrievability = new_r;
                    reinforced = true;
                }
            }
        }

        let abstained = outcome.abstained_reason.is_some();
        let resp = RecallResponse {
            searched_spaces: vec![space.clone()],
            space,
            query,
            hits: outcome.hits.clone(),
            reinforced,
            used_embeddings: outcome.used_embeddings,
            reranked: false,
            abstained,
            abstained_reason: outcome.abstained_reason.clone(),
        };
        Ok((resp, outcome))
    }

    /// Retracts (forgets) a fact from a Space, keeping a tombstone audit entry while removing
    /// it from active recall, the concept graph, retention scheduling, and embeddings.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or missing fact.
    #[allow(clippy::needless_pass_by_value)]
    pub fn forget_at(
        &mut self,
        req: ForgetRequest,
        now_secs: i64,
    ) -> Result<ForgetReceipt, MemoryError> {
        let space = self.policy.resolve_write_space(req.space.as_deref())?;
        let fact_id = req.fact_id.trim();
        let Some(fact) = self.get_fact_raw(&space, fact_id)? else {
            return Err(MemoryError::NotFound(format!(
                "fact '{fact_id}' not found in space '{space}'"
            )));
        };

        let reason = req
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Forgotten by user request");

        let (entry, restored_fact_ids) = self.with_cognition_mut(&space, now_secs, |cog| {
            cog.retract_fact(fact_id, &fact.claim_id, reason, now_secs)
        })?;
        self.insert_revision_history(&entry)?;

        self.conn.execute(
            "UPDATE facts SET status = 'retracted', updated_at = ?1 WHERE space = ?2 AND id = ?3",
            params![now_secs, space, fact_id],
        ).db()?;
        self.delete_fts_row(&space, fact_id)?;
        self.conn
            .execute(
                "DELETE FROM fact_embeddings WHERE space = ?1 AND fact_id = ?2",
                params![space, fact_id],
            )
            .db()?;
        self.conn.execute(
            "DELETE FROM concept_edges WHERE space = ?1 AND (from_concept_id = ?2 OR to_concept_id = ?2)",
            params![space, fact_id],
        ).db()?;
        self.conn
            .execute(
                "DELETE FROM concepts WHERE space = ?1 AND (concept_id = ?2 OR fact_id = ?2)",
                params![space, fact_id],
            )
            .db()?;
        self.conn
            .execute(
                "DELETE FROM retention_states WHERE space = ?1 AND item_id = ?2",
                params![space, fact_id],
            )
            .db()?;
        self.scrub_consolidation_for_facts(&space, &[fact_id], now_secs)?;
        self.conn
            .execute(
                "UPDATE lessons
                 SET status = 'dropped', rule = '[forgotten]', said = NULL, wrong = NULL,
                     trigger_signature = NULL, environment_tags_json = '[]',
                     verified_steps_json = '[]', anti_patterns_json = '[]',
                     source_fact_id = NULL, dropped_at = ?1, updated_at = ?1
                 WHERE space = ?2 AND source_fact_id = ?3",
                params![now_secs, space, fact_id],
            )
            .db()?;

        for peer_id in &restored_fact_ids {
            self.conn.execute(
                "UPDATE facts SET status = 'active', updated_at = ?1 WHERE space = ?2 AND id = ?3",
                params![now_secs, space, peer_id],
            ).db()?;
            if let Some(peer) = self.get_fact_raw(&space, peer_id)? {
                self.upsert_fts_row(&peer)?;
            }
        }

        self.pipeline.notify_forget(&ForgetEvent {
            space: &space,
            fact_id,
            reason,
            restored_fact_ids: &restored_fact_ids,
            now_secs,
        })?;

        Ok(ForgetReceipt {
            space,
            fact_id: fact_id.to_owned(),
            receipt_id: entry.receipt_id,
            restored_fact_ids,
        })
    }

    /// Synthesizes a token-budgeted Markdown memory profile for one Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    #[allow(clippy::too_many_lines)]
    pub fn profile_at(
        &self,
        space_opt: Option<&str>,
        max_tokens: usize,
        include_lessons: bool,
        include_decaying: bool,
        now_secs: i64,
    ) -> Result<ProfileView, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let budget = if max_tokens == 0 {
            DEFAULT_MAX_PROFILE_TOKENS
        } else {
            max_tokens.clamp(64, 16_000)
        };

        let mut lines = vec![format!("# Memory Profile — {space}")];
        let mut standing_lessons = 0_usize;
        let mut trial_lessons = 0_usize;

        if include_lessons {
            let lessons = self.lesson_list(Some(&space), Some("active"))?;
            let standing: Vec<&LessonRecord> = lessons
                .iter()
                .filter(|l| l.status == LessonStatus::Standing)
                .collect();
            let trials: Vec<&LessonRecord> = lessons
                .iter()
                .filter(|l| l.status == LessonStatus::Trial)
                .collect();
            if !standing.is_empty() {
                lines.push(String::new());
                lines.push("## Standing Lessons".to_owned());
                for l in standing {
                    standing_lessons += 1;
                    lines.push(format!("- [#{}] {}", l.lesson_id, l.rule));
                }
            }
            if !trials.is_empty() {
                lines.push(String::new());
                lines.push("## Trial Lessons".to_owned());
                for l in trials {
                    trial_lessons += 1;
                    lines.push(format!("- [#{} trial] {}", l.lesson_id, l.rule));
                }
            }
        }

        let retention_map = self.load_retention_states(&space)?;
        let facts = self.list_active_facts(&space)?;
        let mut ranked: Vec<(FactRecord, f64, opensecond_mnemonic::ConceptHealth)> = facts
            .into_iter()
            .map(|f| {
                let (r, health) = retention_map
                    .get(&f.id)
                    .map_or((None, opensecond_mnemonic::ConceptHealth::New), |st| {
                        evaluate_retention(st, now_secs, &self.queue_policy)
                    });
                (f, r.unwrap_or(1.0), health)
            })
            .collect();

        ranked.sort_by(|a, b| {
            b.0.pinned
                .cmp(&a.0.pinned)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| b.0.updated_at.cmp(&a.0.updated_at))
                .then_with(|| a.0.id.cmp(&b.0.id))
        });

        let mut spent = approx_tokens(&lines.join("\n"));
        let mut by_category: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut included_facts = 0_usize;
        let mut decaying_items = Vec::new();

        for (fact, r, health) in ranked {
            if matches!(
                health,
                opensecond_mnemonic::ConceptHealth::Due
                    | opensecond_mnemonic::ConceptHealth::Fading
            ) {
                decaying_items.push((fact.id.clone(), fact.title.clone(), r));
            }
            let pin = if fact.pinned { "[pinned] " } else { "" };
            let bullet = format!(
                "- {pin}**{}** ({}={}): {} `{}`",
                fact.title, fact.subject, fact.attribute, fact.value, fact.id
            );
            let cost = approx_tokens(&bullet) + 1;
            if spent + cost > budget && included_facts > 0 {
                continue;
            }
            spent += cost;
            included_facts += 1;
            by_category.entry(fact.category).or_default().push(bullet);
        }

        for (category, bullets) in by_category {
            lines.push(String::new());
            lines.push(format!("## {}", title_case(&category)));
            lines.extend(bullets);
        }

        let open_conflicts = self.open_conflicts(Some(&space))?.len();
        let decaying_count = decaying_items.len();

        if (open_conflicts > 0) || (include_decaying && decaying_count > 0) {
            lines.push(String::new());
            lines.push("## Attention".to_owned());
            if open_conflicts > 0 {
                lines.push(format!(
                    "- {open_conflicts} open belief conflict(s) pending resolution."
                ));
            }
            if include_decaying {
                for (id, title, r) in decaying_items.iter().take(5) {
                    lines.push(format!(
                        "- Decaying memory `{id}` ({title}): retrievability {:.0}%",
                        r * 100.0
                    ));
                }
            }
        }

        let markdown = lines.join("\n");
        let estimated_tokens = approx_tokens(&markdown);
        Ok(ProfileView {
            space,
            markdown,
            fact_count: included_facts,
            standing_lessons,
            trial_lessons,
            open_conflicts,
            decaying_count,
            estimated_tokens,
        })
    }

    /// Inspects the full Space concept graph or a bounded neighborhood around `concept_id`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or unknown `concept_id`.
    pub fn graph_inspect_at(
        &self,
        space_opt: Option<&str>,
        concept_id: Option<&str>,
        hops: usize,
        now_secs: i64,
    ) -> Result<GraphView, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let (concepts, links, _weights, fact_links, edge_meta) = self.load_graph_parts(&space)?;
        let retention_states = self.load_retention_states(&space)?;
        build_graph_view(
            &space,
            &concepts,
            &links,
            &fact_links,
            &edge_meta,
            &retention_states,
            concept_id,
            hops,
            now_secs,
            &self.queue_policy,
        )
    }

    /// Creates or updates a standalone concept node inside one Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or storage failure.
    #[allow(clippy::needless_pass_by_value)]
    pub fn graph_upsert_concept_at(
        &mut self,
        req: GraphUpsertConceptRequest,
        now_secs: i64,
    ) -> Result<ConceptNodeView, MemoryError> {
        let space = self.policy.resolve_write_space(req.space.as_deref())?;
        let cid = req.concept_id.trim();
        if cid.is_empty() || req.title.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "concept_id and title cannot be empty".to_owned(),
            ));
        }
        self.ensure_concept_not_foreign(&space, cid)?;
        self.ensure_space_row(&space, now_secs)?;

        let topics_json = serde_json::to_string(&req.topics)?;
        let sources_json = serde_json::to_string(&vec![format!("concept:{cid}")])?;
        self.conn
            .execute(
                "INSERT INTO concepts (
                space, concept_id, fact_id, title, intuition, formal_anchor, where_it_breaks,
                topics_json, sources_json, created_at, updated_at
             ) VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
             ON CONFLICT(space, concept_id) DO UPDATE SET
                title = excluded.title,
                intuition = excluded.intuition,
                formal_anchor = excluded.formal_anchor,
                where_it_breaks = excluded.where_it_breaks,
                topics_json = excluded.topics_json,
                updated_at = excluded.updated_at",
                params![
                    space,
                    cid,
                    req.title.trim(),
                    req.intuition.trim(),
                    req.formal_anchor,
                    req.where_it_breaks,
                    topics_json,
                    sources_json,
                    now_secs
                ],
            )
            .db()?;
        let _ = self.ensure_initial_retention(&space, cid, req.title.trim(), false, now_secs)?;
        let view = self.graph_inspect_at(Some(&space), Some(cid), 1, now_secs)?;
        view.nodes
            .into_iter()
            .next()
            .ok_or_else(|| MemoryError::NotFound(format!("concept '{cid}' not found")))
    }

    /// Creates or updates a weighted directed concept-graph edge inside one Space.
    ///
    /// Strictly refuses cross-Space endpoint references using `opensecond-scope`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, cross-Space refusal, or invalid input.
    pub fn graph_link_at(
        &mut self,
        req: GraphLinkRequest,
        now_secs: i64,
    ) -> Result<ConceptEdgeView, MemoryError> {
        let space = self.policy.resolve_write_space(req.space.as_deref())?;
        let from = req.from.trim();
        let to = req.to.trim();
        if from.is_empty() || to.is_empty() {
            return Err(MemoryError::InvalidInput(
                "concept identifiers cannot be empty".to_owned(),
            ));
        }
        if from == to {
            return Err(MemoryError::InvalidInput(format!(
                "cannot link concept '{from}' to itself"
            )));
        }
        let kind = parse_link_kind(&req.kind)?;
        let weight = req.weight.unwrap_or(1.0);
        if !weight.is_finite() || !(0.1..=2.0).contains(&weight) {
            return Err(MemoryError::InvalidInput(
                "weight must be finite and within 0.1..=2.0".to_owned(),
            ));
        }

        self.ensure_concept_not_foreign(&space, from)?;
        self.ensure_concept_not_foreign(&space, to)?;
        self.ensure_space_row(&space, now_secs)?;

        let from_exists = self.concept_exists(&space, from)?;
        if !from_exists {
            let title = req.from_title.as_deref().unwrap_or(from);
            self.ensure_concept_exists_or_create(&space, from, title, now_secs)?;
        }
        let to_exists = self.concept_exists(&space, to)?;
        if !to_exists {
            let title = req.to_title.as_deref().unwrap_or(to);
            self.ensure_concept_exists_or_create(&space, to, title, now_secs)?;
        }

        let kind_label = link_kind_str(kind);
        self.upsert_edge_row(
            &space,
            from,
            to,
            kind_label,
            weight,
            req.rationale.as_deref(),
            now_secs,
        )?;
        Ok(ConceptEdgeView {
            space,
            from_concept_id: from.to_owned(),
            to_concept_id: to.to_owned(),
            kind: kind_label.to_owned(),
            weight,
            rationale: req.rationale,
            created_at: now_secs,
            updated_at: now_secs,
        })
    }

    /// Removes a directed concept-graph edge inside one Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or invalid link kind.
    pub fn graph_unlink(
        &mut self,
        space_opt: Option<&str>,
        from: &str,
        to: &str,
        kind: &str,
    ) -> Result<bool, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let kind_label = link_kind_str(parse_link_kind(kind)?);
        let changed = self
            .conn
            .execute(
                "DELETE FROM concept_edges
             WHERE space = ?1 AND from_concept_id = ?2 AND to_concept_id = ?3 AND link_kind = ?4",
                params![space, from.trim(), to.trim(), kind_label],
            )
            .db()?;
        Ok(changed > 0)
    }

    /// Logs a new lesson/correction or structured procedural playbook (trial by default, or
    /// standing if requested).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or empty rule.
    #[allow(clippy::needless_pass_by_value)]
    pub fn lesson_log_at(
        &mut self,
        req: LogLessonRequest,
        now_secs: i64,
    ) -> Result<LessonRecord, MemoryError> {
        let space = self.policy.resolve_write_space(req.space.as_deref())?;
        let rule = req.rule.trim();
        if rule.is_empty() {
            return Err(MemoryError::InvalidInput(
                "lesson rule cannot be empty".to_owned(),
            ));
        }
        self.ensure_space_row(&space, now_secs)?;
        let status = if req.standing {
            LessonStatus::Standing
        } else {
            LessonStatus::Trial
        };
        let promoted_at = req.standing.then_some(now_secs);
        let last_verified_at = req.standing.then_some(now_secs);
        let source = req
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("mcp");
        let trigger_signature = req
            .trigger_signature
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let env_tags = normalize_env_tags(&req.environment_tags);
        let verified_steps: Vec<String> = req
            .verified_steps
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let anti_patterns: Vec<String> = req
            .anti_patterns
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let source_fact_id = req
            .source_fact_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let env_json = serde_json::to_string(&env_tags)?;
        let steps_json = serde_json::to_string(&verified_steps)?;
        let anti_json = serde_json::to_string(&anti_patterns)?;

        self.conn
            .execute(
                "INSERT INTO lessons (
                    space, rule, said, wrong, status, source, created_at, updated_at,
                    promoted_at, dropped_at, trigger_signature, environment_tags_json,
                    verified_steps_json, anti_patterns_json, success_count, failure_count,
                    last_verified_at, version, source_fact_id
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, NULL, ?9, ?10, ?11, ?12, 0, 0, ?13, 1, ?14
                 )",
                params![
                    space,
                    rule,
                    req.said,
                    req.wrong,
                    status.as_str(),
                    source,
                    now_secs,
                    promoted_at,
                    trigger_signature,
                    env_json,
                    steps_json,
                    anti_json,
                    last_verified_at,
                    source_fact_id,
                ],
            )
            .db()?;
        let lesson_id = self.conn.last_insert_rowid();
        self.get_lesson(&space, lesson_id)
    }

    /// Lists lessons/playbooks in one Space filtered by status (`active`, `trial`, `standing`,
    /// `dropped`, `all`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or invalid status filter.
    pub fn lesson_list(
        &self,
        space_opt: Option<&str>,
        status_opt: Option<&str>,
    ) -> Result<Vec<LessonRecord>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let filter = status_opt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("active")
            .to_ascii_lowercase();
        let (sql, bind_status): (&str, Option<&str>) = match filter.as_str() {
            "active" => (
                "SELECT lesson_id, space, rule, said, wrong, status, source, created_at, updated_at,
                        promoted_at, dropped_at, trigger_signature, environment_tags_json,
                        verified_steps_json, anti_patterns_json, success_count, failure_count,
                        last_verified_at, version, source_fact_id
                 FROM lessons WHERE space = ?1 AND status IN ('trial', 'standing')
                 ORDER BY status ASC, success_count DESC, lesson_id ASC",
                None,
            ),
            "all" => (
                "SELECT lesson_id, space, rule, said, wrong, status, source, created_at, updated_at,
                        promoted_at, dropped_at, trigger_signature, environment_tags_json,
                        verified_steps_json, anti_patterns_json, success_count, failure_count,
                        last_verified_at, version, source_fact_id
                 FROM lessons WHERE space = ?1 ORDER BY lesson_id ASC",
                None,
            ),
            "trial" | "standing" | "dropped" => (
                "SELECT lesson_id, space, rule, said, wrong, status, source, created_at, updated_at,
                        promoted_at, dropped_at, trigger_signature, environment_tags_json,
                        verified_steps_json, anti_patterns_json, success_count, failure_count,
                        last_verified_at, version, source_fact_id
                 FROM lessons WHERE space = ?1 AND status = ?2
                 ORDER BY success_count DESC, lesson_id ASC",
                Some(filter.as_str()),
            ),
            other => {
                return Err(MemoryError::InvalidInput(format!(
                    "unknown lesson status filter '{other}'; expected active, trial, standing, dropped, or all"
                )));
            }
        };

        let mut stmt = self.conn.prepare(sql).db()?;
        let rows = if let Some(st) = bind_status {
            stmt.query_map(params![space, st], row_to_lesson).db()?
        } else {
            stmt.query_map(params![space], row_to_lesson).db()?
        };
        let mut out = Vec::new();
        for row in rows {
            out.push(row.db()?);
        }
        Ok(out)
    }

    /// Promotes a trial lesson to a standing rule inside `space_opt`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, cross-Space mismatch, or missing lesson.
    pub fn lesson_promote_at(
        &mut self,
        space_opt: Option<&str>,
        lesson_id: i64,
        new_rule: Option<&str>,
        now_secs: i64,
    ) -> Result<LessonRecord, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let existing_space = self.lesson_space(lesson_id)?;
        self.policy.assert_same_space(&space, &existing_space)?;

        if let Some(rule) = new_rule.map(str::trim).filter(|s| !s.is_empty()) {
            self.conn
                .execute(
                    "UPDATE lessons
                     SET rule = ?1, status = 'standing', promoted_at = ?2, dropped_at = NULL,
                         last_verified_at = ?2, version = version + 1, updated_at = ?2
                     WHERE space = ?3 AND lesson_id = ?4",
                    params![rule, now_secs, space, lesson_id],
                )
                .db()?;
        } else {
            self.conn
                .execute(
                    "UPDATE lessons
                     SET status = 'standing', promoted_at = ?1, dropped_at = NULL,
                         last_verified_at = ?1, updated_at = ?1
                     WHERE space = ?2 AND lesson_id = ?3",
                    params![now_secs, space, lesson_id],
                )
                .db()?;
        }
        self.get_lesson(&space, lesson_id)
    }

    /// Drops a lesson inside `space_opt`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, cross-Space mismatch, or missing lesson.
    pub fn lesson_drop_at(
        &mut self,
        space_opt: Option<&str>,
        lesson_id: i64,
        now_secs: i64,
    ) -> Result<LessonRecord, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let existing_space = self.lesson_space(lesson_id)?;
        self.policy.assert_same_space(&space, &existing_space)?;

        self.conn
            .execute(
                "UPDATE lessons SET status = 'dropped', dropped_at = ?1, updated_at = ?1
                 WHERE space = ?2 AND lesson_id = ?3",
                params![now_secs, space, lesson_id],
            )
            .db()?;
        self.get_lesson(&space, lesson_id)
    }

    /// Records a verified execution outcome (`success` or `failure`) against a procedural
    /// playbook/lesson, automatically promoting proven trial playbooks (`success_count >= 2`
    /// with `failure_count == 0`) to `standing`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, dropped lesson, or missing lesson.
    pub fn lesson_feedback_at(
        &mut self,
        space_opt: Option<&str>,
        lesson_id: i64,
        outcome: PlaybookOutcome,
        note: Option<&str>,
        now_secs: i64,
    ) -> Result<LessonRecord, MemoryError> {
        let existing_space = self.lesson_space(lesson_id)?;
        let space = if space_opt.is_some() {
            let resolved = self.policy.resolve_write_space(space_opt)?;
            self.policy.assert_same_space(&resolved, &existing_space)?;
            resolved
        } else {
            self.policy.resolve_write_space(Some(&existing_space))?
        };
        let current = self.get_lesson(&space, lesson_id)?;
        if current.status == LessonStatus::Dropped {
            return Err(MemoryError::Conflict(format!(
                "lesson #{lesson_id} is dropped and cannot receive playbook feedback"
            )));
        }

        match outcome {
            PlaybookOutcome::Success => {
                let next_success = current.success_count.saturating_add(1);
                let auto_promote = current.status == LessonStatus::Trial
                    && next_success >= 2
                    && current.failure_count == 0;
                if auto_promote {
                    self.conn
                        .execute(
                            "UPDATE lessons
                             SET success_count = success_count + 1,
                                 status = 'standing',
                                 promoted_at = COALESCE(promoted_at, ?1),
                                 last_verified_at = ?1,
                                 updated_at = ?1
                             WHERE space = ?2 AND lesson_id = ?3",
                            params![now_secs, space, lesson_id],
                        )
                        .db()?;
                } else {
                    self.conn
                        .execute(
                            "UPDATE lessons
                             SET success_count = success_count + 1,
                                 last_verified_at = ?1,
                                 updated_at = ?1
                             WHERE space = ?2 AND lesson_id = ?3",
                            params![now_secs, space, lesson_id],
                        )
                        .db()?;
                }
            }
            PlaybookOutcome::Failure => {
                let cleaned_note = note
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if let Some(reason) = cleaned_note {
                    self.conn
                        .execute(
                            "UPDATE lessons
                             SET failure_count = failure_count + 1,
                                 wrong = ?1,
                                 updated_at = ?2
                             WHERE space = ?3 AND lesson_id = ?4",
                            params![reason, now_secs, space, lesson_id],
                        )
                        .db()?;
                } else {
                    self.conn
                        .execute(
                            "UPDATE lessons
                             SET failure_count = failure_count + 1,
                                 updated_at = ?1
                             WHERE space = ?2 AND lesson_id = ?3",
                            params![now_secs, space, lesson_id],
                        )
                        .db()?;
                }
            }
        }
        self.get_lesson(&space, lesson_id)
    }

    /// Permanently scrubs and drops a lesson/playbook so it can never leak into recall, profiles,
    /// or hook auto-surfacing (`0%` stale-lesson leakage).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or missing lesson.
    pub fn lesson_forget_at(
        &mut self,
        space_opt: Option<&str>,
        lesson_id: i64,
        now_secs: i64,
    ) -> Result<LessonRecord, MemoryError> {
        let existing_space = self.lesson_space(lesson_id)?;
        let space = if space_opt.is_some() {
            let resolved = self.policy.resolve_write_space(space_opt)?;
            self.policy.assert_same_space(&resolved, &existing_space)?;
            resolved
        } else {
            self.policy.resolve_write_space(Some(&existing_space))?
        };
        self.conn
            .execute(
                "UPDATE lessons
                 SET status = 'dropped',
                     rule = '[forgotten]',
                     said = NULL,
                     wrong = NULL,
                     trigger_signature = NULL,
                     environment_tags_json = '[]',
                     verified_steps_json = '[]',
                     anti_patterns_json = '[]',
                     source_fact_id = NULL,
                     dropped_at = ?1,
                     updated_at = ?1
                 WHERE space = ?2 AND lesson_id = ?3",
                params![now_secs, space, lesson_id],
            )
            .db()?;
        self.get_lesson(&space, lesson_id)
    }

    /// Matches and ranks active procedural playbooks across permitted Spaces for `query` and
    /// optional `env_tags`. Dropped/forgotten playbooks are strictly excluded.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    pub fn match_playbooks(
        &self,
        space_opt: Option<&str>,
        spaces: &[String],
        query: &str,
        env_tags: &[String],
        limit: usize,
    ) -> Result<Vec<PlaybookMatch>, MemoryError> {
        let db_spaces = self.list_db_spaces()?;
        let target_spaces = self
            .policy
            .resolve_read_spaces(space_opt, spaces, db_spaces)?;
        let mut active_lessons = Vec::new();
        for sp in &target_spaces {
            if let Ok(mut rows) = self.lesson_list(Some(sp), Some("active")) {
                active_lessons.append(&mut rows);
            }
        }
        Ok(crate::procedural::match_playbooks(
            query,
            env_tags,
            &active_lessons,
            limit.clamp(1, 20),
        ))
    }

    /// Records closed-loop utility feedback (`helpful`, `unused`, `wrong`, `outdated`) for one
    /// or more recalled facts, updating FSRS-5 retention, confidence, and belief revision.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, empty `fact_ids`, forbidden Space, or DB error.
    #[allow(clippy::too_many_lines, clippy::needless_pass_by_value)]
    pub fn record_feedback_at(
        &mut self,
        req: FeedbackRequest,
        now_secs: i64,
    ) -> Result<FeedbackReceipt, MemoryError> {
        if self.policy.is_readonly() {
            return Err(MemoryError::ReadOnly);
        }
        let mut unique_ids = Vec::new();
        let mut seen = BTreeSet::new();
        for raw in &req.fact_ids {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
                unique_ids.push(trimmed.to_owned());
            }
        }
        if unique_ids.is_empty() {
            return Err(MemoryError::InvalidInput(
                "fact_ids cannot be empty".to_owned(),
            ));
        }

        let explicit_space = match req
            .space
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(sp) => Some(self.policy.resolve_write_space(Some(sp))?),
            None => None,
        };
        let reason_text = req
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(match req.outcome {
                FeedbackOutcome::Helpful => "Confirmed helpful during recall",
                FeedbackOutcome::Unused => "Returned during recall but unused",
                FeedbackOutcome::Wrong => "Flagged incorrect by recall feedback",
                FeedbackOutcome::Outdated => "Flagged outdated by recall feedback",
            });
        let replacement = req
            .replacement_value
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let query_str = req
            .query
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut applied = Vec::new();
        let mut missing_fact_ids = Vec::new();

        for fact_id in &unique_ids {
            let resolved_space = if let Some(sp) = explicit_space.as_ref() {
                sp.clone()
            } else {
                let maybe_space: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT space FROM facts WHERE id = ?1",
                        [fact_id.as_str()],
                        |r| r.get(0),
                    )
                    .optional()
                    .db()?;
                let Some(found_space) = maybe_space else {
                    missing_fact_ids.push(fact_id.clone());
                    continue;
                };
                self.policy.resolve_write_space(Some(&found_space))?
            };

            let Some(fact) = self.get_fact_raw(&resolved_space, fact_id)? else {
                missing_fact_ids.push(fact_id.clone());
                continue;
            };

            let current_conf: f64 = self
                .conn
                .query_row(
                    "SELECT COALESCE(confidence, 0.9) FROM facts WHERE space = ?1 AND id = ?2",
                    params![resolved_space, fact_id],
                    |r| r.get(0),
                )
                .optional()
                .db()?
                .unwrap_or_else(|| fact.authority.confidence());
            let confidence_after = adjusted_confidence_after_feedback(current_conf, req.outcome);

            let counter_col = match req.outcome {
                FeedbackOutcome::Helpful => "helpful_count",
                FeedbackOutcome::Unused => "unused_count",
                FeedbackOutcome::Wrong => "wrong_count",
                FeedbackOutcome::Outdated => "outdated_count",
            };
            let update_sql = format!(
                "UPDATE facts
                 SET {counter_col} = {counter_col} + 1,
                     confidence = ?1,
                     last_feedback_at = ?2,
                     updated_at = CASE WHEN ?3 IN ('wrong', 'outdated') THEN ?2 ELSE updated_at END
                 WHERE space = ?4 AND id = ?5"
            );
            self.conn
                .execute(
                    &update_sql,
                    params![
                        confidence_after,
                        now_secs,
                        req.outcome.as_str(),
                        resolved_space,
                        fact_id,
                    ],
                )
                .db()?;

            let mut fsrs_stability_days = None;
            let mut fsrs_retrievability = None;
            if let Some(rating) = feedback_to_fsrs_rating(req.outcome)
                && let Some(row) = self.load_retention_row(&resolved_space, fact_id)?
            {
                let state = make_concept_state(
                    &resolved_space,
                    fact_id,
                    row.difficulty,
                    row.stability,
                    row.last_review_at,
                    row.next_due_at,
                    row.review_count,
                    row.lapses,
                );
                if let Ok((elapsed_days, fsrs_out)) = apply_review(
                    state.memory,
                    row.last_review_at,
                    rating,
                    now_secs,
                    &self.params,
                ) {
                    #[allow(clippy::cast_possible_truncation)]
                    let next_due = now_secs.saturating_add(
                        ((fsrs_out.next_interval_days * SECONDS_PER_DAY).round() as i64).max(1),
                    );
                    let review_count = row.review_count.saturating_add(1);
                    let lapses =
                        if state.memory.is_some() && rating == opensecond_mnemonic::Rating::Again {
                            row.lapses.saturating_add(1)
                        } else {
                            row.lapses
                        };
                    let outcome_label = format!("feedback:{}", req.outcome.as_str());
                    self.conn
                        .execute(
                            "UPDATE retention_states SET
                                difficulty = ?1, stability = ?2, last_retrievability = ?3,
                                last_review_at = ?4, next_due_at = ?5, review_count = ?6,
                                lapses = ?7, last_outcome = ?8, updated_at = ?4
                             WHERE space = ?9 AND item_id = ?10",
                            params![
                                fsrs_out.state.difficulty,
                                fsrs_out.state.stability,
                                fsrs_out.retrievability_before,
                                now_secs,
                                next_due,
                                review_count,
                                lapses,
                                outcome_label,
                                resolved_space,
                                fact_id,
                            ],
                        )
                        .db()?;
                    let review_id = format!("fbrev-{now_secs}-{review_count}-{fact_id}");
                    self.conn
                        .execute(
                            "INSERT OR REPLACE INTO retention_reviews (
                                review_id, space, item_id, outcome, rating, elapsed_days,
                                retrievability_before, difficulty_after, stability_after,
                                scheduled_interval_days, note, reviewed_at
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                            params![
                                review_id,
                                resolved_space,
                                fact_id,
                                outcome_label,
                                rating.to_string(),
                                elapsed_days,
                                fsrs_out.retrievability_before,
                                fsrs_out.state.difficulty,
                                fsrs_out.state.stability,
                                fsrs_out.next_interval_days,
                                reason_text,
                                now_secs,
                            ],
                        )
                        .db()?;
                    let updated_state = make_concept_state(
                        &resolved_space,
                        fact_id,
                        Some(fsrs_out.state.difficulty),
                        Some(fsrs_out.state.stability),
                        Some(now_secs),
                        Some(next_due),
                        review_count,
                        lapses,
                    );
                    fsrs_stability_days = Some(fsrs_out.state.stability);
                    fsrs_retrievability =
                        evaluate_retention(&updated_state, now_secs, &self.queue_policy).0;
                }
            }

            let mut status_after = fact.status;
            let mut superseded_by_fact_id = None;
            let mut revision_receipt_id = None;

            if matches!(
                req.outcome,
                FeedbackOutcome::Wrong | FeedbackOutcome::Outdated
            ) {
                if let Some(new_val) = replacement.as_ref().filter(|_| unique_ids.len() == 1) {
                    let receipt = self.remember_at(
                        RememberRequest {
                            space: Some(resolved_space.clone()),
                            subject: Some(fact.subject.clone()),
                            attribute: Some(fact.attribute.clone()),
                            value: new_val.clone(),
                            title: Some(fact.title.clone()),
                            category: Some(fact.category.clone()),
                            authority: Some(fact.authority),
                            source: Some("memory_feedback".to_owned()),
                            evidence: Some(reason_text.to_owned()),
                            tags: fact.tags.clone(),
                            pinned: fact.pinned,
                            valid_from: Some(now_secs.max(fact.valid_from.saturating_add(1))),
                            valid_until: None,
                            links: Vec::new(),
                        },
                        now_secs,
                    )?;
                    self.conn
                        .execute(
                            "UPDATE facts SET status = 'superseded', superseded_by = ?1, updated_at = ?2
                             WHERE space = ?3 AND id = ?4",
                            params![receipt.fact.id, now_secs, resolved_space, fact_id],
                        )
                        .db()?;
                    self.delete_fts_row(&resolved_space, fact_id)?;
                    self.scrub_consolidation_for_facts(
                        &resolved_space,
                        &[fact_id.as_str()],
                        now_secs,
                    )?;
                    status_after = FactStatus::Superseded;
                    superseded_by_fact_id = Some(receipt.fact.id);
                    revision_receipt_id = Some(receipt.claim_id);
                } else {
                    let entry = self.with_cognition_mut(&resolved_space, now_secs, |cog| {
                        cog.record_feedback_contest(
                            fact_id,
                            &fact.claim_id,
                            &fact.slot_key,
                            req.outcome,
                            reason_text,
                            now_secs,
                        )
                    })?;
                    self.insert_revision_history(&entry)?;
                    self.conn
                        .execute(
                            "UPDATE facts SET status = 'contested', updated_at = ?1
                             WHERE space = ?2 AND id = ?3",
                            params![now_secs, resolved_space, fact_id],
                        )
                        .db()?;
                    self.delete_fts_row(&resolved_space, fact_id)?;
                    self.scrub_consolidation_for_facts(
                        &resolved_space,
                        &[fact_id.as_str()],
                        now_secs,
                    )?;
                    status_after = FactStatus::Contested;
                    revision_receipt_id = Some(entry.receipt_id);
                }
            }

            let fb_id = format!("fb-{now_secs}-{}-{}", applied.len(), fact_id);
            self.conn
                .execute(
                    "INSERT INTO recall_feedback (
                        feedback_id, space, fact_id, outcome, reason, query,
                        confidence_after, status_after, recorded_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        fb_id,
                        resolved_space,
                        fact_id,
                        req.outcome.as_str(),
                        reason_text,
                        query_str,
                        confidence_after,
                        status_after.as_str(),
                        now_secs,
                    ],
                )
                .db()?;

            applied.push(FactFeedbackItemResult {
                fact_id: fact_id.clone(),
                space: resolved_space,
                outcome: req.outcome,
                status_after,
                confidence_after,
                superseded_by_fact_id,
                fsrs_stability_days,
                fsrs_retrievability,
                revision_receipt_id,
            });
        }

        let utility = self.utility_stats(explicit_space.as_deref())?;
        Ok(FeedbackReceipt {
            outcome: req.outcome,
            applied,
            missing_fact_ids,
            utility,
            recorded_at: now_secs,
        })
    }

    /// Aggregates closed-loop recall utility telemetry (`helpful`, `unused`, `wrong`, `outdated`,
    /// `hit_rate`, `utility_ratio`) for one Space or across all visible Spaces (`None` / `"*"`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or SQLite query failure.
    pub fn utility_stats(&self, space_opt: Option<&str>) -> Result<FactUtilityStats, MemoryError> {
        let trimmed = space_opt.map(str::trim).filter(|s| !s.is_empty());
        let spaces = match trimmed {
            None | Some("*") => self.visible_spaces()?,
            Some(sp) => vec![self.policy.resolve_space(Some(sp))?],
        };
        let mut helpful = 0_u64;
        let mut unused = 0_u64;
        let mut wrong = 0_u64;
        let mut outdated = 0_u64;
        let mut last_fb: Option<i64> = None;

        for sp in &spaces {
            let (h, u, w, o, ts): (i64, i64, i64, i64, Option<i64>) = self
                .conn
                .query_row(
                    "SELECT COALESCE(SUM(helpful_count), 0),
                            COALESCE(SUM(unused_count), 0),
                            COALESCE(SUM(wrong_count), 0),
                            COALESCE(SUM(outdated_count), 0),
                            MAX(last_feedback_at)
                     FROM facts WHERE space = ?1",
                    [sp],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .db()?;
            helpful = helpful.saturating_add(u64::try_from(h.max(0)).unwrap_or(0));
            unused = unused.saturating_add(u64::try_from(u.max(0)).unwrap_or(0));
            wrong = wrong.saturating_add(u64::try_from(w.max(0)).unwrap_or(0));
            outdated = outdated.saturating_add(u64::try_from(o.max(0)).unwrap_or(0));
            if let Some(t) = ts {
                last_fb = Some(last_fb.map_or(t, |cur| cur.max(t)));
            }
        }

        Ok(compute_utility_stats(
            helpful, unused, wrong, outdated, last_fb,
        ))
    }

    /// Lists all visible Spaces filtered strictly by [`AccessPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    pub fn list_spaces_at(&self, now_secs: i64) -> Result<Vec<SpaceSummary>, MemoryError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT space FROM spaces
             UNION
             SELECT DISTINCT space FROM facts
             UNION
             SELECT DISTINCT space FROM concepts
             UNION
             SELECT DISTINCT space FROM lessons",
            )
            .db()?;
        let mut db_spaces = Vec::new();
        for row in stmt.query_map([], |r| r.get::<_, String>(0)).db()? {
            db_spaces.push(row.db()?);
        }
        let visible = self.policy.filter_visible_spaces(db_spaces);
        let mut summaries = Vec::with_capacity(visible.len());
        for sp in visible {
            let active_facts: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM facts WHERE space = ?1 AND status = 'active'",
                    [&sp],
                    |r| r.get(0),
                )
                .db()?;
            let concepts: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM concepts WHERE space = ?1",
                    [&sp],
                    |r| r.get(0),
                )
                .db()?;
            let active_lessons: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM lessons WHERE space = ?1 AND status IN ('trial', 'standing')",
                [&sp],
                |r| r.get(0),
            ).db()?;
            let open_conflicts = self.open_conflicts_for_space(&sp)?.len();
            let retention_states = self.load_retention_states(&sp)?;
            let due_items = retention_states
                .values()
                .filter(|st| {
                    matches!(
                        evaluate_retention(st, now_secs, &self.queue_policy).1,
                        opensecond_mnemonic::ConceptHealth::Due
                    )
                })
                .count();
            summaries.push(SpaceSummary {
                space: sp,
                active_facts: usize::try_from(active_facts).unwrap_or(0),
                concepts: usize::try_from(concepts).unwrap_or(0),
                active_lessons: usize::try_from(active_lessons).unwrap_or(0),
                open_conflicts,
                due_items,
            });
        }
        Ok(summaries)
    }

    /// Computes detailed Space statistics and FSRS-5 due queue ordered by `opensecond-mnemonic`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    #[allow(clippy::too_many_lines)]
    pub fn stats_at(
        &self,
        space_opt: Option<&str>,
        now_secs: i64,
    ) -> Result<MemoryStats, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let active_facts = self.count_facts(&space, "active")?;
        let superseded_facts = self.count_facts(&space, "superseded")?;
        let contested_facts = self.count_facts(&space, "contested")?;
        let retracted_facts = self.count_facts(&space, "retracted")?;
        let held_facts = self.count_facts(&space, "held")?;

        let concepts_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM concepts WHERE space = ?1",
                [&space],
                |r| r.get(0),
            )
            .db()?;
        let edges_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM concept_edges WHERE space = ?1",
                [&space],
                |r| r.get(0),
            )
            .db()?;
        let standing_lessons = self.count_lessons(&space, "standing")?;
        let trial_lessons = self.count_lessons(&space, "trial")?;
        let dropped_lessons = self.count_lessons(&space, "dropped")?;
        let open_conflicts = self.open_conflicts_for_space(&space)?.len();

        let (concepts, links, _weights, _fact_links, _edge_meta) = self.load_graph_parts(&space)?;
        let retention_states = self.load_retention_states(&space)?;
        let retention_rows = self.load_retention_rows(&space)?;

        let mut health_new = 0_usize;
        let mut health_solid = 0_usize;
        let mut health_fading = 0_usize;
        let mut health_due = 0_usize;
        for st in retention_states.values() {
            match evaluate_retention(st, now_secs, &self.queue_policy).1 {
                opensecond_mnemonic::ConceptHealth::New => health_new += 1,
                opensecond_mnemonic::ConceptHealth::Solid => health_solid += 1,
                opensecond_mnemonic::ConceptHealth::Fading => health_fading += 1,
                opensecond_mnemonic::ConceptHealth::Due => health_due += 1,
            }
        }

        let state_by_cid: std::collections::HashMap<_, _> = retention_states
            .iter()
            .map(|(k, v)| (opensecond_mnemonic::ConceptId::new(k.as_str()), v.clone()))
            .collect();
        let graph = opensecond_mnemonic::ConceptGraph::new(&concepts, &links);
        let queue_items = queue::build_queue(
            &concepts,
            &state_by_cid,
            &graph,
            MnemonicTimestamp::from_unix_secs(now_secs),
            &self.queue_policy,
        );
        let due_queue = queue_items
            .into_iter()
            .take(20)
            .filter_map(|qi| {
                let id = qi.concept_id.as_str();
                let row = retention_rows.get(id)?;
                Some(RetentionItemView {
                    item_id: id.to_owned(),
                    space: space.clone(),
                    title: row.title.clone(),
                    difficulty: row.difficulty,
                    stability_days: row.stability,
                    retrievability: qi.retrievability,
                    health: health_str(qi.health).to_owned(),
                    review_count: row.review_count,
                    lapses: row.lapses,
                    last_review_at: row.last_review_at,
                    next_due_at: row.next_due_at,
                })
            })
            .collect();

        let utility = self.utility_stats(Some(&space))?;
        let active_playbooks = self
            .lesson_list(Some(&space), Some("active"))?
            .iter()
            .filter(|l| is_structured_playbook(l))
            .count();

        Ok(MemoryStats {
            space,
            active_facts,
            superseded_facts,
            contested_facts,
            retracted_facts,
            held_facts,
            concepts: usize::try_from(concepts_count).unwrap_or(0),
            edges: usize::try_from(edges_count).unwrap_or(0),
            standing_lessons,
            trial_lessons,
            dropped_lessons,
            open_conflicts,
            health_new,
            health_solid,
            health_fading,
            health_due,
            due_queue,
            utility,
            active_playbooks,
        })
    }

    /// Applies an explicit FSRS-5 review (`boost`, `easy`, `good`, `hard`, `again`) to an item.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, invalid outcome, or missing item.
    #[allow(clippy::too_many_lines)]
    pub fn review_item_at(
        &mut self,
        space_opt: Option<&str>,
        item_id: &str,
        outcome: &str,
        note: Option<&str>,
        now_secs: i64,
    ) -> Result<RetentionReviewReceipt, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let (label, rating) = parse_review_outcome(outcome)?;
        let row = self
            .load_retention_row(&space, item_id.trim())?
            .ok_or_else(|| {
                MemoryError::NotFound(format!(
                    "retention item '{item_id}' not found in space '{space}'"
                ))
            })?;
        let state = make_concept_state(
            &space,
            item_id.trim(),
            row.difficulty,
            row.stability,
            row.last_review_at,
            row.next_due_at,
            row.review_count,
            row.lapses,
        );
        let (elapsed_days, fsrs_out) = apply_review(
            state.memory,
            row.last_review_at,
            rating,
            now_secs,
            &self.params,
        )?;
        let next_due = now_secs.saturating_add(
            #[allow(clippy::cast_possible_truncation)]
            ((fsrs_out.next_interval_days * SECONDS_PER_DAY).round() as i64).max(1),
        );
        let review_count = row.review_count.saturating_add(1);
        let lapses = if state.memory.is_some() && rating == opensecond_mnemonic::Rating::Again {
            row.lapses.saturating_add(1)
        } else {
            row.lapses
        };
        self.conn
            .execute(
                "UPDATE retention_states SET
                difficulty = ?1, stability = ?2, last_retrievability = ?3,
                last_review_at = ?4, next_due_at = ?5, review_count = ?6,
                lapses = ?7, last_outcome = ?8, updated_at = ?4
             WHERE space = ?9 AND item_id = ?10",
                params![
                    fsrs_out.state.difficulty,
                    fsrs_out.state.stability,
                    fsrs_out.retrievability_before,
                    now_secs,
                    next_due,
                    review_count,
                    lapses,
                    label,
                    space,
                    item_id.trim(),
                ],
            )
            .db()?;
        let review_id = format!("rrev-{now_secs}-{review_count}-{}", item_id.trim());
        self.conn
            .execute(
                "INSERT INTO retention_reviews (
                review_id, space, item_id, outcome, rating, elapsed_days,
                retrievability_before, difficulty_after, stability_after,
                scheduled_interval_days, note, reviewed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    review_id,
                    space,
                    item_id.trim(),
                    label,
                    rating.to_string(),
                    elapsed_days,
                    fsrs_out.retrievability_before,
                    fsrs_out.state.difficulty,
                    fsrs_out.state.stability,
                    fsrs_out.next_interval_days,
                    note,
                    now_secs,
                ],
            )
            .db()?;
        let updated_state = make_concept_state(
            &space,
            item_id.trim(),
            Some(fsrs_out.state.difficulty),
            Some(fsrs_out.state.stability),
            Some(now_secs),
            Some(next_due),
            review_count,
            lapses,
        );
        let (live_r, health) = evaluate_retention(&updated_state, now_secs, &self.queue_policy);
        Ok(RetentionReviewReceipt {
            review_id,
            item: RetentionItemView {
                item_id: item_id.trim().to_owned(),
                space,
                title: row.title,
                difficulty: Some(fsrs_out.state.difficulty),
                stability_days: Some(fsrs_out.state.stability),
                retrievability: live_r,
                health: health_str(health).to_owned(),
                review_count,
                lapses,
                last_review_at: Some(now_secs),
                next_due_at: Some(next_due),
            },
            outcome: label.to_owned(),
            rating: rating.to_string(),
            elapsed_days,
            retrievability_before: fsrs_out.retrievability_before,
            next_interval_days: fsrs_out.next_interval_days,
            stability_ratio: fsrs_out.stability_ratio,
            reviewed_at: now_secs,
        })
    }

    /// Lists revision history entries for one Space (optionally filtered by `fact_id`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    pub fn revision_history(
        &self,
        space_opt: Option<&str>,
        fact_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RevisionHistoryEntry>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let limit_i64 = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        let mut out = Vec::new();
        if let Some(fid) = fact_id.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT receipt_id, space, fact_id, claim_id, slot_key, outcome, authority,
                        source, evidence, superseded_fact_ids_json, incumbent_fact_id,
                        conflict_id, reason, at_secs
                 FROM revision_history
                 WHERE space = ?1 AND fact_id = ?2
                 ORDER BY at_secs DESC, receipt_id DESC
                 LIMIT ?3",
                )
                .db()?;
            for row in stmt
                .query_map(params![space, fid, limit_i64], row_to_history)
                .db()?
            {
                out.push(row.db()?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT receipt_id, space, fact_id, claim_id, slot_key, outcome, authority,
                        source, evidence, superseded_fact_ids_json, incumbent_fact_id,
                        conflict_id, reason, at_secs
                 FROM revision_history
                 WHERE space = ?1
                 ORDER BY at_secs DESC, receipt_id DESC
                 LIMIT ?2",
                )
                .db()?;
            for row in stmt
                .query_map(params![space, limit_i64], row_to_history)
                .db()?
            {
                out.push(row.db()?);
            }
        }
        Ok(out)
    }

    /// Lists open belief conflicts inside one Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or cognition/storage failure.
    pub fn open_conflicts(
        &self,
        space_opt: Option<&str>,
    ) -> Result<Vec<ConflictView>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        self.open_conflicts_for_space(&space)
    }

    /// Resolves an open belief conflict inside one Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or invalid conflict ID.
    pub fn resolve_conflict_at(
        &mut self,
        space_opt: Option<&str>,
        conflict_id: &str,
        winning_claim_id: &str,
        note: Option<&str>,
        now_secs: i64,
    ) -> Result<RevisionHistoryEntry, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let (entry, winner_fid, loser_fids) = self.with_cognition_mut(&space, now_secs, |cog| {
            cog.resolve_conflict(conflict_id, winning_claim_id, note, now_secs)
        })?;
        self.insert_revision_history(&entry)?;

        if let Some(winner) = &winner_fid {
            self.conn.execute(
                "UPDATE facts SET status = 'active', updated_at = ?1 WHERE space = ?2 AND id = ?3",
                params![now_secs, space, winner],
            ).db()?;
            if let Some(fact) = self.get_fact_raw(&space, winner)? {
                self.upsert_fts_row(&fact)?;
            }
        }
        for loser in &loser_fids {
            self.conn
                .execute(
                    "UPDATE facts SET status = 'superseded', superseded_by = ?1, updated_at = ?2
                 WHERE space = ?3 AND id = ?4",
                    params![winner_fid, now_secs, space, loser],
                )
                .db()?;
            self.delete_fts_row(&space, loser)?;
        }
        let losers: Vec<&str> = loser_fids.iter().map(String::as_str).collect();
        self.scrub_consolidation_for_facts(&space, &losers, now_secs)?;
        Ok(entry)
    }

    /// Retrieves a single fact inside one Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or storage failure.
    pub fn get_fact(
        &self,
        space_opt: Option<&str>,
        fact_id: &str,
    ) -> Result<Option<FactRecord>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        self.get_fact_raw(&space, fact_id.trim())
    }

    // ---- internal helpers ----

    fn ensure_space_row(&self, space: &str, now_secs: i64) -> Result<(), MemoryError> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO spaces (space, created_at) VALUES (?1, ?2)",
                params![space, now_secs],
            )
            .db()?;
        Ok(())
    }

    fn next_fact_id(
        &self,
        space: &str,
        category: &str,
        title: &str,
    ) -> Result<String, MemoryError> {
        let base = format!(
            "{}/{}/{}",
            slugify(space),
            slugify(category),
            slugify(title)
        );
        let mut candidate = base.clone();
        let mut suffix = 2_u32;
        while self
            .conn
            .query_row(
                "SELECT 1 FROM facts WHERE id = ?1",
                [&candidate],
                |_| Ok(()),
            )
            .optional()
            .db()?
            .is_some()
        {
            candidate = format!("{base}-{suffix}");
            suffix = suffix.saturating_add(1);
        }
        Ok(candidate)
    }

    fn ensure_cognition_cached(&self, space: &str) -> Result<(), MemoryError> {
        if self.cognition_cache.borrow().contains_key(space) {
            return Ok(());
        }
        let cog = self.load_cognition_from_db(space)?;
        self.cognition_cache
            .borrow_mut()
            .insert(space.to_owned(), cog);
        Ok(())
    }

    fn with_cognition_mut<T, F>(&self, space: &str, now_secs: i64, op: F) -> Result<T, MemoryError>
    where
        F: FnOnce(&mut SpaceCognition) -> Result<T, MemoryError>,
    {
        self.ensure_cognition_cached(space)?;
        let result = {
            let mut cache = self.cognition_cache.borrow_mut();
            let cog = cache.get_mut(space).ok_or_else(|| {
                MemoryError::Storage(format!("missing cached cognition for {space}"))
            })?;
            op(cog)?
        };
        if self.deferred_cognition_flush {
            self.dirty_cognition
                .borrow_mut()
                .insert(space.to_owned(), now_secs);
        } else {
            let cache = self.cognition_cache.borrow();
            if let Some(cog) = cache.get(space) {
                self.write_cognition_snapshot(space, cog, now_secs)?;
            }
        }
        Ok(result)
    }

    fn load_cognition_from_db(&self, space: &str) -> Result<SpaceCognition, MemoryError> {
        let row: Option<(String, String, String, i64)> = self
            .conn
            .query_row(
                "SELECT ground_json, revision_json, claim_to_fact_json, seq
                 FROM cognition_snapshots WHERE space = ?1",
                [space],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .db()?;
        match row {
            Some((ground_json, revision_json, claim_to_fact_json, seq)) => {
                SpaceCognition::from_snapshot(
                    space,
                    &SpaceCognitionSnapshot {
                        ground_json,
                        revision_json,
                        claim_to_fact_json,
                        seq: u64::try_from(seq).unwrap_or(0),
                    },
                )
            }
            None => Ok(SpaceCognition::empty(space)),
        }
    }

    fn write_cognition_snapshot(
        &self,
        space: &str,
        cog: &SpaceCognition,
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        let snap = cog.to_snapshot()?;
        self.conn.execute(
            "INSERT INTO cognition_snapshots (space, ground_json, revision_json, claim_to_fact_json, seq, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(space) DO UPDATE SET
                ground_json = excluded.ground_json,
                revision_json = excluded.revision_json,
                claim_to_fact_json = excluded.claim_to_fact_json,
                seq = excluded.seq,
                updated_at = excluded.updated_at",
            params![
                space,
                snap.ground_json,
                snap.revision_json,
                snap.claim_to_fact_json,
                i64::try_from(snap.seq).unwrap_or(i64::MAX),
                now_secs
            ],
        ).db()?;
        Ok(())
    }

    fn insert_revision_history(&self, entry: &RevisionHistoryEntry) -> Result<(), MemoryError> {
        let superseded_json = serde_json::to_string(&entry.superseded_fact_ids)?;
        self.conn
            .execute(
                "INSERT INTO revision_history (
                receipt_id, space, fact_id, claim_id, slot_key, outcome, authority,
                source, evidence, superseded_fact_ids_json, incumbent_fact_id,
                conflict_id, reason, at_secs
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    entry.receipt_id,
                    entry.space,
                    entry.fact_id,
                    entry.claim_id,
                    entry.slot_key,
                    entry.outcome,
                    entry.authority,
                    entry.source,
                    entry.evidence,
                    superseded_json,
                    entry.incumbent_fact_id,
                    entry.conflict_id,
                    entry.reason,
                    entry.at_secs,
                ],
            )
            .db()?;
        Ok(())
    }

    fn upsert_fts_row(&self, fact: &FactRecord) -> Result<(), MemoryError> {
        self.delete_fts_row(&fact.space, &fact.id)?;
        let tags_text = fact.tags.join(" ");
        self.conn
            .execute(
                "INSERT INTO facts_fts (fact_id, space, title, subject, attribute, value, tags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    fact.id,
                    fact.space,
                    fact.title,
                    fact.subject,
                    fact.attribute,
                    fact.value,
                    tags_text
                ],
            )
            .db()?;
        Ok(())
    }

    fn delete_fts_row(&self, space: &str, fact_id: &str) -> Result<(), MemoryError> {
        self.conn
            .execute(
                "DELETE FROM facts_fts WHERE space = ?1 AND fact_id = ?2",
                params![space, fact_id],
            )
            .db()?;
        Ok(())
    }

    /// Stores or updates a precomputed embedding vector for an existing fact.
    ///
    /// Useful for batch indexing pipelines and local embedding caches that compute vectors
    /// outside [`Self::remember`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, or SQLite failure.
    pub fn set_fact_embedding(
        &self,
        fact_id: &str,
        space_opt: Option<&str>,
        model: &str,
        vec: &[f32],
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        self.store_embedding(fact_id, &space, model, vec, now_secs)
    }

    fn store_embedding(
        &self,
        fact_id: &str,
        space: &str,
        model: &str,
        vec: &[f32],
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        let blob = encode_vector(vec);
        let dims = i64::try_from(vec.len()).unwrap_or(0);
        self.conn
            .execute(
                "INSERT INTO fact_embeddings (fact_id, space, model, dims, vector_blob, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(fact_id) DO UPDATE SET
                model = excluded.model,
                dims = excluded.dims,
                vector_blob = excluded.vector_blob,
                updated_at = excluded.updated_at",
                params![fact_id, space, model, dims, blob, now_secs],
            )
            .db()?;
        Ok(())
    }

    /// Lists active facts missing an embedding vector for the currently configured embedding model.
    ///
    /// Returns [`PendingEmbeddingFact`] items up to `limit`, plus the total count of active facts
    /// still missing embeddings in the target Spaces.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on policy refusal or SQLite query failure.
    pub fn list_facts_missing_embeddings(
        &self,
        space_opt: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<PendingEmbeddingFact>, usize), MemoryError> {
        let Some(client) = self.embed.as_ref() else {
            return Ok((Vec::new(), 0));
        };
        let model = client.model();
        let spaces = match space_opt.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("*") => self.visible_spaces()?,
            Some(sp) => vec![self.policy.resolve_space(Some(sp))?],
        };
        let mut total_missing = 0_usize;
        let mut batch = Vec::new();
        for sp in spaces {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT f.id, f.title, f.subject, f.attribute, f.value, f.tags_json
                     FROM facts f
                     LEFT JOIN fact_embeddings e
                       ON e.fact_id = f.id AND e.space = f.space AND e.model = ?2
                     WHERE f.space = ?1 AND f.status = 'active' AND e.fact_id IS NULL
                     ORDER BY f.updated_at DESC",
                )
                .db()?;
            for row in stmt
                .query_map(params![sp, model], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                })
                .db()?
            {
                let (id, title, subject, attribute, value, tags_json) = row.db()?;
                total_missing += 1;
                if batch.len() < limit {
                    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
                    let text = if tags.is_empty() {
                        format!("{title}\n{subject} {attribute}: {value}")
                    } else {
                        format!(
                            "{title}\n{subject} {attribute}: {value}\n{}",
                            tags.join(" ")
                        )
                    };
                    batch.push(PendingEmbeddingFact {
                        fact_id: id,
                        space: sp.clone(),
                        text,
                    });
                }
            }
        }
        Ok((batch, total_missing))
    }

    /// Persists one computed embedding vector for `fact_id` in `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ReadOnly`] if read-only mode is active, or [`MemoryError::Storage`].
    pub fn save_fact_embedding(
        &self,
        fact_id: &str,
        space: &str,
        model: &str,
        vec: &[f32],
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        self.policy.check_write()?;
        self.store_embedding(fact_id, space, model, vec, now_secs)
    }

    /// Backfills missing embeddings for active facts saved before an embedding server was connected.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ReadOnly`] when read-only, [`MemoryError::InvalidInput`] if no
    /// `--embed-url` is configured, or [`MemoryError::Storage`] on SQLite failure.
    pub async fn backfill_embeddings(
        &self,
        space_opt: Option<&str>,
        limit: usize,
    ) -> Result<EmbeddingBackfillReport, MemoryError> {
        self.policy.check_write()?;
        let Some(client) = self.embed.clone() else {
            return Err(MemoryError::InvalidInput(
                "no embedding endpoint configured (pass --embed-url)".to_owned(),
            ));
        };
        let (items, total_before) = self.list_facts_missing_embeddings(space_opt, limit.max(1))?;
        let now_secs = now_unix_secs();
        let mut embedded = 0_usize;
        let mut failed = 0_usize;
        for item in items {
            match client.embed(&item.text).await {
                Ok(vec) => {
                    self.store_embedding(
                        &item.fact_id,
                        &item.space,
                        client.model(),
                        &vec,
                        now_secs,
                    )?;
                    embedded += 1;
                }
                Err(err) => {
                    tracing::warn!("embedding backfill failed for {}: {err}", item.fact_id);
                    failed += 1;
                }
            }
        }
        Ok(EmbeddingBackfillReport {
            embedded,
            failed,
            remaining: total_before.saturating_sub(embedded),
        })
    }

    fn embedding_search(
        &self,
        space: &str,
        query_vec: &[f32],
    ) -> Result<BTreeMap<String, f64>, MemoryError> {
        let mut stmt = self
            .conn
            .prepare("SELECT fact_id, vector_blob FROM fact_embeddings WHERE space = ?1")
            .db()?;
        let mut out = BTreeMap::new();
        for row in stmt
            .query_map([space], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .db()?
        {
            let (fact_id, blob) = row.db()?;
            if let Some(vec) = decode_vector(&blob) {
                let sim = cosine_similarity(query_vec, &vec);
                out.insert(fact_id, sim);
            }
        }
        Ok(out)
    }

    fn lexical_search(
        &self,
        space: &str,
        query: &str,
        include_superseded: bool,
    ) -> Result<BTreeMap<String, f64>, MemoryError> {
        let mut out = BTreeMap::new();
        let mut raw_hits: Vec<(String, f64)> = Vec::new();
        if let Some(expr) = build_fts_query(query, false) {
            raw_hits = self.run_fts_query(&expr, space)?;
        }
        // Prefix fallback for autocomplete / partial stems when exact tokens match nothing.
        if raw_hits.is_empty()
            && let Some(prefix_expr) = build_fts_query(query, true)
        {
            raw_hits = self.run_fts_query(&prefix_expr, space)?;
        }

        if !raw_hits.is_empty() {
            let max_mag = raw_hits
                .iter()
                .map(|(_, m)| *m)
                .fold(0.0_f64, f64::max)
                .max(1e-6);
            for (id, mag) in raw_hits {
                // Preserve wide BM25 separation on large corpora while keeping strong
                // seed scores on small spaces where raw IDF magnitudes are small.
                let rel = (mag / max_mag).clamp(0.0, 1.0);
                let abs = (mag / (6.0 + mag)).clamp(0.0, 1.0);
                let score = (0.65 * rel + 0.35 * abs).clamp(0.05, 1.0);
                out.insert(id, score);
            }
        }

        // Supplement with case-insensitive LIKE when FTS returns nothing or history is requested.
        if (out.is_empty() || include_superseded) && !query.is_empty() {
            let pat = format!("%{}%", query.to_ascii_lowercase());
            let sql = if include_superseded {
                "SELECT id FROM facts
                 WHERE space = ?1 AND (
                    lower(title) LIKE ?2 OR lower(subject) LIKE ?2 OR lower(attribute) LIKE ?2
                    OR lower(value) LIKE ?2 OR lower(tags_json) LIKE ?2
                 )
                 LIMIT 50"
            } else {
                "SELECT id FROM facts
                 WHERE space = ?1 AND status IN ('active', 'contested') AND (
                    lower(title) LIKE ?2 OR lower(subject) LIKE ?2 OR lower(attribute) LIKE ?2
                    OR lower(value) LIKE ?2 OR lower(tags_json) LIKE ?2
                 )
                 LIMIT 50"
            };
            let mut stmt = self.conn.prepare(sql).db()?;
            for row in stmt
                .query_map(params![space, pat], |r| r.get::<_, String>(0))
                .db()?
            {
                let id = row.db()?;
                out.entry(id).or_insert(0.35);
            }
        }
        Ok(out)
    }

    fn run_fts_query(&self, expr: &str, space: &str) -> Result<Vec<(String, f64)>, MemoryError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT fact_id, bm25(facts_fts, 0.0, 0.0, 1.4, 1.2, 0.5, 1.0, 1.2) AS rank
             FROM facts_fts
             WHERE facts_fts MATCH ?1 AND space = ?2
             ORDER BY rank ASC
             LIMIT 100",
            )
            .db()?;
        let mut rows = stmt.query(params![expr, space]).db()?;
        let mut hits = Vec::new();
        while let Some(row) = rows.next().db()? {
            let id: String = row.get(0).db()?;
            let bm25_val: f64 = row.get(1).db()?;
            // SQLite bm25() returns smaller/more-negative numbers for stronger matches.
            let mag = if bm25_val < 0.0 {
                (-bm25_val).max(0.0)
            } else {
                (1.0 / (1.0 + bm25_val.clamp(0.0, 100.0))).clamp(0.01, 1.0)
            };
            hits.push((id, mag));
        }
        Ok(hits)
    }

    fn recent_fact_ids(
        &self,
        space: &str,
        limit: usize,
        include_superseded: bool,
    ) -> Result<Vec<String>, MemoryError> {
        let lim = i64::try_from(limit).unwrap_or(10);
        let sql = if include_superseded {
            "SELECT id FROM facts WHERE space = ?1 ORDER BY updated_at DESC, id ASC LIMIT ?2"
        } else {
            "SELECT id FROM facts WHERE space = ?1 AND status IN ('active', 'contested')
             ORDER BY pinned DESC, updated_at DESC, id ASC LIMIT ?2"
        };
        let mut stmt = self.conn.prepare(sql).db()?;
        let mut ids = Vec::new();
        for row in stmt
            .query_map(params![space, lim], |r| r.get::<_, String>(0))
            .db()?
        {
            ids.push(row.db()?);
        }
        Ok(ids)
    }

    fn sync_concept_for_fact(&self, fact: &FactRecord, now_secs: i64) -> Result<(), MemoryError> {
        let topics_json = serde_json::to_string(&vec![fact.category.clone()])?;
        let sources_json =
            serde_json::to_string(&vec![format!("fact:{}", fact.id), fact.source.clone()])?;
        self.conn
            .execute(
                "INSERT INTO concepts (
                space, concept_id, fact_id, title, intuition, formal_anchor, where_it_breaks,
                topics_json, sources_json, created_at, updated_at
             ) VALUES (?1, ?2, ?2, ?3, ?4, ?5, NULL, ?6, ?7, ?8, ?8)
             ON CONFLICT(space, concept_id) DO UPDATE SET
                fact_id = excluded.fact_id,
                title = excluded.title,
                intuition = excluded.intuition,
                formal_anchor = excluded.formal_anchor,
                topics_json = excluded.topics_json,
                sources_json = excluded.sources_json,
                updated_at = excluded.updated_at",
                params![
                    fact.space,
                    fact.id,
                    fact.title,
                    fact.value,
                    fact.slot_key,
                    topics_json,
                    sources_json,
                    now_secs
                ],
            )
            .db()?;
        Ok(())
    }

    fn ensure_concept_not_foreign(&self, space: &str, concept_id: &str) -> Result<(), MemoryError> {
        let foreign: Option<String> = self
            .conn
            .query_row(
                "SELECT space FROM concepts WHERE concept_id = ?1 AND space != ?2 LIMIT 1",
                params![concept_id, space],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        if let Some(other) = foreign {
            self.policy.assert_same_space(space, &other)?;
        }
        Ok(())
    }

    fn concept_exists(&self, space: &str, concept_id: &str) -> Result<bool, MemoryError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM concepts WHERE space = ?1 AND concept_id = ?2",
                params![space, concept_id],
                |_| Ok(()),
            )
            .optional()
            .db()?
            .is_some())
    }

    fn ensure_concept_exists_or_create(
        &self,
        space: &str,
        concept_id: &str,
        title: &str,
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        if self.concept_exists(space, concept_id)? {
            return Ok(());
        }
        let sources_json = serde_json::to_string(&vec![format!("concept:{concept_id}")])?;
        self.conn
            .execute(
                "INSERT INTO concepts (
                space, concept_id, fact_id, title, intuition, formal_anchor, where_it_breaks,
                topics_json, sources_json, created_at, updated_at
             ) VALUES (?1, ?2, NULL, ?3, ?3, NULL, NULL, '[]', ?4, ?5, ?5)",
                params![space, concept_id, title, sources_json, now_secs],
            )
            .db()?;
        let _ = self.ensure_initial_retention(space, concept_id, title, false, now_secs)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_edge_row(
        &self,
        space: &str,
        from: &str,
        to: &str,
        kind: &str,
        weight: f64,
        rationale: Option<&str>,
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        self.conn.execute(
            "INSERT INTO concept_edges (
                space, from_concept_id, to_concept_id, link_kind, weight, rationale, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
             ON CONFLICT(space, from_concept_id, to_concept_id, link_kind) DO UPDATE SET
                weight = excluded.weight,
                rationale = excluded.rationale,
                updated_at = excluded.updated_at",
            params![space, from, to, kind, weight, rationale, now_secs],
        ).db()?;
        Ok(())
    }

    /// Points every edge of one concept at another, dropping edges that would become loops.
    fn move_edges(
        &self,
        space: &str,
        from_id: &str,
        to_id: &str,
        now_secs: i64,
    ) -> Result<(), MemoryError> {
        for column in ["from_concept_id", "to_concept_id"] {
            self.conn
                .execute(
                    &format!(
                        "UPDATE OR REPLACE concept_edges SET {column} = ?1, updated_at = ?2
                     WHERE space = ?3 AND {column} = ?4"
                    ),
                    params![to_id, now_secs, space, from_id],
                )
                .db()?;
        }
        self.conn
            .execute(
                "DELETE FROM concept_edges WHERE space = ?1 AND from_concept_id = to_concept_id",
                params![space],
            )
            .db()?;
        Ok(())
    }

    fn ensure_initial_retention(
        &self,
        space: &str,
        item_id: &str,
        title: &str,
        pinned: bool,
        now_secs: i64,
    ) -> Result<(Option<f64>, Option<f64>), MemoryError> {
        if let Some(row) = self.load_retention_row(space, item_id)? {
            let st = make_concept_state(
                space,
                item_id,
                row.difficulty,
                row.stability,
                row.last_review_at,
                row.next_due_at,
                row.review_count,
                row.lapses,
            );
            let (r, _) = evaluate_retention(&st, now_secs, &self.queue_policy);
            return Ok((r, row.stability));
        }

        let out = initial_review(pinned, &self.params)?;
        let next_due = now_secs.saturating_add(
            #[allow(clippy::cast_possible_truncation)]
            ((out.next_interval_days * SECONDS_PER_DAY).round() as i64).max(1),
        );
        self.conn
            .execute(
                "INSERT INTO retention_states (
                space, item_id, title, difficulty, stability, last_retrievability,
                last_review_at, next_due_at, review_count, lapses, last_outcome, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 1.0, ?6, ?7, 1, 0, ?8, ?6)",
                params![
                    space,
                    item_id,
                    title,
                    out.state.difficulty,
                    out.state.stability,
                    now_secs,
                    next_due,
                    if pinned { "easy" } else { "good" }
                ],
            )
            .db()?;
        Ok((Some(1.0), Some(out.state.stability)))
    }

    fn reinforce_item_internal(
        &self,
        space: &str,
        item_id: &str,
        title: &str,
        outcome_label: &str,
        now_secs: i64,
    ) -> Result<(Option<f64>, Option<f64>), MemoryError> {
        let Some(row) = self.load_retention_row(space, item_id)? else {
            return self.ensure_initial_retention(space, item_id, title, false, now_secs);
        };
        let state = make_concept_state(
            space,
            item_id,
            row.difficulty,
            row.stability,
            row.last_review_at,
            row.next_due_at,
            row.review_count,
            row.lapses,
        );
        let (elapsed_days, out) = apply_review(
            state.memory,
            row.last_review_at,
            opensecond_mnemonic::Rating::Good,
            now_secs,
            &self.params,
        )?;
        let next_due = now_secs.saturating_add(
            #[allow(clippy::cast_possible_truncation)]
            ((out.next_interval_days * SECONDS_PER_DAY).round() as i64).max(1),
        );
        let review_count = row.review_count.saturating_add(1);
        self.conn
            .execute(
                "UPDATE retention_states SET
                title = ?1, difficulty = ?2, stability = ?3, last_retrievability = ?4,
                last_review_at = ?5, next_due_at = ?6, review_count = ?7,
                last_outcome = ?8, updated_at = ?5
             WHERE space = ?9 AND item_id = ?10",
                params![
                    title,
                    out.state.difficulty,
                    out.state.stability,
                    out.retrievability_before,
                    now_secs,
                    next_due,
                    review_count,
                    outcome_label,
                    space,
                    item_id,
                ],
            )
            .db()?;
        let review_id = format!("rrev-{outcome_label}-{now_secs}-{review_count}-{item_id}");
        self.conn
            .execute(
                "INSERT OR IGNORE INTO retention_reviews (
                review_id, space, item_id, outcome, rating, elapsed_days,
                retrievability_before, difficulty_after, stability_after,
                scheduled_interval_days, note, reviewed_at
             ) VALUES (?1, ?2, ?3, ?4, 'Good', ?5, ?6, ?7, ?8, ?9, NULL, ?10)",
                params![
                    review_id,
                    space,
                    item_id,
                    outcome_label,
                    elapsed_days,
                    out.retrievability_before,
                    out.state.difficulty,
                    out.state.stability,
                    out.next_interval_days,
                    now_secs,
                ],
            )
            .db()?;
        let updated = make_concept_state(
            space,
            item_id,
            Some(out.state.difficulty),
            Some(out.state.stability),
            Some(now_secs),
            Some(next_due),
            review_count,
            row.lapses,
        );
        let (r, _) = evaluate_retention(&updated, now_secs, &self.queue_policy);
        Ok((r, Some(out.state.stability)))
    }

    fn load_retention_row(
        &self,
        space: &str,
        item_id: &str,
    ) -> Result<Option<RetentionRow>, MemoryError> {
        self.conn
            .query_row(
                "SELECT item_id, title, difficulty, stability, last_review_at, next_due_at, review_count, lapses
                 FROM retention_states WHERE space = ?1 AND item_id = ?2",
                params![space, item_id],
                |r| {
                    Ok(RetentionRow {
                        item_id: r.get(0)?,
                        title: r.get(1)?,
                        difficulty: r.get(2)?,
                        stability: r.get(3)?,
                        last_review_at: r.get(4)?,
                        next_due_at: r.get(5)?,
                        review_count: r.get(6)?,
                        lapses: r.get(7)?,
                    })
                },
            )
            .optional()
            .db()
    }

    fn load_retention_rows(
        &self,
        space: &str,
    ) -> Result<BTreeMap<String, RetentionRow>, MemoryError> {
        let mut stmt = self.conn.prepare(
            "SELECT item_id, title, difficulty, stability, last_review_at, next_due_at, review_count, lapses
             FROM retention_states WHERE space = ?1",
        ).db()?;
        let mut map = BTreeMap::new();
        for row in stmt
            .query_map([space], |r| {
                Ok(RetentionRow {
                    item_id: r.get(0)?,
                    title: r.get(1)?,
                    difficulty: r.get(2)?,
                    stability: r.get(3)?,
                    last_review_at: r.get(4)?,
                    next_due_at: r.get(5)?,
                    review_count: r.get(6)?,
                    lapses: r.get(7)?,
                })
            })
            .db()?
        {
            let item = row.db()?;
            map.insert(item.item_id.clone(), item);
        }
        Ok(map)
    }

    fn load_retention_states(
        &self,
        space: &str,
    ) -> Result<BTreeMap<String, ConceptState>, MemoryError> {
        let rows = self.load_retention_rows(space)?;
        Ok(rows
            .into_iter()
            .map(|(id, row)| {
                let st = make_concept_state(
                    space,
                    &id,
                    row.difficulty,
                    row.stability,
                    row.last_review_at,
                    row.next_due_at,
                    row.review_count,
                    row.lapses,
                );
                (id, st)
            })
            .collect())
    }

    #[allow(clippy::type_complexity, clippy::too_many_lines)]
    fn load_graph_parts(
        &self,
        space: &str,
    ) -> Result<
        (
            Vec<Concept>,
            Vec<ConceptLink>,
            BTreeMap<(String, String, String), f64>,
            BTreeMap<String, Option<String>>,
            BTreeMap<(String, String, String), ConceptEdgeView>,
        ),
        MemoryError,
    > {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT concept_id, fact_id, title, intuition, formal_anchor, where_it_breaks,
                    topics_json, sources_json, created_at, updated_at
             FROM concepts WHERE space = ?1 ORDER BY concept_id ASC",
            )
            .db()?;
        let mut concepts = Vec::new();
        let mut fact_links = BTreeMap::new();
        for row in stmt
            .query_map([space], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                ))
            })
            .db()?
        {
            let (
                id,
                fact_id,
                title,
                intuition,
                formal,
                breaks,
                topics_json,
                sources_json,
                created,
                updated,
            ) = row.db()?;
            let topics: Vec<String> = serde_json::from_str(&topics_json).unwrap_or_default();
            let sources: Vec<String> = serde_json::from_str(&sources_json).unwrap_or_default();
            let mut c = Concept::new(
                id.as_str(),
                space,
                title,
                intuition,
                MnemonicTimestamp::from_unix_secs(created),
            )
            .with_topics(topics);
            c.updated_at = MnemonicTimestamp::from_unix_secs(updated);
            if let Some(anchor) = formal {
                c = c.with_formal_anchor(anchor);
            }
            if let Some(b) = breaks {
                c = c.with_where_it_breaks(b);
            }
            for s in sources {
                c = c.with_source(SourceRef::new(s));
            }
            fact_links.insert(id, fact_id);
            concepts.push(c);
        }

        let mut estmt = self.conn.prepare(
            "SELECT from_concept_id, to_concept_id, link_kind, weight, rationale, created_at, updated_at
             FROM concept_edges WHERE space = ?1 ORDER BY from_concept_id, to_concept_id, link_kind",
        ).db()?;
        let mut links = Vec::new();
        let mut weights = BTreeMap::new();
        let mut edge_meta = BTreeMap::new();
        for row in estmt
            .query_map([space], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .db()?
        {
            let (from, to, kind_raw, weight, rationale, created_at, updated_at) = row.db()?;
            let kind = parse_link_kind(&kind_raw)?;
            let mut link = ConceptLink::new(
                space,
                from.as_str(),
                to.as_str(),
                kind,
                MnemonicTimestamp::from_unix_secs(created_at),
            );
            if let Some(rat) = &rationale {
                link = link.with_rationale(rat.as_str());
            }
            let key = (from.clone(), to.clone(), link_kind_str(kind).to_owned());
            weights.insert(key.clone(), weight);
            edge_meta.insert(
                key,
                ConceptEdgeView {
                    space: space.to_owned(),
                    from_concept_id: from,
                    to_concept_id: to,
                    kind: link_kind_str(kind).to_owned(),
                    weight,
                    rationale,
                    created_at,
                    updated_at,
                },
            );
            links.push(link);
        }
        Ok((concepts, links, weights, fact_links, edge_meta))
    }

    fn get_fact_raw(&self, space: &str, fact_id: &str) -> Result<Option<FactRecord>, MemoryError> {
        self.conn
            .query_row(
                "SELECT id, space, subject, attribute, value, title, category, authority, source,
                        evidence, slot_key, entity_id, claim_id, status, superseded_by, pinned,
                        valid_from, valid_until, created_at, updated_at, last_recalled_at, tags_json
                 FROM facts WHERE space = ?1 AND id = ?2",
                params![space, fact_id],
                row_to_fact,
            )
            .optional()
            .db()
    }

    fn list_active_facts(&self, space: &str) -> Result<Vec<FactRecord>, MemoryError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, space, subject, attribute, value, title, category, authority, source,
                    evidence, slot_key, entity_id, claim_id, status, superseded_by, pinned,
                    valid_from, valid_until, created_at, updated_at, last_recalled_at, tags_json
             FROM facts WHERE space = ?1 AND status = 'active'
             ORDER BY pinned DESC, updated_at DESC, id ASC",
            )
            .db()?;
        let mut out = Vec::new();
        for row in stmt.query_map([space], row_to_fact).db()? {
            out.push(row.db()?);
        }
        Ok(out)
    }

    /// Returns all visible Spaces permitted by this engine's [`AccessPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    pub fn visible_spaces(&self) -> Result<Vec<String>, MemoryError> {
        let db_spaces = self.list_db_spaces()?;
        Ok(self.policy.filter_visible_spaces(db_spaces))
    }

    /// Lists facts inside one permitted Space filtered by lifecycle status (`active`,
    /// `superseded`, `contested`, `retracted`, `held`, `live` for active plus contested, or
    /// `all`) and optional category.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space, unknown status, or SQLite failure.
    pub fn list_facts(
        &self,
        space_opt: Option<&str>,
        status_filter: Option<&str>,
        category_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<FactRecord>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let cap = i64::try_from(limit.clamp(1, MAX_LISTED_FACTS)).unwrap_or(200);
        let status_norm = status_filter
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("active")
            .to_ascii_lowercase();
        let status_clause = match status_norm.as_str() {
            "active" => "AND status = 'active'",
            "superseded" => "AND status = 'superseded'",
            "contested" => "AND status = 'contested'",
            "retracted" => "AND status = 'retracted'",
            "held" => "AND status = 'held'",
            "live" => "AND status IN ('active', 'contested')",
            "all" => "",
            _ => {
                return Err(MemoryError::InvalidInput(format!(
                    "unknown status filter '{status_norm}'"
                )));
            }
        };
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id, space, subject, attribute, value, title, category, authority, source,
                    evidence, slot_key, entity_id, claim_id, status, superseded_by, pinned,
                    valid_from, valid_until, created_at, updated_at, last_recalled_at, tags_json
             FROM facts WHERE space = ?1 {status_clause}
             ORDER BY pinned DESC, updated_at DESC, id ASC
             LIMIT ?2"
            ))
            .db()?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![space, cap], row_to_fact).db()? {
            out.push(row.db()?);
        }
        if let Some(cat) = category_filter.map(str::trim).filter(|c| !c.is_empty()) {
            out.retain(|f| f.category.eq_ignore_ascii_case(cat));
        }
        Ok(out)
    }

    /// Lists live FSRS-5 retention for every scheduled item inside one Space, keyed by item ID.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or SQLite failure.
    pub fn retention_at(
        &self,
        space_opt: Option<&str>,
        now_secs: i64,
    ) -> Result<BTreeMap<String, RetentionItemView>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let rows = self.load_retention_rows(&space)?;
        Ok(rows
            .into_iter()
            .map(|(id, row)| {
                let state = make_concept_state(
                    &space,
                    &id,
                    row.difficulty,
                    row.stability,
                    row.last_review_at,
                    row.next_due_at,
                    row.review_count,
                    row.lapses,
                );
                let (retrievability, health) =
                    evaluate_retention(&state, now_secs, &self.queue_policy);
                let view = RetentionItemView {
                    item_id: id.clone(),
                    space: space.clone(),
                    title: row.title,
                    difficulty: row.difficulty,
                    stability_days: row.stability,
                    retrievability,
                    health: health_str(health).to_owned(),
                    review_count: row.review_count,
                    lapses: row.lapses,
                    last_review_at: row.last_review_at,
                    next_due_at: row.next_due_at,
                };
                (id, view)
            })
            .collect())
    }

    /// Finds which live memories inside one Space sit close to each other, keeping at most
    /// `per_item` choices per memory.
    ///
    /// Compares stored embeddings when most of the Space has them, and shared words otherwise.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or SQLite failure.
    pub fn affinities(
        &self,
        space_opt: Option<&str>,
        per_item: usize,
    ) -> Result<AffinityView, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let facts = self.list_facts(Some(&space), Some("live"), None, MAX_AFFINITY_ITEMS)?;

        let mut stmt = self
            .conn
            .prepare("SELECT fact_id, vector_blob FROM fact_embeddings WHERE space = ?1")
            .db()?;
        let mut vectors: BTreeMap<String, Vec<f32>> = BTreeMap::new();
        for row in stmt
            .query_map([&space], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .db()?
        {
            let (fact_id, blob) = row.db()?;
            if let Some(vector) = decode_vector(&blob) {
                vectors.insert(fact_id, vector);
            }
        }
        let embedded: Vec<(String, Vec<f32>)> = facts
            .iter()
            .filter_map(|f| vectors.remove(&f.id).map(|v| (f.id.clone(), v)))
            .collect();

        let (basis, pairs) = if embedded.len() >= 2 && embedded.len() * 5 >= facts.len() * 4 {
            (
                AffinityBasis::Embeddings,
                embedding_pairs(&embedded, per_item),
            )
        } else {
            let texts: Vec<(String, String)> = facts
                .into_iter()
                .map(|f| (f.id, format!("{} {}", f.title, f.value)))
                .collect();
            (AffinityBasis::Words, word_pairs(&texts, per_item))
        };
        Ok(AffinityView {
            space,
            basis,
            pairs,
        })
    }

    /// Returns every version that has held `fact_id`'s slot, plus the revisions behind them.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space, missing fact, or SQLite failure.
    pub fn fact_trail(
        &self,
        space_opt: Option<&str>,
        fact_id: &str,
    ) -> Result<FactTrail, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        let fact = self.get_fact_raw(&space, fact_id.trim())?.ok_or_else(|| {
            MemoryError::NotFound(format!(
                "fact '{}' not found in space '{space}'",
                fact_id.trim()
            ))
        })?;

        let mut versions = Vec::new();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, space, subject, attribute, value, title, category, authority, source,
                    evidence, slot_key, entity_id, claim_id, status, superseded_by, pinned,
                    valid_from, valid_until, created_at, updated_at, last_recalled_at, tags_json
             FROM facts WHERE space = ?1 AND slot_key = ?2
             ORDER BY created_at DESC, rowid DESC
             LIMIT 50",
            )
            .db()?;
        for row in stmt
            .query_map(params![space, fact.slot_key], row_to_fact)
            .db()?
        {
            versions.push(row.db()?);
        }

        let mut history = Vec::new();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT receipt_id, space, fact_id, claim_id, slot_key, outcome, authority,
                    source, evidence, superseded_fact_ids_json, incumbent_fact_id,
                    conflict_id, reason, at_secs
             FROM revision_history
             WHERE space = ?1 AND slot_key = ?2
             ORDER BY at_secs DESC, rowid DESC
             LIMIT 50",
            )
            .db()?;
        for row in stmt
            .query_map(params![space, fact.slot_key], row_to_history)
            .db()?
        {
            history.push(row.db()?);
        }
        Ok(FactTrail { versions, history })
    }

    /// Returns the title of a fact, also when it was replaced or forgotten.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or SQLite failure.
    pub fn fact_title(
        &self,
        space_opt: Option<&str>,
        fact_id: &str,
    ) -> Result<Option<String>, MemoryError> {
        let space = self.policy.resolve_space(space_opt)?;
        self.conn
            .prepare_cached("SELECT title FROM facts WHERE id = ?1 AND space = ?2")
            .db()?
            .query_row(params![fact_id, space], |r| r.get(0))
            .optional()
            .db()
    }

    /// Returns whether memory is currently switched on in the database (`memory_meta`).
    ///
    /// Reads directly from SQLite on every call so changes made by another process (e.g.
    /// `opensecond-memory off` / `on` or the Web UI) take effect immediately in all open apps.
    /// Defaults to `true` when no flag has been stored yet.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    pub fn is_memory_enabled(&self) -> Result<bool, MemoryError> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM memory_meta WHERE key = ?1",
                [MEMORY_ENABLED_META_KEY],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        Ok(!matches!(
            raw.as_deref().map(str::trim),
            Some("0" | "false" | "off" | "FALSE" | "OFF")
        ))
    }

    /// Persists the global memory switch (`on` / `off`) in `memory_meta`.
    ///
    /// Refused when the engine is opened with `--readonly`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::ReadOnly`] in read-only mode or [`MemoryError::Storage`] on SQLite
    /// failure.
    pub fn set_memory_enabled(&self, enabled: bool) -> Result<bool, MemoryError> {
        if self.policy.is_readonly() {
            return Err(MemoryError::ReadOnly);
        }
        let val = if enabled { "1" } else { "0" };
        self.conn
            .execute(
                "INSERT INTO memory_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![MEMORY_ENABLED_META_KEY, val],
            )
            .db()?;
        Ok(enabled)
    }

    /// Returns a compact fingerprint that changes whenever facts, edges, lessons, or the global
    /// memory switch change, so clients can poll cheaply before reloading.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    pub fn change_stamp(&self) -> Result<String, MemoryError> {
        let mut hasher = DefaultHasher::new();
        self.is_memory_enabled()?.hash(&mut hasher);
        for space in self.visible_spaces()? {
            let counters: [i64; 6] = self
                .conn
                .query_row(
                    "SELECT
                    (SELECT COUNT(*) FROM facts WHERE space = ?1),
                    (SELECT COALESCE(MAX(updated_at), 0) FROM facts WHERE space = ?1),
                    (SELECT COUNT(*) FROM revision_history WHERE space = ?1),
                    (SELECT COUNT(*) FROM concept_edges WHERE space = ?1),
                    (SELECT COUNT(*) FROM lessons WHERE space = ?1),
                    (SELECT COALESCE(MAX(updated_at), 0) FROM lessons WHERE space = ?1)",
                    [&space],
                    |r| {
                        Ok([
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ])
                    },
                )
                .db()?;
            (space, counters).hash(&mut hasher);
        }
        Ok(format!("{:016x}", hasher.finish()))
    }

    /// Lists the live facts recalled since `since_secs` in any visible Space, latest first.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    pub fn recalled_since(
        &self,
        since_secs: i64,
        limit: usize,
    ) -> Result<Vec<(String, i64)>, MemoryError> {
        let cap = i64::try_from(limit.min(MAX_LISTED_FACTS)).unwrap_or(0);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, last_recalled_at FROM facts
             WHERE space = ?1 AND last_recalled_at >= ?2 AND status IN ('active', 'contested')
             ORDER BY last_recalled_at DESC, id ASC
             LIMIT ?3",
            )
            .db()?;
        let mut out: Vec<(String, i64)> = Vec::new();
        for space in self.visible_spaces()? {
            for row in stmt
                .query_map(params![space, since_secs, cap], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .db()?
            {
                out.push(row.db()?);
            }
        }
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out.truncate(limit);
        Ok(out)
    }

    /// Pins or unpins an active fact inside a writable Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only mode, forbidden Space, missing fact, or SQLite error.
    pub fn set_fact_pinned(
        &mut self,
        space_opt: Option<&str>,
        fact_id: &str,
        pinned: bool,
    ) -> Result<FactRecord, MemoryError> {
        let space = self.policy.resolve_write_space(space_opt)?;
        let now = now_unix_secs();
        let changed = self
            .conn
            .execute(
                "UPDATE facts SET pinned = ?1, updated_at = ?2 WHERE space = ?3 AND id = ?4",
                params![i64::from(pinned), now, space, fact_id.trim()],
            )
            .db()?;
        if changed == 0 {
            return Err(MemoryError::NotFound(format!(
                "fact '{}' not found in space '{space}'",
                fact_id.trim()
            )));
        }
        self.get_fact_raw(&space, fact_id.trim())?
            .ok_or_else(|| MemoryError::NotFound(format!("fact '{}' not found", fact_id.trim())))
    }

    fn count_facts(&self, space: &str, status: &str) -> Result<usize, MemoryError> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM facts WHERE space = ?1 AND status = ?2",
                params![space, status],
                |r| r.get(0),
            )
            .db()?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    fn count_lessons(&self, space: &str, status: &str) -> Result<usize, MemoryError> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM lessons WHERE space = ?1 AND status = ?2",
                params![space, status],
                |r| r.get(0),
            )
            .db()?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    fn open_conflicts_for_space(&self, space: &str) -> Result<Vec<ConflictView>, MemoryError> {
        self.ensure_cognition_cached(space)?;
        let cache = self.cognition_cache.borrow();
        match cache.get(space) {
            Some(cog) => cog.open_conflicts(),
            None => Ok(Vec::new()),
        }
    }

    fn lesson_space(&self, lesson_id: i64) -> Result<String, MemoryError> {
        self.conn
            .query_row(
                "SELECT space FROM lessons WHERE lesson_id = ?1",
                [lesson_id],
                |r| r.get(0),
            )
            .optional()
            .db()?
            .ok_or_else(|| MemoryError::NotFound(format!("lesson #{lesson_id} not found")))
    }

    fn get_lesson(&self, space: &str, lesson_id: i64) -> Result<LessonRecord, MemoryError> {
        self.conn
            .query_row(
                "SELECT lesson_id, space, rule, said, wrong, status, source, created_at, updated_at,
                        promoted_at, dropped_at, trigger_signature, environment_tags_json,
                        verified_steps_json, anti_patterns_json, success_count, failure_count,
                        last_verified_at, version, source_fact_id
                 FROM lessons WHERE space = ?1 AND lesson_id = ?2",
                params![space, lesson_id],
                row_to_lesson,
            )
            .optional()
            .db()?
            .ok_or_else(|| {
                MemoryError::NotFound(format!("lesson #{lesson_id} not found in space '{space}'"))
            })
    }
}

struct RetentionRow {
    item_id: String,
    title: String,
    difficulty: Option<f64>,
    stability: Option<f64>,
    last_review_at: Option<i64>,
    next_due_at: Option<i64>,
    review_count: u32,
    lapses: u32,
}

fn row_to_fact(r: &rusqlite::Row<'_>) -> rusqlite::Result<FactRecord> {
    let auth_raw: String = r.get(7)?;
    let status_raw: String = r.get(13)?;
    let pinned_int: i64 = r.get(15)?;
    let tags_json: String = r.get(21)?;
    Ok(FactRecord {
        id: r.get(0)?,
        space: r.get(1)?,
        subject: r.get(2)?,
        attribute: r.get(3)?,
        value: r.get(4)?,
        title: r.get(5)?,
        category: r.get(6)?,
        authority: auth_raw
            .parse::<AuthorityTier>()
            .unwrap_or(AuthorityTier::Owner),
        source: r.get(8)?,
        evidence: r.get(9)?,
        slot_key: r.get(10)?,
        entity_id: r.get(11)?,
        claim_id: r.get(12)?,
        status: status_raw
            .parse::<FactStatus>()
            .unwrap_or(FactStatus::Active),
        superseded_by: r.get(14)?,
        pinned: pinned_int != 0,
        valid_from: r.get(16)?,
        valid_until: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
        last_recalled_at: r.get(20)?,
        tags: serde_json::from_str(&tags_json).unwrap_or_default(),
    })
}

fn row_to_lesson(r: &rusqlite::Row<'_>) -> rusqlite::Result<LessonRecord> {
    let status_raw: String = r.get(5)?;
    let env_json: String = r.get(12)?;
    let steps_json: String = r.get(13)?;
    let anti_json: String = r.get(14)?;
    let success_raw: i64 = r.get(15)?;
    let failure_raw: i64 = r.get(16)?;
    let version_raw: i64 = r.get(18)?;
    Ok(LessonRecord {
        lesson_id: r.get(0)?,
        space: r.get(1)?,
        rule: r.get(2)?,
        said: r.get(3)?,
        wrong: r.get(4)?,
        status: status_raw
            .parse::<LessonStatus>()
            .unwrap_or(LessonStatus::Trial),
        source: r.get(6)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
        promoted_at: r.get(9)?,
        dropped_at: r.get(10)?,
        trigger_signature: r.get(11)?,
        environment_tags: serde_json::from_str(&env_json).unwrap_or_default(),
        verified_steps: serde_json::from_str(&steps_json).unwrap_or_default(),
        anti_patterns: serde_json::from_str(&anti_json).unwrap_or_default(),
        success_count: u64::try_from(success_raw.max(0)).unwrap_or(0),
        failure_count: u64::try_from(failure_raw.max(0)).unwrap_or(0),
        last_verified_at: r.get(17)?,
        version: u32::try_from(version_raw.max(1)).unwrap_or(1),
        source_fact_id: r.get(19)?,
    })
}

fn row_to_history(r: &rusqlite::Row<'_>) -> rusqlite::Result<RevisionHistoryEntry> {
    let superseded_json: String = r.get(9)?;
    Ok(RevisionHistoryEntry {
        receipt_id: r.get(0)?,
        space: r.get(1)?,
        fact_id: r.get(2)?,
        claim_id: r.get(3)?,
        slot_key: r.get(4)?,
        outcome: r.get(5)?,
        authority: r.get(6)?,
        source: r.get(7)?,
        evidence: r.get(8)?,
        superseded_fact_ids: serde_json::from_str(&superseded_json).unwrap_or_default(),
        incumbent_fact_id: r.get(10)?,
        conflict_id: r.get(11)?,
        reason: r.get(12)?,
        at_secs: r.get(13)?,
    })
}

const MAX_FTS_TERMS: usize = 48;

const FTS_STOPWORDS: &[&str] = &[
    "a",
    "about",
    "above",
    "after",
    "again",
    "all",
    "also",
    "am",
    "an",
    "and",
    "any",
    "are",
    "as",
    "at",
    "be",
    "because",
    "been",
    "before",
    "being",
    "below",
    "between",
    "both",
    "but",
    "by",
    "can",
    "could",
    "describe",
    "did",
    "do",
    "does",
    "doing",
    "down",
    "during",
    "each",
    "explain",
    "few",
    "find",
    "for",
    "from",
    "further",
    "give",
    "had",
    "has",
    "have",
    "having",
    "he",
    "her",
    "here",
    "hers",
    "herself",
    "him",
    "himself",
    "his",
    "how",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "itself",
    "just",
    "know",
    "me",
    "more",
    "most",
    "my",
    "myself",
    "no",
    "nor",
    "not",
    "now",
    "of",
    "off",
    "on",
    "once",
    "only",
    "or",
    "other",
    "our",
    "ours",
    "out",
    "over",
    "own",
    "please",
    "same",
    "she",
    "should",
    "so",
    "some",
    "such",
    "tell",
    "than",
    "that",
    "the",
    "their",
    "theirs",
    "them",
    "themselves",
    "then",
    "there",
    "these",
    "they",
    "this",
    "those",
    "through",
    "to",
    "too",
    "under",
    "until",
    "up",
    "us",
    "very",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
    "yours",
    "yourself",
];

fn is_fts_stopword(token: &str) -> bool {
    FTS_STOPWORDS.binary_search(&token).is_ok()
}

fn build_fts_query(raw: &str, prefix_mode: bool) -> Option<String> {
    let mut content_terms: Vec<String> = Vec::new();
    let mut fallback_terms: Vec<String> = Vec::new();
    let mut seen_content = BTreeSet::new();
    let mut seen_fallback = BTreeSet::new();

    for part in raw.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let clean = part.trim();
        if clean.len() < 2 {
            continue;
        }
        let lower = clean.to_ascii_lowercase();
        if seen_fallback.insert(lower.clone()) {
            fallback_terms.push(lower.clone());
        }
        if !is_fts_stopword(&lower) && seen_content.insert(lower.clone()) {
            content_terms.push(lower);
        }
    }

    let mut chosen = if content_terms.is_empty() {
        fallback_terms
    } else {
        content_terms
    };
    if chosen.is_empty() {
        return None;
    }

    // If a query has > MAX_FTS_TERMS unique content terms, prioritize specific/rare tokens
    // (numeric identifiers, longer terms) before truncating.
    if chosen.len() > MAX_FTS_TERMS {
        chosen.sort_by(|a, b| {
            let a_num = a.chars().any(|c| c.is_ascii_digit());
            let b_num = b.chars().any(|c| c.is_ascii_digit());
            b_num
                .cmp(&a_num)
                .then_with(|| b.len().cmp(&a.len()))
                .then_with(|| a.cmp(b))
        });
        chosen.truncate(MAX_FTS_TERMS);
    }

    let use_prefix = prefix_mode || (chosen.len() <= 2 && chosen.iter().all(|t| t.len() >= 3));
    let terms: Vec<String> = chosen
        .into_iter()
        .map(|t| {
            let escaped = t.replace('"', "\"\"");
            if use_prefix && escaped.len() >= 3 {
                format!("\"{escaped}\"*")
            } else {
                format!("\"{escaped}\"")
            }
        })
        .collect();
    Some(terms.join(" OR "))
}

fn embedding_text(fact: &FactRecord) -> String {
    let tags = fact.tags.join(", ");
    if tags.is_empty() {
        format!("{} ({}): {}", fact.title, fact.subject, fact.value)
    } else {
        format!(
            "{} ({}): {} [{}]",
            fact.title, fact.subject, fact.value, tags
        )
    }
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 36 {
            break;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "item".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn short_title(value: &str) -> String {
    let first_line = value.lines().next().unwrap_or(value).trim();
    let mut chars = first_line.chars();
    let snippet: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        format!("{snippet}...")
    } else {
        snippet
    }
}

fn approx_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Space-scoped read-only adapter exposing [`MemoryEngine`] queries to [`MemoryPipeline`]
/// plugins without granting mutable or raw SQLite access.
struct EngineStoreView<'a> {
    engine: &'a MemoryEngine,
    retention_cache: RefCell<BTreeMap<String, BTreeMap<String, ConceptState>>>,
}

impl<'a> EngineStoreView<'a> {
    const fn new(engine: &'a MemoryEngine) -> Self {
        Self {
            engine,
            retention_cache: RefCell::new(BTreeMap::new()),
        }
    }
}

impl StoreView for EngineStoreView<'_> {
    fn fts_search(
        &self,
        space: &str,
        query: &str,
        include_superseded: bool,
    ) -> Result<Vec<(String, f64)>, MemoryError> {
        let scores = self
            .engine
            .lexical_search(space, query, include_superseded)?;
        Ok(scores.into_iter().collect())
    }

    fn vector_search(
        &self,
        space: &str,
        query_vec: &[f32],
    ) -> Result<Vec<(String, f64)>, MemoryError> {
        let scores = self.engine.embedding_search(space, query_vec)?;
        Ok(scores.into_iter().collect())
    }

    fn spreading_activation(
        &self,
        space: &str,
        seeds: &[(String, f64)],
        hops: usize,
    ) -> Result<BTreeMap<String, f64>, MemoryError> {
        let (concepts, links, weights, _fact_links, _edge_meta) =
            self.engine.load_graph_parts(space)?;
        Ok(spreading_activation(
            &concepts, &links, &weights, seeds, hops,
        ))
    }

    fn recent_fact_ids(
        &self,
        space: &str,
        limit: usize,
        include_superseded: bool,
    ) -> Result<Vec<String>, MemoryError> {
        self.engine
            .recent_fact_ids(space, limit, include_superseded)
    }

    fn get_fact(&self, space: &str, fact_id: &str) -> Result<Option<FactRecord>, MemoryError> {
        self.engine.get_fact_raw(space, fact_id)
    }

    fn list_active_facts(&self, space: &str) -> Result<Vec<FactRecord>, MemoryError> {
        self.engine.list_active_facts(space)
    }

    fn retention_for(
        &self,
        space: &str,
        fact_id: &str,
        now_secs: i64,
    ) -> Result<(Option<f64>, String), MemoryError> {
        if !self.retention_cache.borrow().contains_key(space) {
            let map = self.engine.load_retention_states(space)?;
            self.retention_cache
                .borrow_mut()
                .insert(space.to_owned(), map);
        }
        let cache = self.retention_cache.borrow();
        let (r, health) = cache
            .get(space)
            .and_then(|m| m.get(fact_id))
            .map_or((None, opensecond_mnemonic::ConceptHealth::New), |st| {
                evaluate_retention(st, now_secs, &self.engine.queue_policy)
            });
        Ok((r, health_str(health).to_owned()))
    }
}
