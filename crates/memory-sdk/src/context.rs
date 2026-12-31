//! Shared context types, candidate DTOs, and the Space-scoped read-only [`StoreView`]
//! passed to plug-and-play memory pipeline subsystems.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::types::{FactRecord, RecallHit};

/// Per-subsystem rollout mode (aligned with ADR 0052).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleMode {
    /// Disabled: subsystem performs no work.
    Off,
    /// Observe-only: subsystem executes and records telemetry without mutating recall results.
    Shadow,
    /// Active: subsystem participates live in write/read processing.
    #[default]
    Active,
}

impl ModuleMode {
    /// Canonical lowercase wire string (`"off"`, `"shadow"`, `"active"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::Active => "active",
        }
    }

    /// Parses a wire mode string (`off`, `shadow`, `active`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "disabled" => Some(Self::Off),
            "shadow" | "observe" => Some(Self::Shadow),
            "active" | "on" | "enabled" => Some(Self::Active),
            _ => None,
        }
    }
}

/// Telemetry emitted when a subsystem executes in [`ModuleMode::Shadow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowObservation {
    /// Subsystem identifier.
    pub module_id: String,
    /// Pipeline slot (`retriever`, `reranker`, `abstention_gate`).
    pub slot: String,
    /// Number of candidates/hits produced or evaluated in shadow mode.
    pub item_count: usize,
    /// Optional diagnostic summary (e.g. shadow abstention reason).
    pub note: Option<String>,
}

/// Execution phase for a [`crate::traits::Retriever`] plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrieverStage {
    /// Runs directly from `(query, query_embedding)` in Stage 1.
    Primary,
    /// Runs after Primary retrievers, expanding from the top seed `(fact_id, score)` list
    /// (e.g. concept-graph spreading activation or multi-hop entity traversal).
    Expansion,
}

/// Semantic channel emitted by a retriever candidate so fusion can populate typed
/// score breakdowns on [`RecallHit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    /// Exact lexical / FTS5 / BM25 match.
    Lexical,
    /// Dense vector embedding cosine similarity.
    Semantic,
    /// Concept-graph or entity-graph activation.
    Graph,
    /// Custom subsystem signal (e.g. persona profile, episodic summary, external index).
    Custom,
}

/// Single candidate fact scored by a [`crate::traits::Retriever`].
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// Fact identifier within the authorized Space.
    pub fact_id: String,
    /// Normalized relevance score (`0.0..=1.0` typical).
    pub score: f64,
    /// Optional raw backend score (e.g. raw cosine or raw BM25 magnitude).
    pub raw_score: Option<f64>,
    /// Signal channel for typed fusion accounting.
    pub signal: SignalKind,
}

/// Output produced by one [`crate::traits::Retriever`] invocation.
#[derive(Debug, Clone, PartialEq)]
pub struct RetrieverOutput {
    /// Registered plugin ID of the retriever that emitted these candidates.
    pub retriever_id: String,
    /// Primary signal kind emitted by this retriever.
    pub signal: SignalKind,
    /// Ranked or unranked candidate facts.
    pub candidates: Vec<Candidate>,
    /// `true` when this retriever evaluated dense embeddings during this query.
    pub used_embeddings: bool,
}

/// Lifecycle notification broadcast to every registered [`crate::traits::IngestStage`]
/// immediately after a fact is committed to SQLite.
#[derive(Debug, Clone)]
pub struct IngestEvent<'a> {
    /// Authorized Space name.
    pub space: &'a str,
    /// Newly committed or reinforced fact record.
    pub fact: &'a FactRecord,
    /// Revision outcome (`expanded`, `reinforced`, `superseded`, `contested`, etc.).
    pub outcome: &'a str,
    /// Prior fact IDs superseded by this write (so downstream indexes can retire them).
    pub superseded_fact_ids: &'a [String],
    /// Deterministic write timestamp (Unix seconds).
    pub now_secs: i64,
}

/// Lifecycle notification broadcast to every registered [`crate::traits::IngestStage`]
/// immediately after a fact is retracted (forgotten) via tombstone.
///
/// Broadcasting retractions guarantees that downstream subsystems (persona profiles,
/// entity graphs, summary caches, vector indexes) purge forgotten memories cleanly.
#[derive(Debug, Clone)]
pub struct ForgetEvent<'a> {
    /// Authorized Space name.
    pub space: &'a str,
    /// Retracted fact identifier.
    pub fact_id: &'a str,
    /// Human-readable retraction reason.
    pub reason: &'a str,
    /// Any contested peer fact IDs restored to `active` by this retraction.
    pub restored_fact_ids: &'a [String],
    /// Deterministic retraction timestamp (Unix seconds).
    pub now_secs: i64,
}

/// Immutable query context supplied to all read-path pipeline stages.
#[derive(Debug, Clone)]
pub struct RecallContext<'a> {
    /// Authorized Space name (already validated by `AccessPolicy`).
    pub space: &'a str,
    /// Trimmed user query string.
    pub query: &'a str,
    /// Optional precomputed dense query embedding vector.
    pub query_embedding: Option<&'a [f32]>,
    /// Requested maximum result count (`1..=50`).
    pub limit: usize,
    /// Graph expansion hop depth (`0..=3`).
    pub graph_hops: usize,
    /// Whether historical superseded facts are eligible.
    pub include_superseded: bool,
    /// Deterministic recall timestamp (Unix seconds).
    pub now_secs: i64,
}

/// Final decision returned by an [`crate::traits::AbstentionGate`].
#[derive(Debug, Clone, PartialEq)]
pub enum AbstentionDecision {
    /// Evidence is sufficient; return these ranked recall hits.
    Accept(Vec<RecallHit>),
    /// Evidence fell below the calibrated confidence floor; return empty hits cleanly.
    Abstain {
        /// Diagnostic reason explaining why the gate abstained.
        reason: String,
    },
}

/// Read-only, Space-scoped storage port exposed to [`crate::traits::Retriever`] and
/// [`crate::traits::FusionPolicy`] plugins.
///
/// Passing this narrowed port instead of a raw SQLite connection guarantees that plug-in
/// subsystems cannot bypass [`crate::space::AccessPolicy`] or mutate core storage state
/// during recall.
pub trait StoreView {
    /// Executes FTS5 BM25 + LIKE fallback search inside `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn fts_search(
        &self,
        space: &str,
        query: &str,
        include_superseded: bool,
    ) -> Result<Vec<(String, f64)>, MemoryError>;

    /// Computes cosine similarity against stored fact embeddings inside `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn vector_search(
        &self,
        space: &str,
        query_vec: &[f32],
    ) -> Result<Vec<(String, f64)>, MemoryError>;

    /// Runs `opensecond-mnemonic` concept-graph spreading activation inside `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn spreading_activation(
        &self,
        space: &str,
        seeds: &[(String, f64)],
        hops: usize,
    ) -> Result<BTreeMap<String, f64>, MemoryError>;

    /// Lists up to `limit` most recently updated fact IDs in `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn recent_fact_ids(
        &self,
        space: &str,
        limit: usize,
        include_superseded: bool,
    ) -> Result<Vec<String>, MemoryError>;

    /// Fetches one fact record by `(space, fact_id)`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn get_fact(&self, space: &str, fact_id: &str) -> Result<Option<FactRecord>, MemoryError>;

    /// Lists all active facts inside `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn list_active_facts(&self, space: &str) -> Result<Vec<FactRecord>, MemoryError>;

    /// Evaluates FSRS-5 `(retrievability, health_label)` for `(space, fact_id)` at `now_secs`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on SQLite query failure.
    fn retention_for(
        &self,
        space: &str,
        fact_id: &str,
        now_secs: i64,
    ) -> Result<(Option<f64>, String), MemoryError>;
}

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

/// Serializable snapshot of every active subsystem currently plugged into a pipeline.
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

/// Cognitive recall routing mode emitted by a `[RECALL_GATE]` model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallGateMode {
    /// Direct factual lookup satisfied by Stage-1 hits.
    Direct,
    /// Cross-session counting, enumeration, or aggregation.
    MultiSession,
    /// Temporal reasoning, ordering, or bi-temporal state update.
    Temporal,
    /// Potential self-contradiction or claim-vs-denial check.
    Contradiction,
    /// Potential abstention or assistant-suggestion provenance check.
    AbstainCheck,
}

impl RecallGateMode {
    /// Stable lowercase identifier for telemetry traces.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::MultiSession => "multi_session",
            Self::Temporal => "temporal",
            Self::Contradiction => "contradiction",
            Self::AbstainCheck => "abstain_check",
        }
    }
}

/// Hard-bounded configuration for model-driven Step-2 Recall Gate augmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundedVerificationConfig {
    /// Maximum newly injected second-hop hits per recall (default `3`).
    pub max_injected_hits: usize,
    /// Number of top Stage-1 hits summarized into the `[RECALL_GATE]` prompt (default `6`).
    pub inspect_top_n: usize,
}

impl Default for BoundedVerificationConfig {
    fn default() -> Self {
        Self {
            max_injected_hits: 3,
            inspect_top_n: 6,
        }
    }
}

/// Observability trace recorded on [`PipelineRecallOutcome`] when a `[RECALL_GATE]` router
/// evaluates or augments a recall turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationTrace {
    /// `true` when the `[RECALL_GATE]` executed a second-hop query.
    pub triggered: bool,
    /// Predicted cognitive recall mode from `[RECALL_GATE]`, if called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_mode: Option<RecallGateMode>,
    /// Whether `[RECALL_GATE]` requested attaching L2 observational rollups.
    #[serde(default)]
    pub need_card: bool,
    /// Bridge query executed on hop 2 (at most 1 query).
    pub micro_queries_run: Vec<String>,
    /// Fact IDs newly injected by the bounded hop-2 lookup.
    pub added_fact_ids: Vec<String>,
}

/// Result returned by pipeline recall execution.
#[derive(Debug, Clone)]
pub struct PipelineRecallOutcome {
    /// Final ranked recall hits (empty if the abstention gate abstained).
    pub hits: Vec<RecallHit>,
    /// `true` if any active retriever evaluated dense embeddings.
    pub used_embeddings: bool,
    /// `Some(reason)` when the active [`crate::traits::AbstentionGate`] explicitly abstained.
    pub abstained_reason: Option<String>,
    /// Telemetry collected from any subsystems running in [`ModuleMode::Shadow`].
    pub shadow_observations: Vec<ShadowObservation>,
    /// Bounded Step-2 agentic recall verification trace (empty/untriggered on fast path).
    pub verification: VerificationTrace,
}
