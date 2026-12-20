//! Serializable domain types and request/response DTOs for `opensecond-memory`.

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
    /// Predicate/attribute name (defaults to `"fact_value"`).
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
}

/// Request payload for hybrid memory recall.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecallRequest {
    /// Target Space (defaults to server policy default).
    pub space: Option<String>,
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
pub struct RecallResponse {
    /// Space searched.
    pub space: String,
    /// Query executed.
    pub query: String,
    /// Ranked hits, highest score first.
    pub hits: Vec<RecallHit>,
    /// True when top hits received FSRS-5 recall reinforcement writes.
    pub reinforced: bool,
    /// True when an optional embedding vector contributed to scoring.
    pub used_embeddings: bool,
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

/// Persisted correction/lesson record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LessonRecord {
    /// Numeric lesson identifier.
    pub lesson_id: i64,
    /// Owning Space.
    pub space: String,
    /// Concise actionable rule.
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
}

/// Request payload for logging a new lesson/correction rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLessonRequest {
    /// Owning Space (defaults to server policy default).
    pub space: Option<String>,
    /// Actionable rule text.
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
}
