//! Grounding provenance (`opensecond-ground`) and bi-temporal AGM belief revision
//! (`opensecond-revision`) persisted per Space.

use std::collections::{BTreeMap, BTreeSet};

use opensecond_ground::{
    AttributeSpec, Cardinality as GroundCardinality, EntityType, ExternalKey, GroundEngine,
    InMemoryGroundStore, IngestBatch, Mention, Polarity, RawClaim, RawTemporalExpr,
    ScopeId as GroundScopeId, TimeInterval, Timestamp as GroundTimestamp,
};
use opensecond_revision::{
    Claim, ClaimId, ClaimStatus, ConflictId, InMemoryRevisionStore, RevisionEngine,
    RevisionOutcome, RevisionStore as _, ScopeId as RevisionScopeId, SlotKey, SourceRef,
    Timestamp as RevisionTimestamp,
};
use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::types::{
    AuthorityTier, ConflictContenderView, ConflictView, FactStatus, RevisionHistoryEntry,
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

/// Per-Space wrapper synchronizing `GroundEngine` and `RevisionEngine`.
#[derive(Debug)]
pub struct SpaceCognition {
    space: String,
    ground: GroundEngine<InMemoryGroundStore>,
    revision: RevisionEngine<InMemoryRevisionStore>,
    claim_to_fact: BTreeMap<String, String>,
    seq: u64,
}

impl SpaceCognition {
    /// Creates an empty cognition engine for `space`.
    pub fn empty(space: impl Into<String>) -> Self {
        Self {
            space: space.into(),
            ground: GroundEngine::with_defaults(InMemoryGroundStore::new()),
            revision: RevisionEngine::with_defaults(InMemoryRevisionStore::new()),
            claim_to_fact: BTreeMap::new(),
            seq: 0,
        }
    }

    /// Reconstructs a [`SpaceCognition`] from a persisted [`SpaceCognitionSnapshot`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if snapshot JSON cannot be decoded.
    pub fn from_snapshot(
        space: impl Into<String>,
        snap: &SpaceCognitionSnapshot,
    ) -> Result<Self, MemoryError> {
        let ground_store: InMemoryGroundStore = serde_json::from_str(&snap.ground_json)?;
        let revision_store: InMemoryRevisionStore = serde_json::from_str(&snap.revision_json)?;
        let claim_to_fact: BTreeMap<String, String> =
            serde_json::from_str(&snap.claim_to_fact_json)?;
        Ok(Self {
            space: space.into(),
            ground: GroundEngine::with_defaults(ground_store),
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
        Ok(SpaceCognitionSnapshot {
            ground_json: serde_json::to_string(self.ground.store())?,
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
        let effective_attr = if attr_input.is_empty() {
            "fact_value"
        } else {
            attr_input
        };

        let mention_id = self.next_id("m");
        let raw_claim_id = self.next_id("r");
        let source_ref = format!("{source} (fact:{fact_id})");

        let mut mention = Mention::new(
            mention_id.clone(),
            g_scope.clone(),
            subject.trim(),
            EntityType::Unknown,
            GroundTimestamp::from_secs(now_secs),
        )
        .with_external_key(ExternalKey::exclusive("memory_subject", norm_subject))
        .with_source_ref(source_ref.clone());
        if let Some(ev) = evidence.filter(|s| !s.trim().is_empty()) {
            mention = mention.with_neighbor("evidence", ev.trim());
        }

        let mut raw_claim = RawClaim::new(
            raw_claim_id,
            g_scope.clone(),
            mention_id,
            effective_attr,
            value.trim(),
            GroundTimestamp::from_secs(now_secs),
        )
        .with_polarity(Polarity::Assert)
        .with_authority(authority.as_str(), authority.confidence())
        .with_source_ref(source_ref.clone());

        let base_valid_from = explicit_valid_from.unwrap_or(now_secs);
        let interval = TimeInterval {
            start: GroundTimestamp::from_secs(base_valid_from),
            end: valid_until.map(GroundTimestamp::from_secs),
        };
        if interval.is_valid() {
            raw_claim = raw_claim.with_temporal(RawTemporalExpr::explicit(interval));
        }

        // First attempt grounding directly so built-in engineering predicate aliases resolve
        // naturally (e.g. "runs on" / "migrated off" -> "cloud_provider"). If the predicate is
        // unknown, register it as a functional attribute and re-ingest.
        let batch = IngestBatch::new(g_scope.clone(), vec![mention], vec![raw_claim]);
        let receipt = if let Ok(ok) = self.ground.ingest(batch.clone()) {
            ok
        } else {
            let fallback_attr = normalize_attr(effective_attr);
            let _ = self.ground.register_attribute(
                &g_scope,
                AttributeSpec::new(
                    fallback_attr,
                    "Custom user memory attribute",
                    GroundCardinality::Functional,
                ),
            );
            self.ground
                .ingest(batch)
                .map_err(|err| MemoryError::Cognition(err.to_string()))?
        };

        let Some(grounded) = receipt.grounded_claims.into_iter().next() else {
            return Err(MemoryError::Cognition(
                "grounding emitted no grounded claim".to_owned(),
            ));
        };

        let rev_scope = RevisionScopeId::new(self.space.clone());
        let slot = SlotKey::functional(
            rev_scope,
            grounded.slot.entity.as_str(),
            grounded.slot.attribute.as_str(),
        );
        let slot_key = slot.to_string();

        let mut valid_from = explicit_valid_from.unwrap_or_else(|| grounded.valid_from.as_secs());
        if explicit_valid_from.is_none() {
            let slot_claims = self
                .revision
                .store()
                .list_claims_for_slot(&slot)
                .map_err(|err| MemoryError::Cognition(err.to_string()))?;
            if let Some(max_active_from) = slot_claims
                .iter()
                .filter(|c| {
                    c.status == ClaimStatus::Active
                        && c.value != grounded.value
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
            grounded.value.clone(),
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
            entity_id: grounded.slot.entity.as_str().to_owned(),
            attribute: grounded.slot.attribute.as_str().to_owned(),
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
}

fn normalize_key(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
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

fn normalize_attr(raw: &str) -> String {
    let key = normalize_key(raw);
    if key == "user" && raw.trim().is_empty() {
        "fact_value".to_owned()
    } else {
        key
    }
}
