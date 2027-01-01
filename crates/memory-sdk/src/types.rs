//! Serializable domain types and request/response DTOs for `opensecond-memory`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use opensecond_revision::Authority;
use serde::{Deserialize, Serialize};

/// Ordered epistemic entrenchment tier for stored facts.
///
/// Maps directly onto `opensecond_revision::Authority` so lower-trust inputs cannot silently
/// overwrite higher-trust assertions.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AuthorityTier {
    /// Unverified external document, webhook, or inferred signal (`Authority::Inferred`).
    External,
    /// Assistant assertion or derived summary (`Authority::Reported`).
    Assistant,
    /// External/assistant assertion explicitly confirmed by the user (`Authority::Observed`).
    OwnerConfirmed,
    /// Direct user statement or preference (`Authority::Authoritative`).
    #[default]
    Owner,
}

impl AuthorityTier {
    /// Canonical lowercase wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::External => "external",
            Self::Assistant => "assistant",
            Self::OwnerConfirmed => "owner_confirmed",
            Self::Owner => "owner",
        }
    }

    /// Corresponding `opensecond-revision` epistemic entrenchment rank.
    pub const fn authority(self) -> Authority {
        match self {
            Self::External => Authority::Inferred,
            Self::Assistant => Authority::Reported,
            Self::OwnerConfirmed => Authority::Observed,
            Self::Owner => Authority::Authoritative,
        }
    }

    /// Baseline prior confidence for this tier.
    pub const fn confidence(self) -> f64 {
        match self {
            Self::External => 0.45,
            Self::Assistant => 0.75,
            Self::OwnerConfirmed => 0.92,
            Self::Owner => 0.98,
        }
    }
}

impl fmt::Display for AuthorityTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AuthorityTier {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "owner" | "authoritative" => Ok(Self::Owner),
            "owner_confirmed" | "owner-confirmed" | "confirmed" | "observed" => {
                Ok(Self::OwnerConfirmed)
            }
            "assistant" | "reported" => Ok(Self::Assistant),
            "external" | "inferred" => Ok(Self::External),
            other => Err(format!(
                "unknown authority '{other}'; expected one of: owner, owner_confirmed, assistant, external"
            )),
        }
    }
}

/// Lifecycle status of a persisted fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FactStatus {
    /// Currently believed truth inside its valid interval.
    Active,
    /// Replaced by a newer/higher-authority claim or rejected by entrenchment.
    Superseded,
    /// Participating in an open equal-authority conflict.
    Contested,
    /// Explicitly forgotten/retracted tombstone.
    Retracted,
    /// Recorded for audit without entering the active belief state.
    Held,
}

impl FactStatus {
    /// Canonical lowercase wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Contested => "contested",
            Self::Retracted => "retracted",
            Self::Held => "held",
        }
    }
}

impl fmt::Display for FactStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for FactStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(Self::Active),
            "superseded" => Ok(Self::Superseded),
            "contested" => Ok(Self::Contested),
            "retracted" => Ok(Self::Retracted),
            "held" => Ok(Self::Held),
            other => Err(format!("unknown fact status '{other}'")),
        }
    }
}

/// Persisted fact record stored in SQLite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactRecord {
    /// Stable fact identifier.
    pub id: String,
    /// Owning Space partition.
    pub space: String,
    /// Subject/entity name.
    pub subject: String,
    /// Canonicalized attribute or predicate.
    pub attribute: String,
    /// Fact assertion value.
    pub value: String,
    /// Display title.
    pub title: String,
    /// Grouping category (e.g. `preferences`, `architecture`, `general`).
    pub category: String,
    /// Epistemic authority tier.
    pub authority: AuthorityTier,
    /// Source locator or speaker label.
    pub source: String,
    /// Optional supporting excerpt or evidence snippet.
    pub evidence: Option<String>,
    /// Canonical slot key emitted by `opensecond-ground` + `opensecond-revision`.
    pub slot_key: String,
    /// Canonical entity identifier emitted by `opensecond-ground`.
    pub entity_id: String,
    /// Revision claim identifier emitted by `opensecond-revision`.
    pub claim_id: String,
    /// Current lifecycle status.
    pub status: FactStatus,
    /// Replacing fact ID when superseded or rejected by entrenchment.
    pub superseded_by: Option<String>,
    /// Whether this fact is pinned into the top of the Space profile.
    pub pinned: bool,
    /// Valid-time start (Unix seconds).
    pub valid_from: i64,
    /// Optional valid-time end (Unix seconds).
    pub valid_until: Option<i64>,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last modification timestamp (Unix seconds).
    pub updated_at: i64,
    /// Last recall reinforcement timestamp (Unix seconds).
    pub last_recalled_at: Option<i64>,
    /// Free-form tags associated with the fact.
    pub tags: Vec<String>,
}

/// Optional concept-graph edge declared while storing a memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RememberLinkInput {
    /// Target concept/fact identifier inside the same Space.
    pub to: String,
    /// Typed relationship kind (`requires`, `solves`, `contrasts_with`, `part_of`, `extends`).
    #[serde(default = "default_link_kind")]
    pub kind: String,
    /// Optional edge weight in `0.1..=2.0`.
    pub weight: Option<f64>,
    /// Optional human rationale.
    pub rationale: Option<String>,
}

fn default_link_kind() -> String {
    "relates".to_owned()
}

/// Request payload for storing and grounding a new memory fact.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RememberRequest {
    /// Target Space (defaults to server policy default).
    pub space: Option<String>,
    /// Subject/entity name (defaults to `title` or `"user"`).
    pub subject: Option<String>,
    /// Predicate/attribute name. Pass an explicit attribute for facts that may later be
    /// revised/superseded on the same `(subject, attribute)` slot; when omitted, a deterministic
    /// content-hashed `note_<hash>` slot is used so distinct facts on the same subject never
    /// overwrite each other.
    pub attribute: Option<String>,
    /// Fact assertion text/value.
    pub value: String,
    /// Optional short display title.
    pub title: Option<String>,
    /// Optional category (`general`, `preferences`, `architecture`, `people`, etc.).
    pub category: Option<String>,
    /// Optional epistemic authority tier (defaults to `owner`).
    pub authority: Option<AuthorityTier>,
    /// Optional provenance source label.
    pub source: Option<String>,
    /// Optional supporting excerpt/evidence.
    pub evidence: Option<String>,
    /// Optional tags for lexical recall.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Pin this fact into the Space profile.
    #[serde(default)]
    pub pinned: bool,
    /// Optional explicit valid-time start (Unix seconds).
    pub valid_from: Option<i64>,
    /// Optional explicit valid-time end (Unix seconds).
    pub valid_until: Option<i64>,
    /// Optional concept-graph links originating from the stored fact.
    #[serde(default)]
    pub links: Vec<RememberLinkInput>,
}

/// Result returned after grounding, revising, and storing a memory fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RememberReceipt {
    /// Stored fact record.
    pub fact: FactRecord,
    /// Revision outcome (`expanded`, `reinforced`, `superseded`, `contested`,
    /// `rejected_by_entrenchment`, `held`).
    pub outcome: String,
    /// Canonical slot key.
    pub slot_key: String,
    /// Canonical grounded entity ID.
    pub entity_id: String,
    /// Revision claim ID.
    pub claim_id: String,
    /// Prior fact IDs superseded by this write.
    pub superseded_fact_ids: Vec<String>,
    /// Conflict identifier when contested.
    pub conflict_id: Option<String>,
    /// Incumbent fact ID when rejected by entrenchment.
    pub incumbent_fact_id: Option<String>,
    /// Initial or current FSRS-5 retrievability.
    pub retrievability: Option<f64>,
    /// Initial or current FSRS-5 stability in days.
    pub stability_days: Option<f64>,
    /// True when an optional HTTP embedding was computed and persisted.
    pub embedded: bool,
    /// Optional non-fatal guidance (e.g. when `attribute` was omitted and a content-hashed note
    /// slot was used instead of an updatable slot).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Request payload for hybrid memory recall.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecallRequest {
    /// Target Space (defaults to server policy default; `"*"` searches all permitted Spaces).
    pub space: Option<String>,
    /// Optional list of Spaces to search across (`["*"]` searches all permitted Spaces).
    #[serde(default)]
    pub spaces: Vec<String>,
    /// Optional active project/context Space given a gentle relevance boost during cross-Space recall.
    #[serde(default)]
    pub active_space: Option<String>,
    /// Natural-language or keyword search query.
    pub query: String,
    /// Maximum hits to return (clamped to `1..=50`, default `10`).
    pub limit: Option<usize>,
    /// Include superseded/contested/retracted records for history inspection.
    #[serde(default)]
    pub include_superseded: bool,
    /// Automatically reinforce top active hits via FSRS-5 (`true` unless read-only).
    pub reinforce: Option<bool>,
    /// Spreading-activation traversal depth over the concept graph (`0..=3`, default `1`).
    pub graph_hops: Option<usize>,
}

/// Single hit returned by hybrid recall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecallHit {
    /// Matching fact record.
    pub fact: FactRecord,
    /// Combined final ranking score.
    pub score: f64,
    /// Lexical FTS5 BM25 normalized score (`0.0..=1.0`).
    pub lexical_score: f64,
    /// Spreading-activation boost from the concept graph (`>= 0.0`).
    pub graph_activation: f64,
    /// Optional cosine similarity from HTTP embeddings.
    pub embedding_score: Option<f64>,
    /// Live FSRS-5 retrievability at query time.
    pub retrievability: Option<f64>,
    /// FSRS-5 health band (`new`, `solid`, `fading`, `due`).
    pub health: String,
}

/// Response returned by hybrid recall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct RecallResponse {
    /// Primary Space searched (or `"*"` for multi-Space recall).
    pub space: String,
    /// All Spaces evaluated during this recall call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub searched_spaces: Vec<String>,
    /// Query executed.
    pub query: String,
    /// Ranked hits, highest score first.
    pub hits: Vec<RecallHit>,
    /// True when top hits received FSRS-5 recall reinforcement writes.
    pub reinforced: bool,
    /// True when an optional embedding vector contributed to scoring.
    pub used_embeddings: bool,
    /// True when Stage-2 cross-encoder reranking scored the candidate pool.
    #[serde(default)]
    pub reranked: bool,
    /// True when the calibrated abstention gate declined to return weak hits.
    #[serde(default)]
    pub abstained: bool,
    /// Explanation emitted when [`Self::abstained`] is `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abstained_reason: Option<String>,
}

/// Semantic write-gate disposition for a candidate memory assertion (ADR 0052).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteGateAction {
    /// Novel information — store as a new active fact.
    Add,
    /// Semantically redundant with an existing active fact — skip write.
    Noop,
    /// Refines or extends an existing active fact in the same slot.
    Update,
    /// Directly supersedes an outdated active fact.
    Supersede,
}

impl WriteGateAction {
    /// Canonical lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Noop => "noop",
            Self::Update => "update",
            Self::Supersede => "supersede",
        }
    }
}

/// Result of evaluating a candidate assertion against existing active facts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WriteGateDecision {
    /// Recommended write action.
    pub action: WriteGateAction,
    /// Closest incumbent active fact ID, if any.
    pub matched_fact_id: Option<String>,
    /// Normalized lexical similarity in `[0.0, 1.0]` to the closest incumbent.
    pub similarity: f64,
    /// Concise human-readable explanation.
    pub reason: String,
}

/// Request payload for distilling raw session/conversation text into atomic facts & traits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IngestRequest {
    /// Target Space (defaults to policy write Space).
    pub space: Option<String>,
    /// Raw transcript, conversation turn, or engineering note to distill.
    pub text: String,
    /// Optional provenance source label (defaults to `"ingest"`).
    pub source: Option<String>,
    /// Optional session date anchor (e.g. `"2026-12-31"`).
    pub session_date: Option<String>,
    /// Optional category override applied when deterministic fallback extracts facts.
    pub category: Option<String>,
    /// Optional epistemic authority tier (defaults to `assistant` for distilled notes, or `owner`).
    pub authority: Option<AuthorityTier>,
    /// When `true`, evaluate extraction + write-gate without mutating SQLite.
    #[serde(default)]
    pub dry_run: bool,
}

/// Summary receipt returned by `ingest`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestReceipt {
    /// Space targeted by ingestion.
    pub space: String,
    /// Whether the HTTP LLM fact extractor was used (`false` means deterministic fallback).
    pub used_extractor: bool,
    /// Whether this was a dry run.
    pub dry_run: bool,
    /// Total candidate assertions extracted.
    pub extracted: usize,
    /// Facts newly stored or updated in memory.
    pub stored: usize,
    /// Redundant duplicates skipped by the semantic write-gate (`NOOP`).
    pub skipped_noop: usize,
    /// Stored fact IDs (empty on dry run).
    pub fact_ids: Vec<String>,
    /// Per-candidate write-gate decisions.
    pub decisions: Vec<WriteGateDecision>,
    /// What a dry run would store, in the same order as [`Self::decisions`] (empty otherwise).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<IngestCandidate>,
}

/// One assertion found in ingested text, as a dry run would store it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestCandidate {
    /// Display title.
    pub title: String,
    /// Assertion text.
    pub value: String,
    /// Grouping category.
    pub category: String,
}

/// Every version that has held one memory's slot, with the revisions that led there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactTrail {
    /// Facts sharing the slot, newest first (including superseded and retracted ones).
    pub versions: Vec<FactRecord>,
    /// Revision receipts for the slot, newest first.
    pub history: Vec<RevisionHistoryEntry>,
}

/// Summary receipt returned by `import` over Markdown files or directories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReceipt {
    /// Space targeted by the import.
    pub space: String,
    /// Whether this was a dry run.
    pub dry_run: bool,
    /// Number of Markdown files scanned.
    pub files_scanned: usize,
    /// Number of secret/ignored files skipped for safety.
    pub files_skipped: usize,
    /// Number of sections extracted across scanned files.
    pub sections_found: usize,
    /// Number of sections stored or updated.
    pub stored: usize,
    /// Number of unchanged/redundant sections skipped as `NOOP`.
    pub skipped_noop: usize,
    /// Stored or updated fact IDs.
    pub fact_ids: Vec<String>,
}

/// Request payload for forgetting (retracting) a fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForgetRequest {
    /// Target Space (defaults to server policy default).
    pub space: Option<String>,
    /// Identifier of the fact to retract.
    pub fact_id: String,
    /// Optional rationale recorded in revision history.
    pub reason: Option<String>,
}

/// Receipt returned after retracting a fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgetReceipt {
    /// Space containing the retracted fact.
    pub space: String,
    /// Retracted fact identifier.
    pub fact_id: String,
    /// Revision receipt ID recorded in the audit trail.
    pub receipt_id: String,
    /// Previously contested peer fact IDs restored to `active`, if any.
    pub restored_fact_ids: Vec<String>,
}

/// Inspectable belief-revision history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionHistoryEntry {
    /// Unique revision receipt ID.
    pub receipt_id: String,
    /// Owning Space.
    pub space: String,
    /// Associated fact ID, if any.
    pub fact_id: Option<String>,
    /// Underlying `opensecond-revision` claim ID.
    pub claim_id: String,
    /// Canonical slot key.
    pub slot_key: String,
    /// Revision outcome label.
    pub outcome: String,
    /// Epistemic authority label.
    pub authority: String,
    /// Provenance source string.
    pub source: String,
    /// Optional evidence excerpt.
    pub evidence: Option<String>,
    /// Prior fact IDs superseded by this transition.
    pub superseded_fact_ids: Vec<String>,
    /// Incumbent fact ID when rejected by entrenchment.
    pub incumbent_fact_id: Option<String>,
    /// Conflict ID when applicable.
    pub conflict_id: Option<String>,
    /// Human-readable explanation.
    pub reason: String,
    /// Timestamp in Unix seconds.
    pub at_secs: i64,
}

/// One contending claim participating in an open belief conflict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConflictContenderView {
    /// Revision claim ID.
    pub claim_id: String,
    /// Mapped fact ID, if present.
    pub fact_id: Option<String>,
    /// Asserted value.
    pub value: String,
    /// Authority rank label.
    pub authority: String,
    /// Confidence in `0.0..=1.0`.
    pub confidence: f64,
    /// Valid-time start (Unix seconds).
    pub valid_from: i64,
}

/// Open belief conflict awaiting adjudication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConflictView {
    /// Conflict identifier.
    pub conflict_id: String,
    /// Owning Space.
    pub space: String,
    /// Canonical slot key.
    pub slot_key: String,
    /// Contending claims.
    pub contenders: Vec<ConflictContenderView>,
    /// Creation timestamp (Unix seconds).
    pub opened_at: i64,
}

/// Concept node view exposed by graph inspection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConceptNodeView {
    /// Concept identifier (often a fact ID).
    pub concept_id: String,
    /// Owning Space.
    pub space: String,
    /// Linked fact ID, if backed by a fact.
    pub fact_id: Option<String>,
    /// Display title.
    pub title: String,
    /// Short intuition/explanation.
    pub intuition: String,
    /// Optional formal anchor.
    pub formal_anchor: Option<String>,
    /// Optional failure boundary.
    pub where_it_breaks: Option<String>,
    /// Topic tags.
    pub topics: Vec<String>,
    /// Live FSRS-5 retrievability.
    pub retrievability: Option<f64>,
    /// FSRS-5 health band (`new`, `solid`, `fading`, `due`).
    pub health: String,
    /// True when all transitive prerequisites meet readiness threshold.
    pub prerequisites_ready: bool,
    /// Unready prerequisite concept IDs.
    pub unready_prerequisites: Vec<String>,
    /// Last update timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Weighted directed edge in the Space concept graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConceptEdgeView {
    /// Owning Space.
    pub space: String,
    /// Origin concept ID.
    pub from_concept_id: String,
    /// Target concept ID.
    pub to_concept_id: String,
    /// Typed relationship kind.
    pub kind: String,
    /// Association weight in `0.1..=2.0`.
    pub weight: f64,
    /// Optional rationale.
    pub rationale: Option<String>,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last update timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Graph inspection payload (full Space graph or bounded local neighborhood).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphView {
    /// Inspected Space.
    pub space: String,
    /// Center concept ID when viewing a neighborhood.
    pub center_concept_id: Option<String>,
    /// True when a directed cycle exists in `requires` edges.
    pub has_prerequisite_cycle: bool,
    /// Nodes included in this view.
    pub nodes: Vec<ConceptNodeView>,
    /// Edges connecting included nodes.
    pub edges: Vec<ConceptEdgeView>,
}

/// Request payload to create or update a weighted directed edge inside one Space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphLinkRequest {
    /// Owning Space (defaults to server policy default).
    pub space: Option<String>,
    /// Origin concept ID.
    pub from: String,
    /// Target concept ID.
    pub to: String,
    /// Relationship kind (`requires`, `solves`, `contrasts_with`, `part_of`, `extends`).
    pub kind: String,
    /// Optional edge weight in `0.1..=2.0` (default `1.0`).
    pub weight: Option<f64>,
    /// Optional rationale.
    pub rationale: Option<String>,
    /// Optional title to auto-create missing origin concept inside `space`.
    pub from_title: Option<String>,
    /// Optional title to auto-create missing target concept inside `space`.
    pub to_title: Option<String>,
}

/// Request payload to create or update a standalone concept node inside one Space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphUpsertConceptRequest {
    /// Owning Space (defaults to server policy default).
    pub space: Option<String>,
    /// Concept identifier.
    pub concept_id: String,
    /// Human-readable title.
    pub title: String,
    /// Core intuition/summary.
    pub intuition: String,
    /// Optional formal anchor.
    pub formal_anchor: Option<String>,
    /// Optional failure boundary.
    pub where_it_breaks: Option<String>,
    /// Optional topics.
    #[serde(default)]
    pub topics: Vec<String>,
}

/// FSRS-5 retention snapshot for a single tracked item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetentionItemView {
    /// Item identifier (fact ID or concept ID).
    pub item_id: String,
    /// Owning Space.
    pub space: String,
    /// Display title.
    pub title: String,
    /// FSRS-5 Difficulty (`1.0..=10.0`).
    pub difficulty: Option<f64>,
    /// FSRS-5 Stability in days.
    pub stability_days: Option<f64>,
    /// Live retrievability (`0.0..=1.0`).
    pub retrievability: Option<f64>,
    /// Health band (`new`, `solid`, `fading`, `due`).
    pub health: String,
    /// Total reviews recorded.
    pub review_count: u32,
    /// Total lapses recorded.
    pub lapses: u32,
    /// Last review timestamp (Unix seconds).
    pub last_review_at: Option<i64>,
    /// Projected next-due timestamp (Unix seconds).
    pub next_due_at: Option<i64>,
}

/// Receipt returned after an explicit FSRS-5 review outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetentionReviewReceipt {
    /// Review identifier.
    pub review_id: String,
    /// Updated item retention snapshot.
    pub item: RetentionItemView,
    /// Applied outcome label.
    pub outcome: String,
    /// FSRS-5 rating label (`Easy`, `Good`, `Hard`, `Again`).
    pub rating: String,
    /// Elapsed days since previous review.
    pub elapsed_days: f64,
    /// Retrievability immediately before review.
    pub retrievability_before: f64,
    /// Scheduled interval until desired retention (days).
    pub next_interval_days: f64,
    /// Ratio of new stability to previous stability.
    pub stability_ratio: Option<f64>,
    /// Review timestamp (Unix seconds).
    pub reviewed_at: i64,
}

/// Lifecycle state for a logged lesson or correction rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonStatus {
    /// Provisional trial rule surfaced in profiles until promoted or dropped.
    Trial,
    /// Promoted standing rule surfaced persistently in profiles.
    Standing,
    /// Dropped/archived rule no longer surfaced in profiles.
    Dropped,
}

impl LessonStatus {
    /// Canonical lowercase wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trial => "trial",
            Self::Standing => "standing",
            Self::Dropped => "dropped",
        }
    }
}

impl fmt::Display for LessonStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LessonStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "trial" => Ok(Self::Trial),
            "standing" => Ok(Self::Standing),
            "dropped" => Ok(Self::Dropped),
            other => Err(format!(
                "unknown lesson status '{other}'; expected trial, standing, or dropped"
            )),
        }
    }
}

/// Persisted correction/lesson or structured procedural playbook record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonRecord {
    /// Numeric lesson/playbook identifier.
    pub lesson_id: i64,
    /// Owning Space.
    pub space: String,
    /// Concise actionable rule or playbook title.
    pub rule: String,
    /// Optional quote of what the user said.
    pub said: Option<String>,
    /// Optional summary of what went wrong.
    pub wrong: Option<String>,
    /// Current status (`trial`, `standing`, `dropped`).
    pub status: LessonStatus,
    /// Provenance source label.
    pub source: String,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last modification timestamp (Unix seconds).
    pub updated_at: i64,
    /// Timestamp when promoted to standing.
    pub promoted_at: Option<i64>,
    /// Timestamp when dropped.
    pub dropped_at: Option<i64>,
    /// Optional trigger pattern (error message, task intent, or command signature).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_signature: Option<String>,
    /// Optional environment tags (`macos`, `linux`, `rust`, `ios`, repo name, etc.).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub environment_tags: Vec<String>,
    /// Ordered verified procedural steps to follow when this playbook triggers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verified_steps: Vec<String>,
    /// Explicit anti-patterns ("do not do X") surfaced as warnings in hooks and prompts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anti_patterns: Vec<String>,
    /// Count of verified successful applications of this playbook.
    #[serde(default)]
    pub success_count: u64,
    /// Count of observed failures when applying this playbook.
    #[serde(default)]
    pub failure_count: u64,
    /// Timestamp when this playbook was last verified working (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_verified_at: Option<i64>,
    /// Monotonic playbook version incremented when steps or rules are revised.
    #[serde(default = "default_playbook_version")]
    pub version: u32,
    /// Optional linked source fact ID (forgetting that fact also scrubs this playbook).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_fact_id: Option<String>,
}

const fn default_playbook_version() -> u32 {
    1
}

/// Request payload for logging a new lesson/correction or structured procedural playbook.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLessonRequest {
    /// Owning Space (defaults to server policy default).
    pub space: Option<String>,
    /// Actionable rule text or playbook summary.
    pub rule: String,
    /// Optional quote of what the user said.
    pub said: Option<String>,
    /// Optional description of what went wrong.
    pub wrong: Option<String>,
    /// Optional source label.
    pub source: Option<String>,
    /// Record immediately as a standing rule instead of a trial rule.
    #[serde(default)]
    pub standing: bool,
    /// Optional trigger pattern (error signature, command, or recurring task intent).
    #[serde(default)]
    pub trigger_signature: Option<String>,
    /// Optional environment tags (OS, toolchain, repo, platform).
    #[serde(default)]
    pub environment_tags: Vec<String>,
    /// Optional ordered verified steps for executing this playbook.
    #[serde(default)]
    pub verified_steps: Vec<String>,
    /// Optional explicit anti-patterns to avoid.
    #[serde(default)]
    pub anti_patterns: Vec<String>,
    /// Optional source fact ID linking this playbook to a memory fact for cascading unlearning.
    #[serde(default)]
    pub source_fact_id: Option<String>,
}

/// Execution outcome recorded against a procedural playbook/lesson.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybookOutcome {
    /// Applying the playbook succeeded.
    Success,
    /// Applying the playbook failed or needed revision.
    Failure,
}

impl PlaybookOutcome {
    /// Canonical lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
        }
    }
}

impl fmt::Display for PlaybookOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PlaybookOutcome {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "success" | "pass" | "passed" | "ok" | "worked" => Ok(Self::Success),
            "failure" | "fail" | "failed" | "broken" => Ok(Self::Failure),
            other => Err(format!(
                "unknown playbook outcome '{other}'; expected success or failure"
            )),
        }
    }
}

/// One ranked procedural playbook match returned for a query or prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybookMatch {
    /// Matched active playbook/lesson record.
    pub lesson: LessonRecord,
    /// Combined relevance + reliability score (`> 0.0`).
    pub score: f64,
    /// Reliability score in `[0.0, 1.0]` derived from `success_count`/`failure_count`.
    pub reliability: f64,
    /// True when the query matched the playbook's `trigger_signature`.
    pub matched_trigger: bool,
    /// Environment tags that overlapped with the caller's environment.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matched_env_tags: Vec<String>,
}

/// Closed-loop utility feedback outcome recorded for recalled facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackOutcome {
    /// Recalled memory helped solve the task (reinforces FSRS-5 stability/retrievability).
    Helpful,
    /// Recalled memory was shown but not used (telemetry only; no destructive decay).
    Unused,
    /// Recalled memory was inaccurate (lowers confidence, negative FSRS-5, contests/supersedes).
    Wrong,
    /// Recalled memory is stale (lowers confidence, negative FSRS-5, contests/supersedes).
    Outdated,
}

impl FeedbackOutcome {
    /// Canonical lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Helpful => "helpful",
            Self::Unused => "unused",
            Self::Wrong => "wrong",
            Self::Outdated => "outdated",
        }
    }
}

impl fmt::Display for FeedbackOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for FeedbackOutcome {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "helpful" | "useful" | "used" | "good" => Ok(Self::Helpful),
            "unused" | "ignored" | "neutral" => Ok(Self::Unused),
            "wrong" | "incorrect" | "false" => Ok(Self::Wrong),
            "outdated" | "stale" | "obsolete" => Ok(Self::Outdated),
            other => Err(format!(
                "unknown feedback outcome '{other}'; expected one of: helpful, unused, wrong, outdated"
            )),
        }
    }
}

/// Aggregate closed-loop recall utility telemetry for a Space or across visible Spaces.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FactUtilityStats {
    /// Total `helpful` feedback signals recorded.
    pub helpful_count: u64,
    /// Total `unused` feedback signals recorded.
    pub unused_count: u64,
    /// Total `wrong` feedback signals recorded.
    pub wrong_count: u64,
    /// Total `outdated` feedback signals recorded.
    pub outdated_count: u64,
    /// Total feedback events recorded across all outcomes.
    pub total_feedback: u64,
    /// Recall hit rate (`helpful / total_feedback` in `[0.0, 1.0]`, `0.0` when no feedback yet).
    pub hit_rate: f64,
    /// Decisive utility ratio (`helpful / (helpful + wrong + outdated)` in `[0.0, 1.0]`).
    pub utility_ratio: f64,
    /// Timestamp of the most recent feedback event (Unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_feedback_at: Option<i64>,
}

/// Request payload for closed-loop utility feedback on recalled facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackRequest {
    /// Optional target Space (if omitted, resolves each fact's Space inside permitted Spaces).
    pub space: Option<String>,
    /// One or more recalled fact IDs being rated.
    pub fact_ids: Vec<String>,
    /// Outcome observed (`helpful`, `unused`, `wrong`, `outdated`).
    pub outcome: FeedbackOutcome,
    /// Optional explanation or context recorded in feedback & revision logs.
    pub reason: Option<String>,
    /// Optional replacement value; when supplied with `wrong`/`outdated` on a single fact,
    /// triggers AGM supersession on the same `(subject, attribute)` slot.
    #[serde(default)]
    pub replacement_value: Option<String>,
    /// Optional originating query string for hit-rate diagnostics.
    #[serde(default)]
    pub query: Option<String>,
}

/// Per-fact state transition produced by [`FeedbackRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactFeedbackItemResult {
    /// Rated fact identifier.
    pub fact_id: String,
    /// Owning Space.
    pub space: String,
    /// Applied feedback outcome.
    pub outcome: FeedbackOutcome,
    /// Resulting lifecycle status after feedback.
    pub status_after: FactStatus,
    /// Resulting confidence score in `[0.0, 1.0]`.
    pub confidence_after: f64,
    /// Replacement fact ID when AGM supersession was triggered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by_fact_id: Option<String>,
    /// Updated FSRS-5 stability in days, if tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsrs_stability_days: Option<f64>,
    /// Updated FSRS-5 retrievability, if tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fsrs_retrievability: Option<f64>,
    /// Optional revision audit receipt ID emitted for `wrong`/`outdated` transitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_receipt_id: Option<String>,
}

/// Receipt returned after recording closed-loop utility feedback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackReceipt {
    /// Applied feedback outcome.
    pub outcome: FeedbackOutcome,
    /// Per-fact updates successfully applied.
    pub applied: Vec<FactFeedbackItemResult>,
    /// Fact IDs that were not found inside permitted Spaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_fact_ids: Vec<String>,
    /// Updated aggregate utility statistics across the affected Space(s).
    pub utility: FactUtilityStats,
    /// Timestamp when feedback was recorded (Unix seconds).
    pub recorded_at: i64,
}

/// Synthesized Space memory profile ready for prompt injection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileView {
    /// Profile Space.
    pub space: String,
    /// Rendered Markdown profile.
    pub markdown: String,
    /// Number of active facts included.
    pub fact_count: usize,
    /// Number of standing lessons included.
    pub standing_lessons: usize,
    /// Number of trial lessons included.
    pub trial_lessons: usize,
    /// Count of open belief conflicts in this Space.
    pub open_conflicts: usize,
    /// Count of fading or due items in this Space.
    pub decaying_count: usize,
    /// Approximate token count (`chars / 4`, rounded up).
    pub estimated_tokens: usize,
}

/// Summary row for a single visible Space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceSummary {
    /// Space identifier.
    pub space: String,
    /// Active facts count.
    pub active_facts: usize,
    /// Concept node count.
    pub concepts: usize,
    /// Active (trial + standing) lessons count.
    pub active_lessons: usize,
    /// Open belief conflict count.
    pub open_conflicts: usize,
    /// Count of items currently `due` under FSRS-5.
    pub due_items: usize,
}

/// Health and statistics snapshot for a single Space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryStats {
    /// Space inspected.
    pub space: String,
    /// Active facts count.
    pub active_facts: usize,
    /// Superseded facts count.
    pub superseded_facts: usize,
    /// Contested facts count.
    pub contested_facts: usize,
    /// Retracted facts count.
    pub retracted_facts: usize,
    /// Held facts count.
    pub held_facts: usize,
    /// Concept node count.
    pub concepts: usize,
    /// Directed concept edge count.
    pub edges: usize,
    /// Standing lessons count.
    pub standing_lessons: usize,
    /// Trial lessons count.
    pub trial_lessons: usize,
    /// Dropped lessons count.
    pub dropped_lessons: usize,
    /// Open belief conflicts count.
    pub open_conflicts: usize,
    /// FSRS-5 items in `new` band.
    pub health_new: usize,
    /// FSRS-5 items in `solid` band.
    pub health_solid: usize,
    /// FSRS-5 items in `fading` band.
    pub health_fading: usize,
    /// FSRS-5 items in `due` band.
    pub health_due: usize,
    /// Items ordered for active recall review by `opensecond-mnemonic`.
    pub due_queue: Vec<RetentionItemView>,
    /// Closed-loop recall utility telemetry for this Space.
    #[serde(default)]
    pub utility: FactUtilityStats,
    /// Number of active structured procedural playbooks (lessons with trigger/steps/anti-patterns).
    #[serde(default)]
    pub active_playbooks: usize,
}

/// Kind of Level-2 living rollup synthesized during hierarchical consolidation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollupKind {
    /// Deduplicated inventory of items under a semantic category (e.g. `plant`, `model_kit`).
    CategoryInventory,
    /// Chronological progression of facts mentioning a recurring entity/subject.
    EntityTimeline,
    /// Whole-history chronological arc of user-driven milestones across episodes.
    TopicArc,
    /// Paired contradictory/denial vs affirmative claims detected within a Space.
    ContradictionLog,
}

impl RollupKind {
    /// Canonical lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CategoryInventory => "category_inventory",
            Self::EntityTimeline => "entity_timeline",
            Self::TopicArc => "topic_arc",
            Self::ContradictionLog => "contradiction_log",
        }
    }
}

impl fmt::Display for RollupKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for RollupKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "category_inventory" => Ok(Self::CategoryInventory),
            "entity_timeline" => Ok(Self::EntityTimeline),
            "topic_arc" => Ok(Self::TopicArc),
            "contradiction_log" => Ok(Self::ContradictionLog),
            other => Err(format!(
                "unknown rollup kind '{other}'; expected category_inventory, entity_timeline, topic_arc, or contradiction_log"
            )),
        }
    }
}

/// One typed item/event extracted into a Level-1 [`EpisodeCard`] with L0 provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeItem {
    /// Semantic category key (e.g. `plant`, `model_kit`, `project`, `trip`).
    pub category: String,
    /// Concrete item or milestone label.
    pub item: String,
    /// Action/state verb (e.g. `acquired`, `built`, `led`, `visited`, `updated`).
    pub action: String,
    /// Optional date or timestamp anchor from the source episode.
    #[serde(default)]
    pub date: String,
    /// Concise grounded detail snippet from the verbatim user turn.
    #[serde(default)]
    pub detail: String,
    /// Grounded Level-0 `fact_id` that produced this item.
    pub source_fact_id: String,
}

/// Level-1 per-session grounded episode card synthesized from Level-0 facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeCard {
    /// Stable episode card identifier inside `space`.
    pub id: String,
    /// Owning Space.
    pub space: String,
    /// Logical session identifier grouping related turns/chunks.
    pub session_id: String,
    /// First monotonic ingestion sequence index covered by this episode.
    pub seq_start: u64,
    /// Last monotonic ingestion sequence index covered by this episode.
    pub seq_end: u64,
    /// Best human-readable date/timestamp anchor for this episode.
    pub occurred_at: String,
    /// Concise episode title.
    pub title: String,
    /// Grounded 1–3 sentence summary derived from user-turn milestones.
    pub summary_md: String,
    /// Salient named entities observed in this episode.
    pub entities: Vec<String>,
    /// Semantic categories observed in this episode.
    pub categories: Vec<String>,
    /// Typed items/acquisitions/milestones grounded to L0 `source_fact_id`s.
    pub items: Vec<EpisodeItem>,
    /// Explicit denial/contradiction statements captured with `(source_fact_id, excerpt)`.
    pub denials: Vec<(String, String)>,
    /// Ordered L0 `fact_id`s backing this card (for mandatory cascading `on_forget` scrubbing).
    pub source_fact_ids: Vec<String>,
    /// Last update timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Level-2 living rollup synthesized incrementally from Level-1 [`EpisodeCard`]s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LivingRollup {
    /// Owning Space.
    pub space: String,
    /// Rollup family (`category_inventory`, `entity_timeline`, `topic_arc`, `contradiction_log`).
    pub kind: RollupKind,
    /// Stable key within `(space, kind)` (e.g. `plant`, `rachel`, `__project_arc__`).
    pub rollup_key: String,
    /// Human-readable rollup heading.
    pub title: String,
    /// Compact grounded Markdown listing items/events with `[date | fact:<id>]` citations.
    pub body_md: String,
    /// Number of distinct grounded items/milestones in this rollup.
    pub item_count: usize,
    /// Ordered L0 `fact_id`s backing this rollup (scrubbed immediately on `forget`/`supersede`).
    pub source_fact_ids: Vec<String>,
    /// Monotonic rollup version incremented on every consolidation or scrub.
    pub version: u64,
    /// Last update timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Per-Space consolidation watermark stored in `consolidation_cursors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationCursor {
    /// Owning Space.
    pub space: String,
    /// Number of active L0 facts processed in the last consolidation pass.
    pub consolidated_count: usize,
    /// Max `updated_at` timestamp seen among consolidated facts.
    pub last_fact_updated_at: i64,
    /// Backend identifier (`heuristic` or `http:<model>`).
    pub backend: String,
    /// Timestamp of the last consolidation pass (Unix seconds).
    pub updated_at: i64,
}

/// Summary report returned after running Space consolidation (`L0 → L1 → L2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationReport {
    /// Consolidated Space.
    pub space: String,
    /// Backend used (`heuristic` or `http:<model>`).
    pub backend: String,
    /// `true` when executed in dry-run preview mode without persisting to SQLite.
    pub dry_run: bool,
    /// Active L0 facts scanned.
    pub facts_scanned: usize,
    /// Level-1 episode cards synthesized.
    pub episode_cards: usize,
    /// Level-2 living rollups synthesized.
    pub living_rollups: usize,
    /// Breakdown of rollups by kind (`category_inventory`, `entity_timeline`, `topic_arc`, `contradiction_log`).
    pub rollup_counts: BTreeMap<String, usize>,
    /// Optional preview of generated rollups.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rollups: Vec<LivingRollup>,
    /// Timestamp of completion (Unix seconds).
    pub consolidated_at: i64,
}

/// Snapshot of persisted L1 episode cards and L2 living rollups for inspection (UI / API / CLI).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollupsView {
    /// Space inspected (or `"*"` across visible Spaces).
    pub space: String,
    /// Persisted L1 episode cards.
    pub episode_cards: Vec<EpisodeCard>,
    /// Persisted L2 living rollups.
    pub living_rollups: Vec<LivingRollup>,
    /// Per-Space consolidation cursors.
    pub cursors: Vec<ConsolidationCursor>,
}
