//! Space-isolated Hierarchical Memory Consolidation (`L0 -> L1 -> L2`) and Zero-Loss
//! Additive [`ConsolidationSubsystem`].
//!
//! Powered by OpenSecond's local cognitive memory model ([`crate::HttpMemoryModel`])
//! for multilingual (`EN` + `AR` + `Code`) epistemic extraction (`[OBSERVE]`) and sleep-time
//! Living Observational Card synthesis (`[REFLECT]`), with a lightweight, zero-word-list
//! deterministic fallback when offline:
//!
//! - **Level 0 (Verbatim):** Unmodified facts & conversation turns in SQLite/Postgres.
//! - **Level 1 ([`EpisodeCard`]):** Per-session grounded summaries with epistemically-tagged
//!   items (`user_fact`, `user_goal`, `user_rule`, `state_update`, `contradiction`,
//!   `assistant_unconfirmed`), every item linked back to its exact L0 `source_fact_id`.
//! - **Level 2 ([`LivingRollup`]):** Incrementally compiled Space-scoped rollups across four kinds:
//!   - [`RollupKind::CategoryInventory`]: deduplicated open-vocabulary category inventories.
//!   - [`RollupKind::TopicArc`]: chronological progression & Living Observational Memory Card.
//!   - [`RollupKind::EntityTimeline`]: oldest-to-newest timeline for recurring subjects/tags.
//!   - [`RollupKind::ContradictionLog`]: paired unresolved contradiction / denial entries.
//!
//! Strictly enforces Space isolation and immediate cascading `on_forget` / supersession scrubbing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::memory_model::{HttpMemoryModel, MemoryModelConfig};
use opensecond_memory_sdk::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::IngestStage;
use opensecond_memory_sdk::traits::Retriever;
use opensecond_memory_sdk::types::{
    EpisodeCard, EpisodeItem, FactRecord, FactStatus, LivingRollup, RollupKind,
};

/// Output produced by consolidating one Space's Level-0 active facts into L1 + L2 structures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationOutput {
    /// Grounded Level-1 per-session episode cards ordered chronologically.
    pub episode_cards: Vec<EpisodeCard>,
    /// Grounded Level-2 living rollups compiled from `episode_cards`.
    pub living_rollups: Vec<LivingRollup>,
}

/// Lightweight, language-agnostic deterministic offline consolidation (`L0 -> L1 -> L2`)
/// used when no local cognitive memory model server is configured.
///
/// Uses zero hardcoded English domain word lists: groups active facts by session/source,
/// records chronological excerpts, tags, and open-vocabulary categories directly from fact
/// metadata, and compiles L2 rollups with full L0 `source_fact_id` provenance.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn consolidate_facts_deterministic(
    space: &str,
    facts: &[FactRecord],
    now_secs: i64,
) -> ConsolidationOutput {
    let mut active: Vec<&FactRecord> = facts
        .iter()
        .filter(|f| {
            f.space == space && matches!(f.status, FactStatus::Active | FactStatus::Contested)
        })
        .collect();
    if active.is_empty() {
        return ConsolidationOutput::default();
    }
    active.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.updated_at.cmp(&b.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Group chronologically by session/source key (preserving order of first appearance).
    let mut grouped: Vec<(String, Vec<(usize, &FactRecord)>)> = Vec::new();
    let mut index_by_session: BTreeMap<String, usize> = BTreeMap::new();
    for (seq, fact) in active.iter().enumerate() {
        let sess = derive_session_key(fact, seq);
        if let Some(&pos) = index_by_session.get(&sess) {
            grouped[pos].1.push((seq, *fact));
        } else {
            let pos = grouped.len();
            index_by_session.insert(sess.clone(), pos);
            grouped.push((sess, vec![(seq, *fact)]));
        }
    }

    let mut episode_cards = Vec::with_capacity(grouped.len());
    for (ep_idx, (session_id, entries)) in grouped.into_iter().enumerate() {
        let seq_start = entries.first().map_or(0_u64, |(s, _)| *s as u64);
        let seq_end = entries.last().map_or(seq_start, |(s, _)| *s as u64);
        let occurred_at = entries
            .first()
            .map(|(_, f)| {
                format_ts_date(if f.valid_from > 0 {
                    f.valid_from
                } else {
                    f.created_at
                })
            })
            .unwrap_or_default();
        let title = entries
            .first()
            .map(|(_, f)| compact_excerpt(&f.title, 96))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("Episode {}", ep_idx + 1));

        let mut summary_lines: Vec<String> = Vec::new();
        let mut entities: BTreeSet<String> = BTreeSet::new();
        let mut categories: BTreeSet<String> = BTreeSet::new();
        let mut items: Vec<EpisodeItem> = Vec::new();
        let mut denials: Vec<(String, String)> = Vec::new();
        let mut source_fact_ids: Vec<String> = Vec::new();

        for (_, fact) in &entries {
            source_fact_ids.push(fact.id.clone());
            let subj = fact.subject.trim();
            if subj.chars().count() >= 2 && !subj.eq_ignore_ascii_case("user") {
                entities.insert(subj.to_owned());
            }
            for tag in &fact.tags {
                let t = tag.trim();
                if t.chars().count() >= 2 {
                    entities.insert(t.to_owned());
                }
            }
            let cat = normalize_key(&fact.category);
            if !cat.is_empty() {
                categories.insert(cat.clone());
            }

            let excerpt = compact_excerpt(
                if fact.value.trim().is_empty() {
                    &fact.title
                } else {
                    &fact.value
                },
                180,
            );
            if !excerpt.is_empty() && summary_lines.len() < 3 {
                summary_lines.push(excerpt.clone());
            }
            if fact.status == FactStatus::Contested && !excerpt.is_empty() {
                denials.push((fact.id.clone(), format!("[CONTESTED] {excerpt}")));
            }
            if !cat.is_empty() && !excerpt.is_empty() {
                items.push(EpisodeItem {
                    category: cat,
                    item: compact_excerpt(&fact.title, 80),
                    action: "recorded".to_owned(),
                    date: format_ts_date(if fact.valid_from > 0 {
                        fact.valid_from
                    } else {
                        fact.created_at
                    }),
                    detail: excerpt,
                    source_fact_id: fact.id.clone(),
                });
            }
        }

        episode_cards.push(EpisodeCard {
            id: format!("ep-{space}-{:04}", ep_idx + 1),
            space: space.to_owned(),
            session_id,
            seq_start,
            seq_end,
            occurred_at,
            title,
            summary_md: compact_excerpt(&summary_lines.join(" | "), 320),
            entities: entities.into_iter().take(16).collect(),
            categories: categories.into_iter().collect(),
            items,
            denials,
            source_fact_ids,
            updated_at: now_secs,
        });
    }

    let living_rollups = compile_rollups_from_episodes(space, &episode_cards, now_secs);
    ConsolidationOutput {
        episode_cards,
        living_rollups,
    }
}

/// Compiles Level-2 [`LivingRollup`]s (`CategoryInventory`, `TopicArc`, `EntityTimeline`,
/// `ContradictionLog`) deterministically from grounded Level-1 [`EpisodeCard`]s.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn compile_rollups_from_episodes(
    space: &str,
    episode_cards: &[EpisodeCard],
    now_secs: i64,
) -> Vec<LivingRollup> {
    if episode_cards.is_empty() {
        return Vec::new();
    }
    let mut rollups: Vec<LivingRollup> = Vec::new();

    // 1. Open-vocabulary CategoryInventory rollups (from model epistemic kinds or fact categories).
    let mut by_cat: BTreeMap<String, Vec<(&EpisodeCard, &EpisodeItem)>> = BTreeMap::new();
    for card in episode_cards {
        for it in &card.items {
            let key = normalize_key(&it.category);
            if !key.is_empty() {
                by_cat.entry(key).or_default().push((card, it));
            }
        }
    }
    for (cat_key, entries) in by_cat {
        let mut body = String::new();
        let mut fids: BTreeSet<String> = BTreeSet::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut count = 0_usize;
        for (card, it) in &entries {
            let dedup = format!("{}|{}", it.item.to_lowercase(), it.detail.to_lowercase());
            if !seen.insert(dedup) {
                continue;
            }
            fids.insert(it.source_fact_id.clone());
            let date_part = if it.date.is_empty() {
                card.occurred_at.as_str()
            } else {
                it.date.as_str()
            };
            let _ = writeln!(
                body,
                "- [{} | {}] {}",
                card.session_id, date_part, it.detail
            );
            count += 1;
            if count >= 40 {
                break;
            }
        }
        if count > 0 {
            rollups.push(LivingRollup {
                space: space.to_owned(),
                kind: RollupKind::CategoryInventory,
                rollup_key: cat_key.clone(),
                title: format_title(&cat_key),
                body_md: body.trim_end().to_owned(),
                item_count: count,
                source_fact_ids: fids.into_iter().collect(),
                version: 1,
                updated_at: now_secs,
            });
        }
    }

    // 2. Chronological TopicArc rollup spanning every episode card.
    {
        let mut body = String::new();
        let mut fids: BTreeSet<String> = BTreeSet::new();
        for card in episode_cards {
            for fid in &card.source_fact_ids {
                fids.insert(fid.clone());
            }
            let _ = writeln!(
                body,
                "- [{} | {}] {}",
                card.session_id,
                card.occurred_at,
                compact_excerpt(&card.summary_md, 200)
            );
        }
        rollups.push(LivingRollup {
            space: space.to_owned(),
            kind: RollupKind::TopicArc,
            rollup_key: "chronological_arc".to_owned(),
            title: "Chronological Topic Arc".to_owned(),
            body_md: body.trim_end().to_owned(),
            item_count: episode_cards.len(),
            source_fact_ids: fids.into_iter().collect(),
            version: 1,
            updated_at: now_secs,
        });
    }

    // 3. EntityTimeline rollups for recurring entities (appearing in >= 2 episodes).
    let mut by_entity: BTreeMap<String, Vec<&EpisodeCard>> = BTreeMap::new();
    for card in episode_cards {
        for ent in &card.entities {
            let key = normalize_key(ent);
            if key.chars().count() >= 2 {
                by_entity.entry(key).or_default().push(card);
            }
        }
    }
    for (ent_key, cards) in by_entity {
        if cards.len() < 2 {
            continue;
        }
        let mut body = String::new();
        let mut fids: BTreeSet<String> = BTreeSet::new();
        for card in &cards {
            for fid in &card.source_fact_ids {
                fids.insert(fid.clone());
            }
            let _ = writeln!(
                body,
                "- [{} | {}] {}",
                card.session_id,
                card.occurred_at,
                compact_excerpt(&card.summary_md, 180)
            );
        }
        rollups.push(LivingRollup {
            space: space.to_owned(),
            kind: RollupKind::EntityTimeline,
            rollup_key: ent_key.clone(),
            title: format!("Timeline: {}", format_title(&ent_key)),
            body_md: body.trim_end().to_owned(),
            item_count: cards.len(),
            source_fact_ids: fids.into_iter().collect(),
            version: 1,
            updated_at: now_secs,
        });
    }

    // 4. ContradictionLog rollup from explicit model-extracted contradictions / contested facts.
    {
        let mut body = String::new();
        let mut fids: BTreeSet<String> = BTreeSet::new();
        let mut count = 0_usize;
        for card in episode_cards {
            for (fid, denial) in &card.denials {
                fids.insert(fid.clone());
                let _ = writeln!(
                    body,
                    "- [{} | {}] {}",
                    card.session_id, card.occurred_at, denial
                );
                count += 1;
            }
        }
        if count > 0 {
            rollups.push(LivingRollup {
                space: space.to_owned(),
                kind: RollupKind::ContradictionLog,
                rollup_key: "contradictions".to_owned(),
                title: "Unresolved Contradictions & Denials".to_owned(),
                body_md: body.trim_end().to_owned(),
                item_count: count,
                source_fact_ids: fids.into_iter().collect(),
                version: 1,
                updated_at: now_secs,
            });
        }
    }

    rollups
}

/// Immediately removes any references to retracted/superseded `dead_fact_ids` from a Level-1
/// [`EpisodeCard`]. Returns `None` if no grounded L0 facts remain.
#[must_use]
pub fn scrub_episode_card_for_facts(
    card: &EpisodeCard,
    dead_fact_ids: &BTreeSet<&str>,
    now_secs: i64,
) -> Option<EpisodeCard> {
    if !card
        .source_fact_ids
        .iter()
        .any(|id| dead_fact_ids.contains(id.as_str()))
    {
        return Some(card.clone());
    }
    let remaining_fids: Vec<String> = card
        .source_fact_ids
        .iter()
        .filter(|id| !dead_fact_ids.contains(id.as_str()))
        .cloned()
        .collect();
    if remaining_fids.is_empty() {
        return None;
    }
    let items: Vec<EpisodeItem> = card
        .items
        .iter()
        .filter(|it| !dead_fact_ids.contains(it.source_fact_id.as_str()))
        .cloned()
        .collect();
    let categories: Vec<String> = items
        .iter()
        .map(|it| it.category.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let denials: Vec<(String, String)> = card
        .denials
        .iter()
        .filter(|(fid, _)| !dead_fact_ids.contains(fid.as_str()))
        .cloned()
        .collect();
    Some(EpisodeCard {
        id: card.id.clone(),
        space: card.space.clone(),
        session_id: card.session_id.clone(),
        seq_start: card.seq_start,
        seq_end: card.seq_end,
        occurred_at: card.occurred_at.clone(),
        title: card.title.clone(),
        summary_md: card.summary_md.clone(),
        entities: card.entities.clone(),
        categories,
        items,
        denials,
        source_fact_ids: remaining_fids,
        updated_at: now_secs,
    })
}

/// Immediately removes references to retracted/superseded `dead_fact_ids` from a Level-2
/// [`LivingRollup`]. Returns `None` if no grounded L0 facts remain.
#[must_use]
pub fn scrub_rollup_for_facts(
    rollup: &LivingRollup,
    dead_fact_ids: &BTreeSet<&str>,
    now_secs: i64,
) -> Option<LivingRollup> {
    if !rollup
        .source_fact_ids
        .iter()
        .any(|id| dead_fact_ids.contains(id.as_str()))
    {
        return Some(rollup.clone());
    }
    let remaining_fids: Vec<String> = rollup
        .source_fact_ids
        .iter()
        .filter(|id| !dead_fact_ids.contains(id.as_str()))
        .cloned()
        .collect();
    if remaining_fids.is_empty() {
        return None;
    }
    let mut updated = rollup.clone();
    updated.source_fact_ids = remaining_fids;
    updated.version = updated.version.saturating_add(1);
    updated.updated_at = now_secs;
    Some(updated)
}

#[derive(Debug, Default)]
struct SpaceConsolidationCache {
    facts: BTreeMap<String, FactRecord>,
    episode_cards: Vec<EpisodeCard>,
    living_rollups: Vec<LivingRollup>,
    dirty: bool,
    last_ts: i64,
}

impl SpaceConsolidationCache {
    fn ensure_fresh(&mut self, space: &str) {
        if !self.dirty {
            return;
        }
        let all_facts: Vec<FactRecord> = self.facts.values().cloned().collect();
        let out = consolidate_facts_deterministic(space, &all_facts, self.last_ts);
        self.episode_cards = out.episode_cards;
        self.living_rollups = out.living_rollups;
        self.dirty = false;
    }
}

/// Space-isolated Hierarchical Consolidation subsystem (`L0 -> L1 -> L2`).
///
/// Plugs into [`opensecond_memory_sdk::traits::MemoryPlugin`] as both an [`IngestStage`] (lazy dirty
/// tracking + immediate cascading `on_forget` scrubbing) and a [`Retriever`] that surfaces
/// grounded L0 `source_fact_ids` from matched L2 [`LivingRollup`]s using language-agnostic
/// Unicode token overlap (works identically across English, Arabic, and Code).
#[derive(Debug)]
pub struct ConsolidationSubsystem {
    /// Maximum grounded L0 candidate IDs emitted per query from matching rollups (default `14`).
    pub max_candidates: usize,
    spaces: RwLock<BTreeMap<String, SpaceConsolidationCache>>,
}

impl Default for ConsolidationSubsystem {
    fn default() -> Self {
        Self {
            max_candidates: 14,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl ConsolidationSubsystem {
    /// Replaces the cached L1/L2 snapshots for `space` (e.g. after model-driven consolidation
    /// or database hydration) without marking the Space dirty.
    pub fn load_persisted(
        &self,
        space: &str,
        episode_cards: Vec<EpisodeCard>,
        living_rollups: Vec<LivingRollup>,
    ) {
        if let Ok(mut guard) = self.spaces.write() {
            let entry = guard.entry(space.to_owned()).or_default();
            entry.episode_cards = episode_cards;
            entry.living_rollups = living_rollups;
            entry.dirty = false;
        }
    }

    /// Returns the most relevant Level-2 [`LivingRollup`]s in `space` for `query`.
    #[must_use]
    pub fn matching_rollups(
        &self,
        space: &str,
        query: &str,
        max_rollups: usize,
    ) -> Vec<LivingRollup> {
        if max_rollups == 0 || query.trim().is_empty() {
            return Vec::new();
        }
        let Ok(mut guard) = self.spaces.write() else {
            return Vec::new();
        };
        let Some(cache) = guard.get_mut(space) else {
            return Vec::new();
        };
        cache.ensure_fresh(space);
        select_matching_rollups(&cache.living_rollups, query, max_rollups)
    }

    /// Formats matched L2 [`LivingRollup`]s into a compact grounded Markdown header bounded by
    /// `max_chars`.
    #[must_use]
    pub fn format_rollup_header(rollups: &[LivingRollup], max_chars: usize) -> String {
        if rollups.is_empty() || max_chars < 64 {
            return String::new();
        }
        let mut out = String::from("[Living Memory Rollups — Grounded L2 Index]\n");
        for r in rollups {
            let section_hdr = format!("### {} ({} items)\n", r.title, r.item_count);
            if out.chars().count() + section_hdr.chars().count() + 24 > max_chars {
                break;
            }
            out.push_str(&section_hdr);
            for line in r.body_md.lines() {
                if out.chars().count() + line.chars().count() + 1 > max_chars {
                    break;
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        out.trim_end().to_owned()
    }
}

impl IngestStage for ConsolidationSubsystem {
    fn id(&self) -> &'static str {
        "hierarchical_consolidation"
    }

    fn description(&self) -> &'static str {
        "Space-isolated L0->L1->L2 hierarchical consolidator backed by local cognitive memory model"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("consolidation lock poisoned".to_owned()))?;
        let cache = guard.entry(event.space.to_owned()).or_default();
        if !event.superseded_fact_ids.is_empty() {
            let dead: BTreeSet<&str> = event
                .superseded_fact_ids
                .iter()
                .map(String::as_str)
                .collect();
            for old_id in &dead {
                cache.facts.remove(*old_id);
            }
            cache.episode_cards = cache
                .episode_cards
                .iter()
                .filter_map(|c| scrub_episode_card_for_facts(c, &dead, event.now_secs))
                .collect();
            cache.living_rollups = cache
                .living_rollups
                .iter()
                .filter_map(|r| scrub_rollup_for_facts(r, &dead, event.now_secs))
                .collect();
        }
        cache
            .facts
            .insert(event.fact.id.clone(), event.fact.clone());
        cache.last_ts = cache.last_ts.max(event.now_secs);
        cache.dirty = true;
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("consolidation lock poisoned".to_owned()))?;
        if let Some(cache) = guard.get_mut(event.space) {
            cache.facts.remove(event.fact_id);
            let mut dead = BTreeSet::new();
            dead.insert(event.fact_id);
            cache.episode_cards = cache
                .episode_cards
                .iter()
                .filter_map(|c| scrub_episode_card_for_facts(c, &dead, event.now_secs))
                .collect();
            cache.living_rollups = cache
                .living_rollups
                .iter()
                .filter_map(|r| scrub_rollup_for_facts(r, &dead, event.now_secs))
                .collect();
            cache.last_ts = cache.last_ts.max(event.now_secs);
            cache.dirty = true;
        }
        Ok(())
    }
}

impl opensecond_memory_sdk::traits::RollupProvider for ConsolidationSubsystem {
    fn id(&self) -> &str {
        IngestStage::id(self)
    }

    fn matching_rollups(&self, space: &str, query: &str, max_rollups: usize) -> Vec<LivingRollup> {
        Self::matching_rollups(self, space, query, max_rollups)
    }

    fn load_persisted(
        &self,
        space: &str,
        episode_cards: Vec<EpisodeCard>,
        living_rollups: Vec<LivingRollup>,
    ) {
        Self::load_persisted(self, space, episode_cards, living_rollups);
    }
}

impl Retriever for ConsolidationSubsystem {
    fn id(&self) -> &'static str {
        "hierarchical_consolidation"
    }

    fn description(&self) -> &'static str {
        "Surfaces grounded L0 source facts backed by matching Level-2 Living Rollups"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Custom
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        let matched = self.matching_rollups(ctx.space, ctx.query, 3);
        if matched.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let mut scores: BTreeMap<String, f64> = BTreeMap::new();
        for (r_idx, rollup) in matched.iter().enumerate() {
            let base = match rollup.kind {
                RollupKind::ContradictionLog => 0.26,
                RollupKind::CategoryInventory => 0.22,
                RollupKind::EntityTimeline => 0.18,
                RollupKind::TopicArc => 0.16,
            };
            #[allow(clippy::cast_precision_loss)]
            let decay = 1.0 / (1.0 + 0.2 * r_idx as f64);
            for (f_idx, fid) in rollup.source_fact_ids.iter().enumerate() {
                #[allow(clippy::cast_precision_loss)]
                let pos_decay = 1.0 / (1.0 + 0.05 * f_idx as f64);
                let sc = base * decay * pos_decay;
                scores
                    .entry(fid.clone())
                    .and_modify(|e| {
                        if sc > *e {
                            *e = sc;
                        }
                    })
                    .or_insert(sc);
            }
        }

        let mut candidates: Vec<Candidate> = scores
            .into_iter()
            .map(|(fact_id, score)| Candidate {
                fact_id,
                score,
                raw_score: Some(score),
                signal: SignalKind::Custom,
            })
            .collect();
        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.fact_id.cmp(&b.fact_id))
        });
        candidates.truncate(self.max_candidates);

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

/// Selects up to `max_rollups` relevant Level-2 [`LivingRollup`]s for `query` using
/// language-agnostic Unicode token overlap (works across English, Arabic, and Code with
/// zero hardcoded English keyword tables).
#[must_use]
pub fn select_matching_rollups(
    rollups: &[LivingRollup],
    query: &str,
    max_rollups: usize,
) -> Vec<LivingRollup> {
    if rollups.is_empty() || max_rollups == 0 {
        return Vec::new();
    }
    let q_tokens = unicode_tokens(query);
    if q_tokens.is_empty() {
        return Vec::new();
    }

    let mut scored: Vec<(f64, &LivingRollup)> = Vec::new();
    for r in rollups {
        let key_tokens = unicode_tokens(&r.rollup_key.replace('_', " "));
        let title_tokens = unicode_tokens(&r.title);
        let body_tokens = unicode_tokens(&r.body_md);

        let key_hits = q_tokens.iter().filter(|t| key_tokens.contains(*t)).count();
        let title_hits = q_tokens
            .iter()
            .filter(|t| title_tokens.contains(*t))
            .count();
        let body_hits = q_tokens.iter().filter(|t| body_tokens.contains(*t)).count();

        #[allow(clippy::cast_precision_loss)]
        let mut score =
            (key_hits as f64) * 2.5 + (title_hits as f64) * 1.5 + (body_hits as f64) * 0.6;

        // Always prioritize the unified Living Observational Memory Card if it matches any token.
        if r.rollup_key == "observational_memory_card" && body_hits > 0 {
            score += 2.0;
        }
        if r.kind == RollupKind::ContradictionLog && body_hits > 0 {
            score += 1.2;
        }

        if score > 0.0 {
            scored.push((score, r));
        }
    }

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.item_count.cmp(&a.1.item_count))
            .then_with(|| a.1.rollup_key.cmp(&b.1.rollup_key))
    });
    scored
        .into_iter()
        .take(max_rollups)
        .map(|(_, r)| r.clone())
        .collect()
}

/// Async HTTP LLM consolidator backed by [`HttpMemoryModel`] (`[OBSERVE]` + `[REFLECT]`),
/// preserved as a clean compatibility wrapper around [`HttpMemoryModel`].
#[derive(Debug, Clone)]
pub struct HttpConsolidator {
    inner: HttpMemoryModel,
}

impl HttpConsolidator {
    /// Builds a new [`HttpConsolidator`] targeting an OpenAI-compatible base URL.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `base_url` or `model` is empty.
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
        timeout_ms: u64,
    ) -> Result<Self, MemoryError> {
        let mut cfg = MemoryModelConfig::new(base_url, model);
        cfg.api_key = api_key;
        cfg.observe_timeout_ms = timeout_ms.max(2_000);
        Ok(Self {
            inner: HttpMemoryModel::new(cfg)?,
        })
    }

    /// Returns the backend label recorded in `consolidation_cursors`.
    #[must_use]
    pub fn backend_label(&self) -> String {
        self.inner.backend_label()
    }

    /// Runs local-model-assisted consolidation (`[OBSERVE]` + `[REFLECT]`) over `facts`.
    pub async fn consolidate_facts(
        &self,
        space: &str,
        facts: &[FactRecord],
        now_secs: i64,
    ) -> ConsolidationOutput {
        self.inner.consolidate_facts(space, facts, now_secs).await
    }
}

fn derive_session_key(fact: &FactRecord, seq: usize) -> String {
    let src = fact.source.trim();
    if !src.is_empty() && src != "mcp" && src != "cli" && src != "manual" {
        return src.to_owned();
    }
    let day = fact.created_at / 86_400;
    format!("day-{day}-b{}", seq / 8)
}

fn format_ts_date(unix_secs: i64) -> String {
    // Civil date from Unix timestamp (Howard Hinnant algorithm, zero external deps).
    let days = unix_secs.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}")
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
    out.trim_matches('_').to_owned()
}

fn format_title(key: &str) -> String {
    key.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn unicode_tokens(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            if cur.chars().count() >= 2 {
                out.insert(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.chars().count() >= 2 {
        out.insert(cur);
    }
    out
}

fn compact_excerpt(s: &str, max_chars: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        collapsed.chars().take(max_chars).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opensecond_memory_sdk::types::AuthorityTier;

    fn mk_fact(space: &str, id: &str, cat: &str, title: &str, val: &str, ts: i64) -> FactRecord {
        FactRecord {
            id: id.to_owned(),
            space: space.to_owned(),
            subject: "user".to_owned(),
            attribute: "note".to_owned(),
            value: val.to_owned(),
            title: title.to_owned(),
            category: cat.to_owned(),
            authority: AuthorityTier::Owner,
            source: format!("sess_{}", ts / 100),
            evidence: None,
            slot_key: format!("{space}/{id}"),
            entity_id: "ent-1".to_owned(),
            claim_id: format!("c-{id}"),
            status: FactStatus::Active,
            superseded_by: None,
            pinned: false,
            valid_from: ts,
            valid_until: None,
            created_at: ts,
            updated_at: ts,
            last_recalled_at: None,
            tags: Vec::new(),
        }
    }

    #[test]
    fn consolidation_and_cascading_forget_work_in_english_and_arabic() {
        let sub = ConsolidationSubsystem::default();
        let f1 = mk_fact(
            "s1",
            "f1",
            "archive",
            "تسجيل بقالة الفجر",
            "فهرست تسجيل جرس بقالة الفجر",
            1_700_000_100,
        );
        let f2 = mk_fact(
            "s1",
            "f2",
            "archive",
            "تسجيل ساحة النحاس",
            "فهرست تسجيل نداء ساحة النحاس",
            1_700_000_200,
        );
        sub.on_remember(&IngestEvent {
            space: "s1",
            fact: &f1,
            outcome: "created",
            superseded_fact_ids: &[],
            now_secs: 1_700_000_100,
        })
        .unwrap();
        sub.on_remember(&IngestEvent {
            space: "s1",
            fact: &f2,
            outcome: "created",
            superseded_fact_ids: &[],
            now_secs: 1_700_000_200,
        })
        .unwrap();

        let matched = sub.matching_rollups("s1", "تسجيل بقالة الفجر", 3);
        assert!(matched.iter().any(|r| r.body_md.contains("بقالة الفجر")));

        sub.on_forget(&ForgetEvent {
            space: "s1",
            fact_id: "f1",
            reason: "test forget",
            restored_fact_ids: &[],
            now_secs: 1_700_000_300,
        })
        .unwrap();
        let after = sub.matching_rollups("s1", "بقالة الفجر", 3);
        assert!(after.iter().all(|r| !r.body_md.contains("بقالة الفجر")));
    }
}
