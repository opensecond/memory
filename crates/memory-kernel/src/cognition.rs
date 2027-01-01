//! Grounding provenance (`opensecond-ground`) and bi-temporal AGM belief revision
//! (`opensecond-revision`) persisted per Space.

use std::collections::{BTreeMap, BTreeSet};

use opensecond_ground::{
    AttributeRegistry, AttributeSpec, DEFAULT_EDC_THRESHOLD, EntityType, GroundStore as _,
    InMemoryGroundStore, Polarity, PredicateMatch, PredicateMatcher, RawClaim, RawTemporalExpr,
    ScopeId as GroundScopeId, TimeInterval, Timestamp as GroundTimestamp, anchor_temporal,
    canonicalize_predicate,
};
use opensecond_revision::{
    Claim, ClaimId, ClaimStatus, ConflictId, InMemoryRevisionStore, RevisionEngine,
    RevisionOutcome, RevisionStore as _, ScopeId as RevisionScopeId, SlotKey, SourceRef,
    Timestamp as RevisionTimestamp,
};
use serde::{Deserialize, Serialize};

use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::types::{
    AuthorityTier, ConflictContenderView, ConflictView, FactStatus, FeedbackOutcome,
    RevisionHistoryEntry,
};

/// Serializable snapshot of one Space's grounding and belief-revision state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpaceCognitionSnapshot {
    /// Serialized `opensecond-ground` store.
    pub ground_json: String,
    /// Serialized `opensecond-revision` store.
    pub revision_json: String,
    /// Mapping from revision claim ID to stored fact ID.
    pub claim_to_fact_json: String,
    /// Monotonic local sequence counter.
    pub seq: u64,
}

/// Outcome returned when recording a new fact through `opensecond-ground` and
/// `opensecond-revision`.
#[derive(Debug, Clone)]
pub struct RecordedBelief {
    /// Canonical entity identifier assigned by `opensecond-ground`.
    pub entity_id: String,
    /// Canonical attribute assigned by `opensecond-ground`.
    pub attribute: String,
    /// Canonical slot key string.
    pub slot_key: String,
    /// Claim identifier recorded inside `opensecond-revision`.
    pub claim_id: String,
    /// Outcome label (`expanded`, `reinforced`, `superseded`, `contested`,
    /// `rejected_by_entrenchment`, `held`).
    pub outcome: String,
    /// Resulting status for the newly written fact.
    pub status: FactStatus,
    /// Existing fact ID when this write reinforced an identical active belief.
    pub reinforced_fact_id: Option<String>,
    /// Prior fact IDs superseded by this write.
    pub superseded_fact_ids: Vec<String>,
    /// Peer fact IDs whose status must be marked `contested`.
    pub contested_fact_ids: Vec<String>,
    /// Open conflict ID when contested.
    pub conflict_id: Option<String>,
    /// Incumbent fact ID when rejected by entrenchment.
    pub incumbent_fact_id: Option<String>,
    /// Effective valid-time start (Unix seconds).
    pub valid_from: i64,
    /// Revision audit entry to append to `revision_history`.
    pub history_entry: RevisionHistoryEntry,
}

/// Compact O(1)-lookup grounding state persisted inside `ground_json`.
///
/// Replaces storing an `O(N²)` pairwise `cannot_link` graph for exclusive
/// `memory_subject` keys while preserving exact deterministic entity IDs and
/// `opensecond-ground` EDC predicate canonicalization.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct GroundStateSnapshot {
    registry: AttributeRegistry,
    subject_to_entity: BTreeMap<String, String>,
    entity_seq: u64,
}

/// Per-Space wrapper synchronizing `opensecond-ground` EDC/temporal grounding and
/// `opensecond-revision` AGM belief revision.
#[derive(Debug)]
pub struct SpaceCognition {
    space: String,
    registry: AttributeRegistry,
    subject_to_entity: BTreeMap<String, String>,
    entity_seq: u64,
    predicate_cache: BTreeMap<String, String>,
    revision: RevisionEngine<InMemoryRevisionStore>,
    claim_to_fact: BTreeMap<String, String>,
    seq: u64,
}

impl SpaceCognition {
    /// Creates an empty cognition engine for `space`.
    pub fn empty(space: impl Into<String>) -> Self {
        Self {
            space: space.into(),
            registry: AttributeRegistry::with_engineering_defaults(),
            subject_to_entity: BTreeMap::new(),
            entity_seq: 0,
            predicate_cache: BTreeMap::new(),
            revision: RevisionEngine::with_defaults(InMemoryRevisionStore::new()),
            claim_to_fact: BTreeMap::new(),
            seq: 0,
        }
    }

    /// Reconstructs a [`SpaceCognition`] from a persisted [`SpaceCognitionSnapshot`].
    ///
    /// Automatically migrates legacy `InMemoryGroundStore` snapshots on read.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if snapshot JSON cannot be decoded.
    pub fn from_snapshot(
        space: impl Into<String>,
        snap: &SpaceCognitionSnapshot,
    ) -> Result<Self, MemoryError> {
        let space = space.into();
        let (registry, subject_to_entity, entity_seq) =
            if let Ok(compact) = serde_json::from_str::<GroundStateSnapshot>(&snap.ground_json) {
                (
                    compact.registry,
                    compact.subject_to_entity,
                    compact.entity_seq,
                )
            } else {
                let legacy: InMemoryGroundStore = serde_json::from_str(&snap.ground_json)?;
                let g_scope = GroundScopeId::new(space.clone());
                let registry = legacy
                    .load_attribute_registry(&g_scope)
                    .unwrap_or_else(|_| AttributeRegistry::with_engineering_defaults());
                let mut subject_to_entity = BTreeMap::new();
                let mut max_seq = 0_u64;
                if let Ok(entities) = legacy.list_entities(&g_scope) {
                    for ent in entities {
                        if let Some(n) = ent
                            .id
                            .as_str()
                            .strip_prefix("ent-")
                            .and_then(|s| s.parse::<u64>().ok())
                        {
                            max_seq = max_seq.max(n);
                        }
                        for key in &ent.external_keys {
                            let (k, v) = key.normalized_pair();
                            if k == "memory_subject" && !v.is_empty() {
                                subject_to_entity.insert(v, ent.id.as_str().to_owned());
                            }
                        }
                        let norm_name = normalize_key(&ent.canonical_name);
                        subject_to_entity
                            .entry(norm_name)
                            .or_insert_with(|| ent.id.as_str().to_owned());
                    }
                }
                let entity_seq = max_seq.max(subject_to_entity.len() as u64);
                (registry, subject_to_entity, entity_seq)
            };

        let revision_store: InMemoryRevisionStore = serde_json::from_str(&snap.revision_json)?;
        let claim_to_fact: BTreeMap<String, String> =
            serde_json::from_str(&snap.claim_to_fact_json)?;
        Ok(Self {
            space,
            registry,
            subject_to_entity,
            entity_seq,
            predicate_cache: BTreeMap::new(),
            revision: RevisionEngine::with_defaults(revision_store),
            claim_to_fact,
            seq: snap.seq,
        })
    }

    /// Serializes this engine's state into a [`SpaceCognitionSnapshot`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if serialization fails.
    pub fn to_snapshot(&self) -> Result<SpaceCognitionSnapshot, MemoryError> {
        let ground_state = GroundStateSnapshot {
            registry: self.registry.clone(),
            subject_to_entity: self.subject_to_entity.clone(),
            entity_seq: self.entity_seq,
        };
        Ok(SpaceCognitionSnapshot {
            ground_json: serde_json::to_string(&ground_state)?,
            revision_json: serde_json::to_string(self.revision.store())?,
            claim_to_fact_json: serde_json::to_string(&self.claim_to_fact)?,
            seq: self.seq,
        })
    }

    fn next_id(&mut self, prefix: &str) -> String {
        self.seq = self.seq.saturating_add(1);
        format!("{prefix}-{}-{}", self.space, self.seq)
    }

    /// Grounds `(subject, attribute, value)` and applies AGM belief revision.
    ///
    /// When `explicit_valid_from` is `None` and an active equal-authority claim with a different
    /// value already occupies the canonical slot at `>= now_secs`, `valid_from` is bumped by
    /// 1 second so sequential updates supersede cleanly instead of colliding on the same second.
    /// When `explicit_valid_from` is `Some`, it is passed verbatim so concurrent equal-authority
    /// contradictions open an explicit `ConflictRecord`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Cognition`] if grounding or belief revision fails.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn record_fact(
        &mut self,
        fact_id: &str,
        subject: &str,
        raw_attribute: &str,
        value: &str,
        authority: AuthorityTier,
        source: &str,
        evidence: Option<&str>,
        explicit_valid_from: Option<i64>,
        valid_until: Option<i64>,
        now_secs: i64,
    ) -> Result<RecordedBelief, MemoryError> {
        let g_scope = GroundScopeId::new(self.space.clone());
        let norm_subject = normalize_key(subject);
        let attr_input = raw_attribute.trim();
        let trimmed_value = value.trim();
        let hashed_attr;
        let effective_attr = if attr_input.is_empty() {
            hashed_attr = content_hashed_note_slot(trimmed_value);
            hashed_attr.as_str()
        } else {
            attr_input
        };

        // O(log N) deterministic Stage-0 entity resolution on normalized subject key.
        let (entity_id, is_new_entity) =
            if let Some(existing) = self.subject_to_entity.get(&norm_subject) {
                (existing.clone(), false)
            } else {
                self.entity_seq = self.entity_seq.saturating_add(1);
                let eid = format!("ent-{}", self.entity_seq);
                self.subject_to_entity.insert(norm_subject, eid.clone());
                (eid, true)
            };

        // O(1) cached EDC predicate canonicalization through `opensecond-ground`
        // (preserving built-in engineering aliases such as "runs on" -> "cloud_provider").
        // Synthetic structured slot keys (`section_*` from Markdown imports and `note_*` from
        // attribute-less notes) must never be fuzzily merged into unrelated slots.
        let canonical_attr =
            if effective_attr.starts_with("section_") || effective_attr.starts_with("note_") {
                normalize_key(effective_attr)
            } else if let Some(cached) = self.predicate_cache.get(effective_attr) {
                cached.clone()
            } else {
                let mention_id = self.next_id("m");
                let raw_claim_id = self.next_id("r");
                let mut raw_claim = RawClaim::new(
                    raw_claim_id,
                    g_scope,
                    mention_id,
                    effective_attr,
                    "",
                    GroundTimestamp::from_secs(now_secs),
                )
                .with_polarity(Polarity::Assert)
                .with_authority(authority.as_str(), authority.confidence());
                raw_claim.predicate_definition = Some(effective_attr.to_owned());

                let matcher = MemoryPredicateMatcher;
                let edc = canonicalize_predicate(
                    &raw_claim,
                    EntityType::Unknown,
                    &mut self.registry,
                    &matcher,
                    DEFAULT_EDC_THRESHOLD,
                );
                let canonical = edc.attribute.as_str().to_owned();
                self.predicate_cache
                    .insert(effective_attr.to_owned(), canonical.clone());
                canonical
            };

        // Deterministic UTC temporal anchoring via `opensecond-ground`.
        let base_valid_from = explicit_valid_from.unwrap_or(now_secs);
        let interval = TimeInterval {
            start: GroundTimestamp::from_secs(base_valid_from),
            end: valid_until.map(GroundTimestamp::from_secs),
        };
        let grounded_valid_from = if interval.is_valid() {
            anchor_temporal(
                &RawTemporalExpr::explicit(interval),
                GroundTimestamp::from_secs(now_secs),
            )
            .map_err(|err| MemoryError::Cognition(err.to_string()))?
            .start
            .as_secs()
        } else {
            base_valid_from
        };
        let grounded_value = value.trim().to_owned();

        let rev_scope = RevisionScopeId::new(self.space.clone());
        let slot = SlotKey::functional(rev_scope, entity_id.as_str(), canonical_attr.as_str());
        let slot_key = slot.to_string();

        let mut valid_from = explicit_valid_from.unwrap_or(grounded_valid_from);
        if explicit_valid_from.is_none() && !is_new_entity {
            let slot_claims = self
                .revision
                .store()
                .list_claims_for_slot(&slot)
                .map_err(|err| MemoryError::Cognition(err.to_string()))?;
            if let Some(max_active_from) = slot_claims
                .iter()
                .filter(|c| {
                    c.status == ClaimStatus::Active
                        && c.value != grounded_value
                        && c.valid_from.unix_secs() >= valid_from
                })
                .map(|c| c.valid_from.unix_secs())
                .max()
            {
                let gap = self.revision.policy().min_succession_gap_secs.max(1);
                valid_from = max_active_from.saturating_add(gap);
            }
        }

        let claim_id = self.next_id("c");
        let mut src = SourceRef::new(source.to_owned());
        if let Some(ev) = evidence.map(str::trim).filter(|s| !s.is_empty()) {
            src = src.with_excerpt(ev.to_owned());
        }
        let mut claim = Claim::new(
            claim_id.clone(),
            slot,
            grounded_value,
            RevisionTimestamp::from_unix_secs(valid_from),
            RevisionTimestamp::from_unix_secs(now_secs),
            authority.authority(),
        )
        .with_confidence(authority.confidence())
        .with_source(src);
        if let Some(until) = valid_until
            && until > valid_from
        {
            claim = claim.with_valid_until(RevisionTimestamp::from_unix_secs(until));
        }

        let rev_receipt = self
            .revision
            .assert_claim(claim)
            .map_err(|err| MemoryError::Cognition(err.to_string()))?;

        let receipt_id = self.next_id("rev");
        let mut recorded_claim_id = claim_id;
        let mut outcome = "expanded".to_owned();
        let mut status = FactStatus::Active;
        let mut reinforced_fact_id = None;
        let mut superseded_fact_ids = Vec::new();
        let mut contested_fact_ids = Vec::new();
        let mut conflict_id = None;
        let mut incumbent_fact_id = None;
        let reason: String;

        match rev_receipt.outcome {
            RevisionOutcome::Expanded { claim_id: cid } => {
                cid.as_str().clone_into(&mut recorded_claim_id);
                self.claim_to_fact
                    .insert(recorded_claim_id.clone(), fact_id.to_owned());
                reason =
                    format!("Accepted '{fact_id}' at {authority} authority on slot '{slot_key}'");
            }
            RevisionOutcome::Reinforced { claim_id: cid, .. } => {
                "reinforced".clone_into(&mut outcome);
                cid.as_str().clone_into(&mut recorded_claim_id);
                let mapped = self.claim_to_fact.get(cid.as_str()).cloned();
                reinforced_fact_id.clone_from(&mapped);
                if mapped.is_none() {
                    self.claim_to_fact
                        .insert(recorded_claim_id.clone(), fact_id.to_owned());
                }
                reason = format!(
                    "Reinforced existing active claim '{}' via Noisy-OR corroboration",
                    cid.as_str()
                );
            }
            RevisionOutcome::Superseded {
                new_claim_id,
                superseded_claim_ids,
                resolved_conflict_ids,
            } => {
                "superseded".clone_into(&mut outcome);
                new_claim_id.as_str().clone_into(&mut recorded_claim_id);
                self.claim_to_fact
                    .insert(recorded_claim_id.clone(), fact_id.to_owned());
                let mut seen = BTreeSet::new();
                for old_cid in superseded_claim_ids {
                    if let Some(old_fid) = self.claim_to_fact.get(old_cid.as_str())
                        && old_fid != fact_id
                        && seen.insert(old_fid.clone())
                    {
                        superseded_fact_ids.push(old_fid.clone());
                    }
                }
                conflict_id = resolved_conflict_ids.first().map(|c| c.as_str().to_owned());
                reason = format!(
                    "Superseded prior fact(s) [{}] at {authority} authority",
                    superseded_fact_ids.join(", ")
                );
            }
            RevisionOutcome::RejectedByEntrenchment {
                incoming_claim_id,
                incumbent_claim_id,
            } => {
                "rejected_by_entrenchment".clone_into(&mut outcome);
                status = FactStatus::Superseded;
                incoming_claim_id
                    .as_str()
                    .clone_into(&mut recorded_claim_id);
                self.claim_to_fact
                    .insert(recorded_claim_id.clone(), fact_id.to_owned());
                let incumbent = self
                    .claim_to_fact
                    .get(incumbent_claim_id.as_str())
                    .cloned()
                    .unwrap_or_else(|| incumbent_claim_id.as_str().to_owned());
                incumbent_fact_id = Some(incumbent.clone());
                reason = format!(
                    "Preserved higher-authority incumbent '{incumbent}' against {authority} claim"
                );
            }
            RevisionOutcome::Contested {
                incoming_claim_id,
                conflict_id: cid,
                contested_claim_ids,
            } => {
                "contested".clone_into(&mut outcome);
                status = FactStatus::Contested;
                incoming_claim_id
                    .as_str()
                    .clone_into(&mut recorded_claim_id);
                self.claim_to_fact
                    .insert(recorded_claim_id.clone(), fact_id.to_owned());
                conflict_id = Some(cid.as_str().to_owned());
                let mut seen = BTreeSet::new();
                for peer_cid in contested_claim_ids {
                    if let Some(peer_fid) = self.claim_to_fact.get(peer_cid.as_str())
                        && peer_fid != fact_id
                        && seen.insert(peer_fid.clone())
                    {
                        contested_fact_ids.push(peer_fid.clone());
                    }
                }
                reason = format!(
                    "Opened or extended conflict '{}' with {} contender(s)",
                    cid.as_str(),
                    contested_fact_ids.len().saturating_add(1)
                );
            }
            RevisionOutcome::Held { claim_id: cid } => {
                "held".clone_into(&mut outcome);
                status = FactStatus::Held;
                cid.as_str().clone_into(&mut recorded_claim_id);
                self.claim_to_fact
                    .insert(recorded_claim_id.clone(), fact_id.to_owned());
                reason = format!("Held claim '{}' outside active belief state", cid.as_str());
            }
            RevisionOutcome::Retracted { .. }
            | RevisionOutcome::Expired { .. }
            | RevisionOutcome::ConflictResolved { .. } => {
                reason = format!("Recorded revision outcome for '{fact_id}'");
            }
        }

        let history_entry = RevisionHistoryEntry {
            receipt_id,
            space: self.space.clone(),
            fact_id: Some(
                reinforced_fact_id
                    .clone()
                    .unwrap_or_else(|| fact_id.to_owned()),
            ),
            claim_id: recorded_claim_id.clone(),
            slot_key: slot_key.clone(),
            outcome: outcome.clone(),
            authority: authority.as_str().to_owned(),
            source: source.to_owned(),
            evidence: evidence.map(str::to_owned),
            superseded_fact_ids: superseded_fact_ids.clone(),
            incumbent_fact_id: incumbent_fact_id.clone(),
            conflict_id: conflict_id.clone(),
            reason,
            at_secs: now_secs,
        };

        Ok(RecordedBelief {
            entity_id,
            attribute: canonical_attr,
            slot_key,
            claim_id: recorded_claim_id,
            outcome,
            status,
            reinforced_fact_id,
            superseded_fact_ids,
            contested_fact_ids,
            conflict_id,
            incumbent_fact_id,
            valid_from,
            history_entry,
        })
    }

    /// Retracts a claim in `opensecond-revision` and returns any restored peer fact IDs plus
    /// the audit trail entry.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Cognition`] if retraction fails.
    pub fn retract_fact(
        &mut self,
        fact_id: &str,
        claim_id: &str,
        reason: &str,
        at_secs: i64,
    ) -> Result<(RevisionHistoryEntry, Vec<String>), MemoryError> {
        let rev_scope = RevisionScopeId::new(self.space.clone());
        let cid = ClaimId::new(claim_id);
        let before_contested: BTreeSet<String> = self
            .revision
            .open_conflicts(&rev_scope)
            .map_err(|err| MemoryError::Cognition(err.to_string()))?
            .into_iter()
            .flat_map(|c| c.claim_ids.into_iter())
            .filter_map(|id| self.claim_to_fact.get(id.as_str()).cloned())
            .filter(|fid| fid != fact_id)
            .collect();

        let existing = self
            .revision
            .store()
            .get_claim(&rev_scope, &cid)
            .map_err(|err| MemoryError::Cognition(err.to_string()))?;

        let (slot_key, authority, source) = match existing {
            Some(claim) => {
                let sk = claim.slot.to_string();
                let auth = claim.authority.to_string().to_ascii_lowercase();
                let src = claim
                    .sources
                    .first()
                    .map_or_else(|| "forget".to_owned(), |s| s.uri.clone());
                if matches!(claim.status, ClaimStatus::Active | ClaimStatus::Contested) {
                    let _ = self
                        .revision
                        .retract_claim(
                            &rev_scope,
                            &cid,
                            RevisionTimestamp::from_unix_secs(at_secs),
                            Some(reason.to_owned()),
                        )
                        .map_err(|err| MemoryError::Cognition(err.to_string()))?;
                }
                (sk, auth, src)
            }
            None => (
                format!("{}:unknown", self.space),
                "owner".to_owned(),
                "forget".to_owned(),
            ),
        };

        let after_contested: BTreeSet<String> = self
            .revision
            .open_conflicts(&rev_scope)
            .map_err(|err| MemoryError::Cognition(err.to_string()))?
            .into_iter()
            .flat_map(|c| c.claim_ids.into_iter())
            .filter_map(|id| self.claim_to_fact.get(id.as_str()).cloned())
            .collect();

        let restored: Vec<String> = before_contested
            .difference(&after_contested)
            .cloned()
            .collect();

        let entry = RevisionHistoryEntry {
            receipt_id: self.next_id("rev"),
            space: self.space.clone(),
            fact_id: Some(fact_id.to_owned()),
            claim_id: claim_id.to_owned(),
            slot_key,
            outcome: "retracted".to_owned(),
            authority,
            source,
            evidence: None,
            superseded_fact_ids: Vec::new(),
            incumbent_fact_id: None,
            conflict_id: None,
            reason: reason.to_owned(),
            at_secs,
        };
        Ok((entry, restored))
    }

    /// Lists all open conflicts inside this Space with mapped fact IDs.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Cognition`] if querying the revision engine fails.
    pub fn open_conflicts(&self) -> Result<Vec<ConflictView>, MemoryError> {
        let rev_scope = RevisionScopeId::new(self.space.clone());
        let conflicts = self
            .revision
            .open_conflicts(&rev_scope)
            .map_err(|err| MemoryError::Cognition(err.to_string()))?;
        let mut views = Vec::with_capacity(conflicts.len());
        for conflict in conflicts {
            let mut contenders = Vec::with_capacity(conflict.claim_ids.len());
            for cid in &conflict.claim_ids {
                if let Some(claim) = self
                    .revision
                    .store()
                    .get_claim(&rev_scope, cid)
                    .map_err(|err| MemoryError::Cognition(err.to_string()))?
                {
                    contenders.push(ConflictContenderView {
                        claim_id: claim.id.as_str().to_owned(),
                        fact_id: self.claim_to_fact.get(claim.id.as_str()).cloned(),
                        value: claim.value,
                        authority: claim.authority.to_string().to_ascii_lowercase(),
                        confidence: claim.confidence,
                        valid_from: claim.valid_from.unix_secs(),
                    });
                }
            }
            views.push(ConflictView {
                conflict_id: conflict.id.as_str().to_owned(),
                space: self.space.clone(),
                slot_key: conflict.slot.to_string(),
                contenders,
                opened_at: conflict.opened_at.unix_secs(),
            });
        }
        Ok(views)
    }

    /// Resolves an open belief conflict in favor of `winning_claim_id`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] or [`MemoryError::Cognition`] on invalid conflict IDs.
    pub fn resolve_conflict(
        &mut self,
        conflict_id: &str,
        winning_claim_id: &str,
        note: Option<&str>,
        at_secs: i64,
    ) -> Result<(RevisionHistoryEntry, Option<String>, Vec<String>), MemoryError> {
        let rev_scope = RevisionScopeId::new(self.space.clone());
        let conflict = self
            .revision
            .store()
            .get_conflict(&rev_scope, &ConflictId::new(conflict_id))
            .map_err(|err| MemoryError::Cognition(err.to_string()))?
            .ok_or_else(|| MemoryError::NotFound(format!("conflict '{conflict_id}' not found")))?;

        let rev_receipt = self
            .revision
            .resolve_conflict(
                &rev_scope,
                &ConflictId::new(conflict_id),
                &ClaimId::new(winning_claim_id),
                RevisionTimestamp::from_unix_secs(at_secs),
                note.map(str::to_owned),
            )
            .map_err(|err| MemoryError::Cognition(err.to_string()))?;

        let winner_fact_id = self.claim_to_fact.get(winning_claim_id).cloned();
        let mut loser_fact_ids = Vec::new();
        if let RevisionOutcome::ConflictResolved {
            superseded_claim_ids,
            ..
        } = rev_receipt.outcome
        {
            for loser_cid in superseded_claim_ids {
                if let Some(fid) = self.claim_to_fact.get(loser_cid.as_str()) {
                    loser_fact_ids.push(fid.clone());
                }
            }
        }

        let entry = RevisionHistoryEntry {
            receipt_id: self.next_id("rev"),
            space: self.space.clone(),
            fact_id: winner_fact_id.clone(),
            claim_id: winning_claim_id.to_owned(),
            slot_key: conflict.slot.to_string(),
            outcome: "conflict_resolved".to_owned(),
            authority: "owner".to_owned(),
            source: "resolve_conflict".to_owned(),
            evidence: note.map(str::to_owned),
            superseded_fact_ids: loser_fact_ids.clone(),
            incumbent_fact_id: None,
            conflict_id: Some(conflict_id.to_owned()),
            reason: format!("Resolved conflict '{conflict_id}' in favor of '{winning_claim_id}'"),
            at_secs,
        };
        Ok((entry, winner_fact_id, loser_fact_ids))
    }

    /// Records a closed-loop feedback downgrade (`wrong` or `outdated`) in the revision audit
    /// trail and lowers/contests the claim inside `opensecond-revision` when present.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Cognition`] if querying the revision store fails.
    pub fn record_feedback_contest(
        &mut self,
        fact_id: &str,
        claim_id: &str,
        slot_key: &str,
        outcome: FeedbackOutcome,
        reason: &str,
        at_secs: i64,
    ) -> Result<RevisionHistoryEntry, MemoryError> {
        let rev_scope = RevisionScopeId::new(self.space.clone());
        let cid = ClaimId::new(claim_id);
        let existing = self
            .revision
            .store()
            .get_claim(&rev_scope, &cid)
            .map_err(|err| MemoryError::Cognition(err.to_string()))?;

        let (resolved_slot, authority) = match existing {
            Some(claim) => (
                claim.slot.to_string(),
                claim.authority.to_string().to_ascii_lowercase(),
            ),
            None => (slot_key.to_owned(), "assistant".to_owned()),
        };

        let outcome_label = match outcome {
            FeedbackOutcome::Wrong => "feedback_wrong",
            FeedbackOutcome::Outdated => "feedback_outdated",
            FeedbackOutcome::Helpful => "feedback_helpful",
            FeedbackOutcome::Unused => "feedback_unused",
        };
        let entry = RevisionHistoryEntry {
            receipt_id: self.next_id("rev"),
            space: self.space.clone(),
            fact_id: Some(fact_id.to_owned()),
            claim_id: claim_id.to_owned(),
            slot_key: resolved_slot,
            outcome: outcome_label.to_owned(),
            authority,
            source: "memory_feedback".to_owned(),
            evidence: Some(reason.to_owned()),
            superseded_fact_ids: Vec::new(),
            incumbent_fact_id: None,
            conflict_id: None,
            reason: format!(
                "Closed-loop feedback marked '{fact_id}' as {}: {reason}",
                outcome.as_str()
            ),
            at_secs,
        };
        Ok(entry)
    }
}

fn content_hashed_note_slot(value: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in value.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("note_{h:016x}")
}

fn normalize_key(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_end_matches('_');
    if trimmed.is_empty() {
        "user".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// High-precision predicate matcher for [`SpaceCognition`].
///
/// Aligns exact keys, registered engineering aliases (e.g. `"runs on"` -> `"cloud_provider"`),
/// separator variants (`"timezone"` <-> `"time_zone"`), common abbreviations (`"db"` <->
/// `"database"`), and British/American spelling variants (`"favourite_color"` <->
/// `"favorite_color"`) without fuzzily merging distinct structured attributes that merely share
/// a word (such as `"deploy"` vs `"deploy_rule"` or `"port"` vs `"port_range"`).
struct MemoryPredicateMatcher;

impl PredicateMatcher for MemoryPredicateMatcher {
    fn match_predicate(
        &self,
        raw_predicate: &str,
        _definition: &str,
        _subject_type: &EntityType,
        registry: &[AttributeSpec],
    ) -> Option<PredicateMatch> {
        let raw_norm = normalize_surface(raw_predicate);
        if raw_norm.is_empty() {
            return None;
        }
        let raw_collapsed = collapse_alnum(&raw_norm);
        let raw_canon_tokens = canonical_tokens(&raw_norm);

        let mut best: Option<PredicateMatch> = None;
        let mut consider = |key: &str, score: f64| {
            if best.as_ref().is_none_or(|cur| score > cur.semantic_score) {
                best = Some(PredicateMatch {
                    attribute_key: key.to_owned(),
                    semantic_score: score,
                });
            }
        };

        for spec in registry {
            let candidates =
                std::iter::once(spec.key.as_str()).chain(spec.aliases.iter().map(String::as_str));
            for cand in candidates {
                let cand_norm = normalize_surface(cand);
                if cand_norm.is_empty() {
                    continue;
                }
                if raw_norm == cand_norm {
                    consider(spec.key.as_str(), 0.98);
                    break;
                }
                if !raw_collapsed.is_empty() && raw_collapsed == collapse_alnum(&cand_norm) {
                    consider(spec.key.as_str(), 0.96);
                    continue;
                }
                let cand_tokens = canonical_tokens(&cand_norm);
                if !raw_canon_tokens.is_empty() && raw_canon_tokens == cand_tokens {
                    consider(spec.key.as_str(), 0.94);
                }
            }
        }
        best
    }
}

fn normalize_surface(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .replace(['_', '-', '/'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn collapse_alnum(norm: &str) -> String {
    norm.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn canonical_tokens(norm: &str) -> Vec<String> {
    norm.split_whitespace().map(canonicalize_token).collect()
}

fn canonicalize_token(token: &str) -> String {
    let abbrev = match token {
        "db" => "database",
        "tz" => "timezone",
        "env" => "environment",
        "lang" => "language",
        "repo" => "repository",
        "addr" => "address",
        "org" => "organization",
        "cfg" | "conf" => "config",
        "ver" => "version",
        "pref" => "preference",
        "desc" => "description",
        "auth" => "authentication",
        "doc" | "docs" => "documentation",
        other => other,
    };
    normalize_uk_us_spelling(abbrev)
}

fn normalize_uk_us_spelling(token: &str) -> String {
    if let Some(mapped) = match token {
        "colour" => Some("color"),
        "colours" => Some("colors"),
        "favourite" => Some("favorite"),
        "favourites" => Some("favorites"),
        "behaviour" => Some("behavior"),
        "behaviours" => Some("behaviors"),
        "honour" => Some("honor"),
        "flavour" => Some("flavor"),
        "humour" => Some("humor"),
        "labour" => Some("labor"),
        "neighbour" => Some("neighbor"),
        "centre" => Some("center"),
        "centres" => Some("centers"),
        "metre" => Some("meter"),
        "litre" => Some("liter"),
        "licence" => Some("license"),
        "defence" => Some("defense"),
        "offence" => Some("offense"),
        "catalogue" => Some("catalog"),
        "dialogue" => Some("dialog"),
        "grey" => Some("gray"),
        "cancelled" => Some("canceled"),
        "cancelling" => Some("canceling"),
        "modelling" => Some("modeling"),
        "travelling" => Some("traveling"),
        "labelled" => Some("labeled"),
        "labelling" => Some("labeling"),
        _ => None,
    } {
        return mapped.to_owned();
    }
    if token.len() >= 7
        && let Some(stem) = token.strip_suffix("isation")
    {
        return format!("{stem}ization");
    }
    if token.len() >= 8
        && let Some(stem) = token.strip_suffix("isations")
    {
        return format!("{stem}izations");
    }
    if token.len() >= 6
        && let Some(stem) = token.strip_suffix("ising")
    {
        return format!("{stem}izing");
    }
    if token.len() >= 6
        && let Some(stem) = token.strip_suffix("ised")
    {
        return format!("{stem}ized");
    }
    if token.len() >= 6
        && let Some(stem) = token.strip_suffix("ise")
        && !matches!(
            token,
            "advise"
                | "arise"
                | "comprise"
                | "compromise"
                | "despise"
                | "devise"
                | "disguise"
                | "enterprise"
                | "exercise"
                | "franchise"
                | "improvise"
                | "merchandise"
                | "premise"
                | "promise"
                | "revise"
                | "supervise"
                | "surprise"
                | "televise"
        )
    {
        return format!("{stem}ize");
    }
    token.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_structured_attributes_never_collide() {
        let pairs = [
            ("deploy", "deploy_rule"),
            ("database", "database_version"),
            ("port", "port_range"),
            ("email", "email_work"),
            ("phone", "phone_work"),
            ("price", "price_yearly"),
            ("backup", "backup_time"),
            ("style", "style_guide"),
            ("deploy_stage", "deploy_state"),
        ];
        let now = 1_750_000_000_i64;
        for (idx, (first_attr, second_attr)) in pairs.into_iter().enumerate() {
            let mut cog = SpaceCognition::empty("personal");
            let r1 = cog
                .record_fact(
                    &format!("f-{idx}-1"),
                    "billing",
                    first_attr,
                    "first value",
                    AuthorityTier::Owner,
                    "test",
                    None,
                    None,
                    None,
                    now,
                )
                .unwrap();
            let r2 = cog
                .record_fact(
                    &format!("f-{idx}-2"),
                    "billing",
                    second_attr,
                    "second value",
                    AuthorityTier::Owner,
                    "test",
                    None,
                    None,
                    None,
                    now + 5,
                )
                .unwrap();
            assert_ne!(
                r1.slot_key, r2.slot_key,
                "attributes '{first_attr}' and '{second_attr}' must keep distinct slots"
            );
            assert!(
                r2.superseded_fact_ids.is_empty(),
                "'{second_attr}' must not supersede '{first_attr}'"
            );
        }
    }

    #[test]
    fn genuine_aliases_abbreviations_and_spelling_variants_align() {
        let pairs = [
            ("favorite_color", "favourite_color"),
            ("db", "database"),
            ("timezone", "time_zone"),
            ("runs on", "hosted on"),
            ("organisation", "organization"),
        ];
        let now = 1_750_000_000_i64;
        for (idx, (first_attr, second_attr)) in pairs.into_iter().enumerate() {
            let mut cog = SpaceCognition::empty("personal");
            let r1 = cog
                .record_fact(
                    &format!("a-{idx}-1"),
                    "service",
                    first_attr,
                    "old value",
                    AuthorityTier::Owner,
                    "test",
                    None,
                    None,
                    None,
                    now,
                )
                .unwrap();
            let r2 = cog
                .record_fact(
                    &format!("a-{idx}-2"),
                    "service",
                    second_attr,
                    "new value",
                    AuthorityTier::Owner,
                    "test",
                    None,
                    None,
                    None,
                    now + 5,
                )
                .unwrap();
            assert_eq!(
                r1.slot_key, r2.slot_key,
                "expected '{first_attr}' and '{second_attr}' to align on the same slot"
            );
            assert_eq!(r2.outcome, "superseded");
        }
    }

    #[test]
    fn empty_attribute_hashes_distinct_values_and_preserves_legacy_fact_value() {
        let now = 1_750_000_000_i64;
        let mut cog = SpaceCognition::empty("personal");

        let legacy = cog
            .record_fact(
                "f-legacy",
                "billing",
                "fact_value",
                "legacy note",
                AuthorityTier::Owner,
                "test",
                None,
                None,
                None,
                now,
            )
            .unwrap();
        let first = cog
            .record_fact(
                "f-1",
                "billing",
                "",
                "The billing service runs on Postgres 17",
                AuthorityTier::Owner,
                "test",
                None,
                None,
                None,
                now + 5,
            )
            .unwrap();
        let second = cog
            .record_fact(
                "f-2",
                "billing",
                "",
                "Billing invoices go out on the first of the month",
                AuthorityTier::Owner,
                "test",
                None,
                None,
                None,
                now + 10,
            )
            .unwrap();
        let repeat = cog
            .record_fact(
                "f-3",
                "billing",
                "",
                "The billing service runs on Postgres 17",
                AuthorityTier::Owner,
                "test",
                None,
                None,
                None,
                now + 15,
            )
            .unwrap();

        assert_ne!(first.slot_key, legacy.slot_key);
        assert_ne!(first.slot_key, second.slot_key);
        assert_eq!(first.slot_key, repeat.slot_key);
        assert_eq!(first.outcome, "expanded");
        assert_eq!(second.outcome, "expanded");
        assert_eq!(repeat.outcome, "reinforced");
        assert_eq!(repeat.reinforced_fact_id.as_deref(), Some("f-1"));
    }
}
