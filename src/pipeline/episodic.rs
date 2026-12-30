//! Space-isolated Hierarchical Episodic Consolidation subsystem (`EpisodicSubsystem`).
//!
//! Implements BOTH [`IngestStage`] (write-time episodic digest & cross-session topic thread
//! consolidation + mandatory `on_forget` scrubbing) and [`Retriever`]
//! (`RetrieverStage::Primary`, `SignalKind::Custom`).
//!
//! Designed for massive multi-week / multi-year histories (e.g. multi-party workplace chats,
//! long-range project streams, and multi-session synthesis) where raw micro-chunk lexical
//! matching misses macro-level participants, decisions, and cross-session topic threads.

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

/// Compact consolidated digest of one episodic memory unit (session or turn cluster).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeSummary {
    /// Member fact identifier inside the authorized Space.
    pub fact_id: String,
    /// Extracted speakers / participants (e.g. `"alice"`, `"bob"`).
    pub participants: Vec<String>,
    /// Extracted date/time markers found in title or body (e.g. `"2025-03"`, `"q3"`).
    pub temporal_tags: Vec<String>,
    /// Key action / decision sentences condensed from the session.
    pub key_events: Vec<String>,
    /// Write timestamp (Unix seconds).
    pub updated_at: i64,
}

#[derive(Debug, Default)]
struct SpaceEpisodicIndex {
    /// `fact_id -> (summary, participant_set, event_tokens)`
    episodes: BTreeMap<String, (EpisodeSummary, BTreeSet<String>, BTreeSet<String>)>,
    /// `participant_lower -> set of fact_ids`
    participant_postings: BTreeMap<String, BTreeSet<String>>,
    /// `decision/event token -> set of fact_ids`
    event_postings: BTreeMap<String, BTreeSet<String>>,
    /// `temporal_tag -> set of fact_ids`
    temporal_postings: BTreeMap<String, BTreeSet<String>>,
}

impl SpaceEpisodicIndex {
    fn insert(
        &mut self,
        fact_id: &str,
        summary: EpisodeSummary,
        participants: BTreeSet<String>,
        event_tokens: BTreeSet<String>,
    ) {
        self.remove(fact_id);
        for p in &participants {
            self.participant_postings
                .entry(p.clone())
                .or_default()
                .insert(fact_id.to_owned());
        }
        for t in &event_tokens {
            self.event_postings
                .entry(t.clone())
                .or_default()
                .insert(fact_id.to_owned());
        }
        for dt in &summary.temporal_tags {
            self.temporal_postings
                .entry(dt.clone())
                .or_default()
                .insert(fact_id.to_owned());
        }
        self.episodes
            .insert(fact_id.to_owned(), (summary, participants, event_tokens));
    }

    fn remove(&mut self, fact_id: &str) {
        if let Some((old_sum, old_parts, old_tokens)) = self.episodes.remove(fact_id) {
            for p in old_parts {
                if let Some(set) = self.participant_postings.get_mut(&p) {
                    set.remove(fact_id);
                    if set.is_empty() {
                        self.participant_postings.remove(&p);
                    }
                }
            }
            for t in old_tokens {
                if let Some(set) = self.event_postings.get_mut(&t) {
                    set.remove(fact_id);
                    if set.is_empty() {
                        self.event_postings.remove(&t);
                    }
                }
            }
            for dt in old_sum.temporal_tags {
                if let Some(set) = self.temporal_postings.get_mut(&dt) {
                    set.remove(fact_id);
                    if set.is_empty() {
                        self.temporal_postings.remove(&dt);
                    }
                }
            }
        }
    }
}

/// Space-isolated Hierarchical Episodic Consolidation subsystem (`IngestStage` + `Retriever`).
#[derive(Debug)]
pub struct EpisodicSubsystem {
    /// Maximum episodic candidates returned per query (default `12`).
    pub max_candidates: usize,
    /// Score scale on multi-hop / summary / temporal queries (default `0.36`).
    pub summary_scale: f64,
    /// Score scale on standard queries when participants + event sentences match (default `0.20`).
    pub standard_scale: f64,
    spaces: RwLock<BTreeMap<String, SpaceEpisodicIndex>>,
}

impl Default for EpisodicSubsystem {
    fn default() -> Self {
        Self {
            max_candidates: 6,
            summary_scale: 0.12,
            standard_scale: 0.06,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl EpisodicSubsystem {
    /// Returns a snapshot of consolidated episodic summaries inside `space`, newest first.
    pub fn episodes(&self, space: &str) -> Vec<EpisodeSummary> {
        let Ok(guard) = self.spaces.read() else {
            return Vec::new();
        };
        let Some(idx) = guard.get(space) else {
            return Vec::new();
        };
        let mut out: Vec<EpisodeSummary> = idx
            .episodes
            .values()
            .map(|(sum, _, _)| sum.clone())
            .collect();
        out.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.fact_id.cmp(&b.fact_id))
        });
        out
    }

    /// Returns the number of consolidated episodes inside `space`.
    pub fn episode_count(&self, space: &str) -> usize {
        self.spaces
            .read()
            .ok()
            .and_then(|map| map.get(space).map(|idx| idx.episodes.len()))
            .unwrap_or(0)
    }
}

impl IngestStage for EpisodicSubsystem {
    fn id(&self) -> &'static str {
        "episodic_consolidation"
    }

    fn description(&self) -> &'static str {
        "Space-isolated hierarchical episodic digest indexing participants, dates, and decisions with tombstone scrubbing"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let (summary, participants, event_tokens) = consolidate_episode(
            &event.fact.id,
            &event.fact.title,
            &event.fact.value,
            event.fact.updated_at,
        );
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("episodic_consolidation lock poisoned".to_owned()))?;
        let idx = guard.entry(event.space.to_owned()).or_default();
        for old_id in event.superseded_fact_ids {
            idx.remove(old_id);
        }
        if participants.is_empty() && event_tokens.is_empty() && summary.temporal_tags.is_empty() {
            idx.remove(&event.fact.id);
        } else {
            idx.insert(&event.fact.id, summary, participants, event_tokens);
        }
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("episodic_consolidation lock poisoned".to_owned()))?;
        if let Some(idx) = guard.get_mut(event.space) {
            idx.remove(event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for EpisodicSubsystem {
    fn id(&self) -> &'static str {
        "episodic_consolidation"
    }

    fn description(&self) -> &'static str {
        "Scores consolidated episodic digests by participants, temporal anchors, and decision events"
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

        let guard = self
            .spaces
            .read()
            .map_err(|_| MemoryError::Storage("episodic_consolidation lock poisoned".to_owned()))?;
        let Some(idx) = guard.get(ctx.space) else {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        };
        if idx.episodes.len() < 4 {
            // Micro-spaces do not need macro episodic consolidation overhead.
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        #[allow(clippy::cast_precision_loss)]
        let total_docs = idx.episodes.len() as f64;
        let q_tokens = tokenize_episodic(ctx.query);
        let q_temporal = extract_temporal_tags(ctx.query);
        let intent = classify_query_intent(ctx.query);

        let mut scores: BTreeMap<&str, f64> = BTreeMap::new();
        let mut signal_hits: BTreeMap<&str, usize> = BTreeMap::new();
        let mut event_or_temporal_hits: BTreeMap<&str, usize> = BTreeMap::new();

        // 1. Participant / speaker matches (strong signal in multi-party streams when df is selective).
        for tok in &q_tokens {
            if let Some(postings) = idx.participant_postings.get(tok) {
                #[allow(clippy::cast_precision_loss)]
                let df = postings.len() as f64;
                if df / total_docs <= 0.20 {
                    let idf = ((total_docs + 1.0) / (df + 0.5)).ln().max(0.25);
                    for fid in postings {
                        *scores.entry(fid.as_str()).or_insert(0.0) += 1.35 * idf;
                        *signal_hits.entry(fid.as_str()).or_insert(0) += 1;
                    }
                }
            }
            if let Some(postings) = idx.event_postings.get(tok) {
                #[allow(clippy::cast_precision_loss)]
                let df = postings.len() as f64;
                if df / total_docs <= 0.18 {
                    let idf = ((total_docs + 1.0) / (df + 0.5)).ln().max(0.25);
                    for fid in postings {
                        *scores.entry(fid.as_str()).or_insert(0.0) += idf;
                        *signal_hits.entry(fid.as_str()).or_insert(0) += 1;
                        *event_or_temporal_hits.entry(fid.as_str()).or_insert(0) += 1;
                    }
                }
            }
        }

        // 2. Temporal tag matches (YYYY-MM, explicit years, quarters, months).
        for dt in &q_temporal {
            if let Some(postings) = idx.temporal_postings.get(dt) {
                #[allow(clippy::cast_precision_loss)]
                let df = postings.len() as f64;
                if df / total_docs <= 0.25 {
                    let idf = ((total_docs + 1.0) / (df + 0.5)).ln().max(0.25);
                    for fid in postings {
                        *scores.entry(fid.as_str()).or_insert(0.0) += 1.25 * idf;
                        *signal_hits.entry(fid.as_str()).or_insert(0) += 1;
                        *event_or_temporal_hits.entry(fid.as_str()).or_insert(0) += 1;
                    }
                }
            }
        }

        // Require at least 2 distinct selective episodic signals INCLUDING at least 1 event/temporal
        // anchor so recurring speaker names alone never displace exact needles on huge corpora.
        let mut ranked: Vec<(String, f64)> = scores
            .into_iter()
            .filter(|(fid, _)| {
                signal_hits.get(fid).copied().unwrap_or(0) >= 2
                    && event_or_temporal_hits.get(fid).copied().unwrap_or(0) >= 1
            })
            .map(|(fid, s)| (fid.to_owned(), s))
            .collect();
        drop(guard);

        if ranked.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(self.max_candidates);

        let max_s = ranked
            .iter()
            .map(|(_, s)| *s)
            .fold(0.0_f64, f64::max)
            .max(1e-6);
        let scale = if intent.multihop_or_summary || intent.temporal_or_update {
            self.summary_scale
        } else {
            self.standard_scale
        };

        let candidates = ranked
            .into_iter()
            .map(|(fact_id, raw)| {
                let norm = (raw / max_s).clamp(0.0, 1.0) * scale;
                Candidate {
                    fact_id,
                    score: norm,
                    raw_score: Some(raw),
                    signal: SignalKind::Custom,
                }
            })
            .collect();

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

const DECISION_ACTION_CUES: &[&str] = &[
    "decided",
    "agreed",
    "assigned",
    "owner",
    "deadline",
    "scheduled",
    "launched",
    "shipped",
    "approved",
    "rejected",
    "cancelled",
    "canceled",
    "moved to",
    "switched to",
    "completed",
    "resolved",
    "fixed",
    "bought",
    "booked",
    "hired",
    "promoted",
    "planned",
    "action item",
    "follow up",
    "milestone",
];

fn consolidate_episode(
    fact_id: &str,
    title: &str,
    value: &str,
    updated_at: i64,
) -> (EpisodeSummary, BTreeSet<String>, BTreeSet<String>) {
    let mut participants: BTreeSet<String> = BTreeSet::new();
    let mut key_events: Vec<String> = Vec::new();
    let mut event_tokens: BTreeSet<String> = BTreeSet::new();

    let mut temporal_tags: BTreeSet<String> = BTreeSet::new();
    for t in extract_temporal_tags(title) {
        temporal_tags.insert(t);
    }
    for t in extract_temporal_tags(value) {
        temporal_tags.insert(t);
    }

    for line in value.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Detect speaker prefix `<Name>: ...` or `[<Name>] ...`
        if let Some((prefix, _rest)) = trimmed.split_once(':') {
            let speaker = prefix
                .trim()
                .trim_matches(|c: char| c == '[' || c == ']' || c == '*');
            if !speaker.is_empty() && speaker.len() <= 24 && speaker.split_whitespace().count() <= 2
            {
                let sp_low = speaker.to_lowercase();
                if !matches!(
                    sp_low.as_str(),
                    "user" | "assistant" | "system" | "note" | "http" | "https" | "date" | "time"
                ) {
                    for part in sp_low.split_whitespace() {
                        if part.chars().count() >= 3 {
                            participants.insert(part.to_owned());
                        }
                    }
                }
            }
        }

        let lower = trimmed.to_lowercase();
        if DECISION_ACTION_CUES.iter().any(|c| lower.contains(c)) {
            if key_events.len() < 8 {
                key_events.push(trimmed.chars().take(180).collect());
            }
            for tok in tokenize_episodic(trimmed) {
                event_tokens.insert(tok);
            }
        }
    }

    // Also include high-signal capitalized entities from title so episode digests stay discoverable.
    for tok in tokenize_episodic(title) {
        event_tokens.insert(tok);
    }

    let summary = EpisodeSummary {
        fact_id: fact_id.to_owned(),
        participants: participants.iter().cloned().collect(),
        temporal_tags: temporal_tags.into_iter().collect(),
        key_events,
        updated_at,
    };
    (summary, participants, event_tokens)
}

const MONTH_NAMES: &[&str] = &[
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

fn extract_temporal_tags(text: &str) -> Vec<String> {
    let mut tags: BTreeSet<String> = BTreeSet::new();
    for raw in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        if raw.is_empty() {
            continue;
        }
        let lower = raw.to_ascii_lowercase();
        // YYYY-MM-DD or YYYY-MM
        if lower.len() >= 7
            && lower.as_bytes()[4] == b'-'
            && lower[..4].bytes().all(|b| b.is_ascii_digit())
            && lower[5..7].bytes().all(|b| b.is_ascii_digit())
        {
            tags.insert(lower[..7].to_owned());
            tags.insert(lower[..4].to_owned());
        } else if (lower.len() == 4
            && lower.bytes().all(|b| b.is_ascii_digit())
            && (lower.starts_with("20") || lower.starts_with("19")))
            || matches!(lower.as_str(), "q1" | "q2" | "q3" | "q4")
            || MONTH_NAMES.contains(&lower.as_str())
        {
            tags.insert(lower);
        }
    }
    tags.into_iter().collect()
}

const EPISODIC_STOPWORDS: &[&str] = &[
    "about",
    "after",
    "also",
    "and",
    "any",
    "are",
    "assistant",
    "because",
    "been",
    "before",
    "between",
    "both",
    "but",
    "can",
    "could",
    "did",
    "does",
    "for",
    "from",
    "get",
    "got",
    "had",
    "has",
    "have",
    "her",
    "here",
    "him",
    "his",
    "how",
    "into",
    "its",
    "just",
    "know",
    "like",
    "make",
    "more",
    "most",
    "much",
    "not",
    "now",
    "one",
    "only",
    "other",
    "our",
    "out",
    "over",
    "really",
    "said",
    "session",
    "she",
    "should",
    "some",
    "system",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "think",
    "this",
    "those",
    "time",
    "too",
    "user",
    "very",
    "want",
    "was",
    "way",
    "well",
    "were",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
];

fn tokenize_episodic(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|t| EPISODIC_STOPWORDS.binary_search(&t.as_str()).is_err())
        .collect()
}
