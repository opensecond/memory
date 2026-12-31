//! Space-isolated Bi-Temporal Fact Timeline, Contradiction Detector & Chronological Arc
//! subsystem (`BiTemporalTimelineSubsystem`).
//!
//! Addresses three classic failure modes of pure top-k RAG over long-horizon streams:
//! 1. **Chronological Event Ordering & Whole-History Summarization (`BEAM` `event_ordering` /
//!    `summarization`, `MemoryAgentBench` `Long_Range_Understanding`):** maintains an ordered
//!    Space-isolated timeline (`seq`, `updated_at`, compact topic digest) and stratifies across
//!    the entire start-to-end history when a query asks for chronological order or global summary.
//! 2. **Contradiction & Denial Surfacing (`BEAM` `contradiction_resolution`):** tags turns
//!    containing explicit denials/negations (`never`, `haven't`, `no longer`, `actually`, etc.)
//!    so verification queries (*"Have I worked with X?"*) retrieve BOTH affirmative and
//!    contradicting/denial turns for Stage-2 cross-encoder judging.
//! 3. **Bi-Temporal Latest-State Recency (`knowledge_update`, `Conflict_Resolution`):** tracks
//!    monotonic ingestion sequence (`seq`) per entity/topic inside each Space so when multiple
//!    memories state different values for the same subject, the newest chronological entry gets
//!    explicit recency priority even when wall-clock timestamps are identical.
//!
//! Strictly enforces Space isolation and mandatory `on_forget` tombstone scrubbing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::pipeline::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use crate::pipeline::ingest::IngestStage;
use crate::pipeline::intent::classify_query_intent;
use crate::pipeline::retrievers::Retriever;

/// One chronologically ordered entry in a Space's bi-temporal timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineEntry {
    /// Monotonic ingestion order inside the Space (breaks equal-timestamp ties cleanly).
    pub seq: u64,
    /// Fact identifier inside the Space.
    pub fact_id: String,
    /// Write timestamp (Unix seconds).
    pub updated_at: i64,
    /// Compact 1-line digest (title + leading topic sentence) for timeline outline headers.
    pub digest: String,
    /// `true` when the memory contains explicit denial/negation/contradiction cues.
    pub has_denial_cue: bool,
    /// `true` when the memory contains explicit state-change/update cues.
    pub has_update_cue: bool,
}

#[derive(Debug, Default)]
struct SpaceTimeline {
    next_seq: u64,
    /// `fact_id -> (entry, indexed_terms)`
    entries: BTreeMap<String, (TimelineEntry, BTreeSet<String>)>,
    /// `term_lower -> ordered (seq, fact_id)`
    postings: BTreeMap<String, BTreeSet<(u64, String)>>,
    /// `term_lower -> ordered (seq, fact_id)` restricted to entries with denial cues
    denial_postings: BTreeMap<String, BTreeSet<(u64, String)>>,
    /// `seq -> fact_id` for O(N) chronological arc stratification
    by_seq: BTreeMap<u64, String>,
}

impl SpaceTimeline {
    fn upsert(&mut self, fact_id: &str, updated_at: i64, title: &str, value: &str) {
        self.remove(fact_id);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        let terms = tokenize_timeline_terms(title, value);
        let lower = format!("{title} {value}").to_lowercase();
        let has_denial_cue = DENIAL_CUES.iter().any(|c| lower.contains(c));
        let has_update_cue = UPDATE_CUES.iter().any(|c| lower.contains(c));
        let digest = build_compact_digest(title, value, 160);

        let entry = TimelineEntry {
            seq,
            fact_id: fact_id.to_owned(),
            updated_at,
            digest,
            has_denial_cue,
            has_update_cue,
        };

        for t in &terms {
            self.postings
                .entry(t.clone())
                .or_default()
                .insert((seq, fact_id.to_owned()));
            if has_denial_cue {
                self.denial_postings
                    .entry(t.clone())
                    .or_default()
                    .insert((seq, fact_id.to_owned()));
            }
        }
        self.by_seq.insert(seq, fact_id.to_owned());
        self.entries.insert(fact_id.to_owned(), (entry, terms));
    }

    fn remove(&mut self, fact_id: &str) {
        if let Some((old_entry, old_terms)) = self.entries.remove(fact_id) {
            self.by_seq.remove(&old_entry.seq);
            let key = (old_entry.seq, fact_id.to_owned());
            for t in old_terms {
                if let Some(set) = self.postings.get_mut(&t) {
                    set.remove(&key);
                    if set.is_empty() {
                        self.postings.remove(&t);
                    }
                }
                if old_entry.has_denial_cue
                    && let Some(set) = self.denial_postings.get_mut(&t)
                {
                    set.remove(&key);
                    if set.is_empty() {
                        self.denial_postings.remove(&t);
                    }
                }
            }
        }
    }
}

/// Space-isolated Bi-Temporal Timeline, Contradiction & Chronological Arc subsystem.
#[derive(Debug)]
pub struct BiTemporalTimelineSubsystem {
    /// Maximum stratified chronological candidates emitted on event-ordering / summary queries
    /// (default `12`).
    pub max_arc_candidates: usize,
    /// Maximum contradiction / latest-state candidates emitted per query (default `8`).
    pub max_temporal_candidates: usize,
    spaces: RwLock<BTreeMap<String, SpaceTimeline>>,
}

impl Default for BiTemporalTimelineSubsystem {
    fn default() -> Self {
        Self {
            max_arc_candidates: 12,
            max_temporal_candidates: 8,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl BiTemporalTimelineSubsystem {
    /// Returns the Space-isolated chronological timeline entries in ascending `seq` order,
    /// evenly stratified down to `max_entries` when the timeline is longer.
    #[must_use]
    pub fn timeline_arc(&self, space: &str, max_entries: usize) -> Vec<TimelineEntry> {
        if max_entries == 0 {
            return Vec::new();
        }
        let Ok(guard) = self.spaces.read() else {
            return Vec::new();
        };
        let Some(tl) = guard.get(space) else {
            return Vec::new();
        };
        let ordered: Vec<&TimelineEntry> = tl
            .by_seq
            .values()
            .filter_map(|fid| tl.entries.get(fid).map(|(e, _)| e))
            .collect();
        if ordered.len() <= max_entries {
            return ordered.into_iter().cloned().collect();
        }
        let mut out = Vec::with_capacity(max_entries);
        let last = ordered.len() - 1;
        for i in 0..max_entries {
            let idx = if max_entries == 1 {
                0
            } else {
                (i * last) / (max_entries - 1)
            };
            out.push(ordered[idx].clone());
        }
        out
    }

    /// Formats a compact chronological timeline header for event-ordering or global summary
    /// prompts, bounded by `max_chars`.
    #[must_use]
    pub fn format_timeline_header(entries: &[TimelineEntry], max_chars: usize) -> String {
        if entries.is_empty() || max_chars < 40 {
            return String::new();
        }
        let mut out = String::from("[Chronological Timeline]\n");
        for (i, e) in entries.iter().enumerate() {
            let tag = if e.has_denial_cue {
                " [note: denial/constraint]"
            } else if e.has_update_cue {
                " [update]"
            } else {
                ""
            };
            let line = format!("{}. (#{}) {}{}\n", i + 1, e.seq + 1, e.digest, tag);
            if out.len() + line.len() > max_chars {
                break;
            }
            out.push_str(&line);
        }
        out.trim_end().to_owned()
    }

    /// Returns the number of timeline entries indexed for `space`.
    #[must_use]
    pub fn entry_count(&self, space: &str) -> usize {
        self.spaces
            .read()
            .ok()
            .and_then(|m| m.get(space).map(|tl| tl.entries.len()))
            .unwrap_or(0)
    }

    /// Looks up the monotonic ingestion sequence number of `fact_id` inside `space`.
    #[must_use]
    pub fn seq_of(&self, space: &str, fact_id: &str) -> Option<u64> {
        self.spaces
            .read()
            .ok()
            .and_then(|m| m.get(space)?.entries.get(fact_id).map(|(e, _)| e.seq))
    }
}

impl IngestStage for BiTemporalTimelineSubsystem {
    fn id(&self) -> &'static str {
        "bitemporal_timeline"
    }

    fn description(&self) -> &'static str {
        "Space-isolated bi-temporal timeline, contradiction-denial indexer, and stratified chronological arc"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("bitemporal_timeline lock poisoned".to_owned()))?;
        let tl = guard.entry(event.space.to_owned()).or_default();
        for old_id in event.superseded_fact_ids {
            tl.remove(old_id);
        }
        tl.upsert(
            &event.fact.id,
            event.fact.updated_at,
            &event.fact.title,
            &event.fact.value,
        );
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("bitemporal_timeline lock poisoned".to_owned()))?;
        if let Some(tl) = guard.get_mut(event.space) {
            tl.remove(event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for BiTemporalTimelineSubsystem {
    fn id(&self) -> &'static str {
        "bitemporal_timeline"
    }

    fn description(&self) -> &'static str {
        "Surfaces full chronological arcs for event ordering, dual-side claims for contradictions, and latest-seq state for updates"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Custom
    }

    #[allow(clippy::too_many_lines)]
    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        if ctx.query.trim().is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let intent = classify_query_intent(ctx.query);
        let guard = self
            .spaces
            .read()
            .map_err(|_| MemoryError::Storage("bitemporal_timeline lock poisoned".to_owned()))?;
        let Some(tl) = guard.get(ctx.space) else {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        };
        if tl.entries.len() < 3 {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let q_terms = tokenize_query_terms(ctx.query);
        let mut out_scores: BTreeMap<String, f64> = BTreeMap::new();
        let total_entries = tl.entries.len();
        #[allow(clippy::cast_precision_loss)]
        let total_f = total_entries as f64;

        // Mode 1: Event Ordering / Global Chronological Summary -> evenly stratify across the
        // entire history from seq 0 to seq N-1, picking the highest query-aligned entry inside
        // each chronological bucket so early, middle, and late phases are ALL covered.
        // Keep scores conservative so stratified arc entries supplement (never evict) strong
        // primary lexical/semantic hits.
        if intent.is_event_ordering {
            let ordered: Vec<&str> = tl.by_seq.values().map(String::as_str).collect();
            let buckets = self.max_arc_candidates.min(ordered.len()).max(1);
            for b in 0..buckets {
                let start = (b * ordered.len()) / buckets;
                let end = (((b + 1) * ordered.len()) / buckets)
                    .max(start + 1)
                    .min(ordered.len());
                let mut best_id = ordered[start];
                let mut best_overlap = 0usize;
                for &fid in &ordered[start..end] {
                    if let Some((_, terms)) = tl.entries.get(fid) {
                        let ov = q_terms.iter().filter(|t| terms.contains(*t)).count();
                        if ov > best_overlap {
                            best_overlap = ov;
                            best_id = fid;
                        }
                    }
                }
                #[allow(clippy::cast_precision_loss)]
                let bonus = 0.12 + (best_overlap.min(4) as f64) * 0.03;
                out_scores
                    .entry(best_id.to_owned())
                    .and_modify(|s| {
                        if bonus > *s {
                            *s = bonus;
                        }
                    })
                    .or_insert(bonus);
            }
        }

        // Mode 2: Contradiction / Denial Verification -> explicitly surface denial/negation turns
        // sharing selective query entities/topics so BOTH sides of a contradiction reach Stage-2.
        if intent.is_contradiction_check && !q_terms.is_empty() {
            let mut denial_scores: BTreeMap<&str, (f64, usize, u64)> = BTreeMap::new();
            let max_df_ratio = if total_entries >= 10 { 0.40 } else { 0.85 };
            for term in &q_terms {
                if let Some(dpost) = tl.denial_postings.get(term) {
                    #[allow(clippy::cast_precision_loss)]
                    let df = dpost.len() as f64;
                    if df / total_f <= max_df_ratio {
                        let idf = ((total_f + 1.0) / (df + 0.5)).ln().max(0.3);
                        for (seq, fid) in dpost {
                            let entry = denial_scores.entry(fid.as_str()).or_insert((0.0, 0, *seq));
                            entry.0 += idf;
                            entry.1 += 1;
                        }
                    }
                }
            }
            let min_terms = if q_terms.len() >= 3 && total_entries >= 10 {
                2
            } else {
                1
            };
            let mut ranked_denials: Vec<(&str, f64, u64)> = denial_scores
                .into_iter()
                .filter(|(_, (_, matched_t, _))| *matched_t >= min_terms)
                .map(|(fid, (sc, _, seq))| (fid, sc, seq))
                .collect();
            ranked_denials.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
            for (fid, sc, _) in ranked_denials.into_iter().take(4) {
                let score = (0.30 + (sc * 0.05)).min(0.50);
                out_scores
                    .entry(fid.to_owned())
                    .and_modify(|s| {
                        if score > *s {
                            *s = score;
                        }
                    })
                    .or_insert(score);
            }
        }

        // Mode 3: Bi-Temporal Latest-State Priority -> ONLY on explicit temporal/update or
        // contradiction queries (never on general fact lookups, avoiding recency flooding).
        // Requires strong multi-term topical overlap (or a highly selective rare entity) so
        // unrelated recent documents NEVER displace relevant primary lexical/semantic hits.
        if !q_terms.is_empty() && (intent.temporal_or_update || intent.is_contradiction_check) {
            let mut match_counts: BTreeMap<&str, (f64, usize, u64, bool)> = BTreeMap::new();
            let mut matched_distinct_facts = 0usize;
            let max_df_ratio = if total_entries >= 10 { 0.25 } else { 0.75 };
            let min_idf_sum = if total_entries >= 10 { 1.40 } else { 0.45 };
            let min_term_hits = if q_terms.len() >= 3 && total_entries >= 10 {
                2
            } else {
                1
            };
            for term in &q_terms {
                if let Some(post) = tl.postings.get(term) {
                    #[allow(clippy::cast_precision_loss)]
                    let df = post.len() as f64;
                    if df >= 2.0 && df / total_f <= max_df_ratio {
                        let idf = ((total_f + 1.0) / (df + 0.5)).ln().max(0.35);
                        for (seq, fid) in post {
                            let is_upd = tl.entries.get(fid).is_some_and(|(e, _)| e.has_update_cue);
                            let e = match_counts.entry(fid.as_str()).or_insert_with(|| {
                                matched_distinct_facts += 1;
                                (0.0, 0, *seq, is_upd)
                            });
                            e.0 += idf;
                            e.1 += 1;
                        }
                    }
                }
            }
            if matched_distinct_facts >= 2 {
                let max_seq = match_counts
                    .values()
                    .map(|(_, _, s, _)| *s)
                    .max()
                    .unwrap_or(1)
                    .max(1);
                let min_seq = match_counts
                    .values()
                    .map(|(_, _, s, _)| *s)
                    .min()
                    .unwrap_or(0);
                let span = (max_seq.saturating_sub(min_seq)).max(1);
                #[allow(clippy::cast_precision_loss)]
                let q_len_f = (q_terms.len().max(1)) as f64;
                let mut scored: Vec<(&str, f64, f64, u64)> = match_counts
                    .into_iter()
                    .filter(|(_, (idf_sum, hits, _, _))| {
                        *hits >= min_term_hits && *idf_sum >= min_idf_sum
                    })
                    .map(|(fid, (idf_sum, hits, seq, is_upd))| {
                        #[allow(clippy::cast_precision_loss)]
                        let recency =
                            ((seq.saturating_sub(min_seq)) as f64 / span as f64).clamp(0.0, 1.0);
                        #[allow(clippy::cast_precision_loss)]
                        let coverage = (hits as f64 / q_len_f).clamp(0.25, 1.0);
                        let upd_mult = if is_upd { 1.30 } else { 1.0 };
                        let sc = idf_sum * (0.25 + 0.75 * recency * recency) * upd_mult;
                        (fid, sc, coverage, seq)
                    })
                    .collect();
                scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.3.cmp(&a.3)));
                let top_sc = scored.first().map_or(1.0, |x| x.1).max(1e-6);
                let scale = 0.22;
                for (fid, sc, cov, _) in scored.into_iter().take(self.max_temporal_candidates) {
                    let norm = (sc / top_sc) * scale * (0.55 + 0.45 * cov);
                    out_scores
                        .entry(fid.to_owned())
                        .and_modify(|s| {
                            if norm > *s {
                                *s = norm;
                            }
                        })
                        .or_insert(norm);
                }
            }
        }

        let mut candidates: Vec<Candidate> = out_scores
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
        let cap = if intent.is_event_ordering {
            self.max_arc_candidates.max(self.max_temporal_candidates)
        } else {
            self.max_temporal_candidates
        };
        candidates.truncate(cap);

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

const DENIAL_CUES: &[&str] = &[
    "never ",
    "never been",
    "never worked",
    "never used",
    "never written",
    "never integrated",
    "haven't ",
    "have not ",
    "didn't ",
    "did not ",
    "don't ",
    "do not ",
    "no experience",
    "not yet",
    "no longer",
    "stopped ",
    "quit ",
    "instead of",
    "contrary to",
    "actually not",
    "misspoke",
];

const UPDATE_CUES: &[&str] = &[
    "moved to",
    "relocated",
    "switched to",
    "changed to",
    "updated to",
    "now ",
    "currently ",
    "recently ",
    "latest ",
    "new ",
    "upgraded",
    "migrated",
    "caching",
    "optimized",
    "reduced to",
    "increased to",
    "instead",
    "actually",
    "no longer",
    "(update)",
];

const TIMELINE_STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "that",
    "this",
    "from",
    "have",
    "what",
    "when",
    "where",
    "which",
    "who",
    "how",
    "why",
    "are",
    "was",
    "were",
    "been",
    "being",
    "will",
    "would",
    "could",
    "should",
    "can",
    "did",
    "does",
    "not",
    "but",
    "about",
    "into",
    "over",
    "after",
    "before",
    "between",
    "during",
    "through",
    "user",
    "assistant",
    "system",
    "hello",
    "thanks",
    "please",
    "sure",
    "okay",
    "just",
    "like",
    "know",
    "think",
    "want",
    "need",
    "make",
    "made",
    "some",
    "more",
    "very",
    "also",
    "then",
    "than",
    "them",
    "they",
    "their",
    "there",
    "here",
    "your",
    "mine",
    "ours",
    "myself",
    "project",
    "session",
    "order",
    "list",
    "summary",
    "provide",
    "tell",
];

fn tokenize_timeline_terms(title: &str, value: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for src in [title, value] {
        for raw in src.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_') {
            let clean = raw.trim_matches(|c: char| c == '-' || c == '_');
            if clean.chars().count() < 3 {
                continue;
            }
            let lower = clean.to_lowercase();
            if TIMELINE_STOPWORDS.contains(&lower.as_str()) {
                continue;
            }
            out.insert(lower);
            if out.len() >= 180 {
                return out;
            }
        }
    }
    out
}

fn tokenize_query_terms(query: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in query.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_') {
        let clean = raw.trim_matches(|c: char| c == '-' || c == '_');
        if clean.chars().count() < 3 {
            continue;
        }
        let lower = clean.to_lowercase();
        if TIMELINE_STOPWORDS.contains(&lower.as_str()) {
            continue;
        }
        if seen.insert(lower.clone()) {
            out.push(lower);
        }
    }
    out
}

fn build_compact_digest(title: &str, value: &str, max_chars: usize) -> String {
    let first_line = value
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('[') && l.len() >= 12)
        .or_else(|| value.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("");
    let raw = if title.trim().is_empty() {
        first_line.to_owned()
    } else if first_line.is_empty() {
        title.trim().to_owned()
    } else {
        format!("{}: {first_line}", title.trim())
    };
    let clean: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let truncated: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{truncated}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::context::{IngestEvent, RecallContext};
    use crate::types::{AuthorityTier, FactRecord, FactStatus};

    fn make_fact(id: &str, title: &str, value: &str, ts: i64) -> FactRecord {
        FactRecord {
            id: id.to_owned(),
            space: "s1".to_owned(),
            subject: "user".to_owned(),
            attribute: "session".to_owned(),
            title: title.to_owned(),
            value: value.to_owned(),
            category: "session".to_owned(),
            authority: AuthorityTier::Owner,
            source: "user".to_owned(),
            evidence: None,
            slot_key: format!("s1:{id}"),
            entity_id: "ent:user".to_owned(),
            claim_id: format!("claim:{id}"),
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

    struct EmptyStore;
    impl StoreView for EmptyStore {
        fn fts_search(&self, _: &str, _: &str, _: bool) -> Result<Vec<(String, f64)>, MemoryError> {
            Ok(Vec::new())
        }
        fn vector_search(&self, _: &str, _: &[f32]) -> Result<Vec<(String, f64)>, MemoryError> {
            Ok(Vec::new())
        }
        fn spreading_activation(
            &self,
            _: &str,
            _: &[(String, f64)],
            _: usize,
        ) -> Result<BTreeMap<String, f64>, MemoryError> {
            Ok(BTreeMap::new())
        }
        fn recent_fact_ids(&self, _: &str, _: usize, _: bool) -> Result<Vec<String>, MemoryError> {
            Ok(Vec::new())
        }
        fn get_fact(&self, _: &str, _: &str) -> Result<Option<FactRecord>, MemoryError> {
            Ok(None)
        }
        fn list_active_facts(&self, _: &str) -> Result<Vec<FactRecord>, MemoryError> {
            Ok(Vec::new())
        }
        fn retention_for(
            &self,
            _: &str,
            _: &str,
            _: i64,
        ) -> Result<(Option<f64>, String), MemoryError> {
            Ok((Some(1.0), "healthy".to_owned()))
        }
    }

    #[test]
    fn surfaces_contradiction_denial_and_latest_state_and_scrubs_on_forget() {
        let tl = BiTemporalTimelineSubsystem::default();
        let facts = [
            make_fact(
                "f1",
                "Session 1",
                "I built Flask routes and handled HTTP requests in my budget app.",
                1000,
            ),
            make_fact(
                "f2",
                "Session 2",
                "Rachel lives in a downtown Chicago apartment.",
                2000,
            ),
            make_fact(
                "f3",
                "Session 3",
                "Actually I have never written Flask routes before in this project.",
                3000,
            ),
            make_fact(
                "f4",
                "Session 4",
                "Rachel recently relocated and moved to the suburbs last week.",
                4000,
            ),
        ];
        for f in &facts {
            tl.on_remember(&IngestEvent {
                space: "s1",
                fact: f,
                outcome: "expanded",
                superseded_fact_ids: &[],
                now_secs: f.updated_at,
            })
            .unwrap();
        }
        assert_eq!(tl.entry_count("s1"), 4);

        // 1. Contradiction check must pull in the denial turn f3.
        let ctx_c = RecallContext {
            space: "s1",
            query: "Have I worked with Flask routes in this project?",
            query_embedding: None,
            limit: 10,
            now_secs: 5000,
            graph_hops: 1,
            include_superseded: false,
        };
        let out_c = tl.retrieve(&ctx_c, &EmptyStore, &[]).unwrap();
        assert!(
            out_c.candidates.iter().any(|c| c.fact_id == "f3"),
            "expected denial turn f3 in candidates: {:?}",
            out_c.candidates
        );

        // 2. Knowledge update must rank newer f4 ("suburbs") above older f2 ("Chicago").
        let ctx_u = RecallContext {
            space: "s1",
            query: "Where did Rachel move to after her recent relocation?",
            query_embedding: None,
            limit: 10,
            now_secs: 5000,
            graph_hops: 1,
            include_superseded: false,
        };
        let out_u = tl.retrieve(&ctx_u, &EmptyStore, &[]).unwrap();
        assert_eq!(out_u.candidates[0].fact_id, "f4");

        // 3. Forget scrubs f3 completely.
        tl.on_forget(&ForgetEvent {
            space: "s1",
            fact_id: "f3",
            reason: "test",
            restored_fact_ids: &[],
            now_secs: 5001,
        })
        .unwrap();
        assert_eq!(tl.entry_count("s1"), 3);
        let out_after = tl.retrieve(&ctx_c, &EmptyStore, &[]).unwrap();
        assert!(out_after.candidates.iter().all(|c| c.fact_id != "f3"));
    }

    #[test]
    fn event_ordering_stratifies_start_middle_and_end() {
        let tl = BiTemporalTimelineSubsystem {
            max_arc_candidates: 4,
            ..Default::default()
        };
        for i in 0..12 {
            let f = make_fact(
                &format!("s{i}"),
                &format!("Phase {i}"),
                &format!("Budget tracker milestone step {i} completed."),
                1000 + i64::from(i) * 100,
            );
            tl.on_remember(&IngestEvent {
                space: "s1",
                fact: &f,
                outcome: "expanded",
                superseded_fact_ids: &[],
                now_secs: f.updated_at,
            })
            .unwrap();
        }
        let ctx = RecallContext {
            space: "s1",
            query: "Can you list the order in which I built my budget tracker?",
            query_embedding: None,
            limit: 10,
            now_secs: 9000,
            graph_hops: 1,
            include_superseded: false,
        };
        let out = tl.retrieve(&ctx, &EmptyStore, &[]).unwrap();
        let ids: BTreeSet<&str> = out.candidates.iter().map(|c| c.fact_id.as_str()).collect();
        assert_eq!(ids.len(), 4);
        assert!(ids.contains("s0") || ids.contains("s1") || ids.contains("s2"));
        assert!(ids.contains("s9") || ids.contains("s10") || ids.contains("s11"));
    }
}
