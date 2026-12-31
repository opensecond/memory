//! Space-isolated zero-LLM Iterative 2-Hop Bridge-Entity Retriever (`IterativeBridgeRetriever`).
//!
//! Solves classic 2-hop and 3-hop reasoning chains where the query mentions entity/object `A`,
//! Hop-1 finds a focused sentence linking `A` to bridge entity `B` (e.g. `"John picked up the
//! football."`), and the final answer lives in a separate memory mentioning `B` without `A`
//! (e.g. `"John went to the garden."`).
//!
//! Unlike whole-document entity graphs that get diluted by dozens of unrelated entities in a long
//! transcript, [`IterativeBridgeRetriever`] first zooms into the exact 320-character sentence
//! window where the query matched inside each top seed fact, extracts ONLY the novel bridge
//! entities right next to the query anchor, and executes a Space-isolated Hop-2 FTS search through
//! [`StoreView`] (inheriting strict Space isolation and tombstone scrubbing automatically).

use std::collections::{BTreeMap, BTreeSet};

use crate::error::MemoryError;
use crate::pipeline::chunking::extract_focused_passage;
use crate::pipeline::context::{
    Candidate, RecallContext, RetrieverOutput, RetrieverStage, SignalKind, StoreView,
};
use crate::pipeline::retrievers::Retriever;

/// Zero-LLM Space-isolated Iterative 2-Hop Bridge-Entity expander (`RetrieverStage::Expansion`).
#[derive(Debug, Clone)]
pub struct IterativeBridgeRetriever {
    /// Maximum top primary seeds inspected for bridge entities (default `3`).
    pub max_seeds: usize,
    /// Focused sentence window around the query match inside each seed fact (default `320`).
    pub sentence_window_chars: usize,
    /// Maximum novel bridge entities extracted per query (default `4`).
    pub max_bridge_entities: usize,
    /// Maximum Hop-2 candidates returned per bridge entity (default `8`).
    pub hop2_limit_per_entity: usize,
    /// Score multiplier scaling Hop-2 bridge hits relative to primary lexical/semantic signals
    /// (default `0.58`).
    pub output_scale: f64,
}

impl Default for IterativeBridgeRetriever {
    fn default() -> Self {
        Self {
            max_seeds: 3,
            sentence_window_chars: 320,
            max_bridge_entities: 3,
            hop2_limit_per_entity: 24,
            output_scale: 0.52,
        }
    }
}

impl Retriever for IterativeBridgeRetriever {
    fn id(&self) -> &'static str {
        "iterative_bridge"
    }

    fn description(&self) -> &'static str {
        "Zero-LLM focused 2-hop bridge-entity retriever (Query -> Hop-1 sentence -> Bridge Entity -> Temporal-aware Hop-2 recall)"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Expansion
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Graph
    }

    #[allow(clippy::too_many_lines)]
    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        if ctx.graph_hops == 0 || seeds.is_empty() || ctx.query.trim().is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: self.id().to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let query_lower_terms: BTreeSet<String> = ctx
            .query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.len() >= 2)
            .map(str::to_lowercase)
            .collect();
        let seed_set: BTreeSet<&str> = seeds.iter().map(|(id, _)| id.as_str()).collect();
        let total_active = store.list_active_facts(ctx.space)?.len().max(1);

        // 1. Zoom into the exact query-matched sentence inside the top-K seeds and extract novel
        //    bridge entities weighted by same-sentence proximity to the query anchor, excluding
        //    recurring dialogue speaker labels (`Speaker: ...`).
        let mut bridge_scores: BTreeMap<String, (f64, i64)> = BTreeMap::new();
        for (rank, (seed_id, seed_energy)) in seeds.iter().take(self.max_seeds).enumerate() {
            let Some(fact) = store.get_fact(ctx.space, seed_id)? else {
                continue;
            };
            let speaker_labels = collect_dialogue_speaker_labels(&fact.value);
            let focused =
                extract_focused_passage(ctx.query, &fact.value, self.sentence_window_chars);
            let bridges =
                extract_novel_bridge_entities(&focused, &query_lower_terms, &speaker_labels);
            #[allow(clippy::cast_precision_loss)]
            let rank_weight = 1.0 / (1.0 + 0.35 * rank as f64);
            let energy = seed_energy.clamp(0.1, 1.5) * rank_weight;
            for (entity, prox) in bridges {
                let entry = bridge_scores
                    .entry(entity)
                    .or_insert((0.0, fact.updated_at));
                entry.0 += energy * prox;
                if fact.updated_at > entry.1 {
                    entry.1 = fact.updated_at;
                }
            }
        }

        if bridge_scores.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: self.id().to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let mut top_bridges: Vec<(String, f64, i64)> = bridge_scores
            .into_iter()
            .map(|(e, (w, ts))| (e, w, ts))
            .collect();
        top_bridges.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_bridges.truncate(self.max_bridge_entities);

        // 2. Execute Space-isolated Hop-2 recall for each selective bridge entity (skipping
        //    ubiquitous entities appearing in >72% of all facts when the corpus has >=8 facts).
        let mut hop2_scores: BTreeMap<String, f64> = BTreeMap::new();
        for (entity, b_weight, seed_ts) in &top_bridges {
            let mut hits = store.fts_search(ctx.space, entity, ctx.include_superseded)?;
            #[allow(clippy::cast_precision_loss)]
            let doc_freq_ratio = hits.len() as f64 / total_active as f64;
            if total_active >= 8 && doc_freq_ratio > 0.72 {
                continue;
            }
            hits.truncate(self.hop2_limit_per_entity);
            if hits.is_empty() {
                continue;
            }
            let max_raw = hits
                .iter()
                .map(|(_, s)| *s)
                .fold(0.0_f64, f64::max)
                .max(1e-6);

            // Inspect timestamps of Hop-2 candidates to reward causal temporal continuation
            // (facts at or after the seed timestamp, especially recent state transitions).
            let mut enriched: Vec<(String, f64, i64)> = Vec::with_capacity(hits.len());
            let mut max_ts = i64::MIN;
            let mut min_ts = i64::MAX;
            for (fid, raw) in hits {
                if seed_set.contains(fid.as_str()) {
                    continue;
                }
                let ts = store.get_fact(ctx.space, &fid)?.map_or(0, |f| f.updated_at);
                if ts > max_ts {
                    max_ts = ts;
                }
                if ts < min_ts {
                    min_ts = ts;
                }
                enriched.push((fid, raw, ts));
            }
            let ts_span = (max_ts.saturating_sub(min_ts)).max(1);

            for (rank, (fid, raw, ts)) in enriched.into_iter().enumerate() {
                #[allow(clippy::cast_precision_loss)]
                let rank_decay = 1.0 / (1.0 + 0.08 * rank as f64);
                let norm = (raw / max_raw).clamp(0.25, 1.0);
                #[allow(clippy::cast_precision_loss)]
                let recency = ((ts.saturating_sub(min_ts)) as f64 / ts_span as f64).clamp(0.0, 1.0);
                let temporal_boost = if ts >= *seed_ts {
                    1.0 + 0.45 * recency
                } else {
                    0.75 + 0.25 * recency
                };
                let cand_score = (norm
                    * rank_decay
                    * temporal_boost
                    * b_weight.clamp(0.45, 1.1)
                    * self.output_scale)
                    .clamp(0.05, 0.58);
                hop2_scores
                    .entry(fid)
                    .and_modify(|existing| {
                        if cand_score > *existing {
                            *existing = cand_score;
                        }
                    })
                    .or_insert(cand_score);
            }
        }

        let mut candidates: Vec<Candidate> = hop2_scores
            .into_iter()
            .map(|(fact_id, score)| Candidate {
                fact_id,
                score,
                raw_score: Some(score),
                signal: SignalKind::Graph,
            })
            .collect();
        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.fact_id.cmp(&b.fact_id))
        });
        candidates.truncate(12);

        Ok(RetrieverOutput {
            retriever_id: self.id().to_owned(),
            signal: SignalKind::Graph,
            candidates,
            used_embeddings: false,
        })
    }
}

/// Extracts salient novel 2-hop bridge entities from `text` by zooming into the
/// `window_chars`-character sentence window around `query` and filtering out recurring
/// dialogue speaker labels (`Speaker: ...`) and terms already present in `query`.
#[must_use]
pub fn extract_bridge_entities_from_passage(
    query: &str,
    text: &str,
    window_chars: usize,
) -> Vec<String> {
    if query.trim().is_empty() || text.trim().is_empty() {
        return Vec::new();
    }
    let query_lower_terms: BTreeSet<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(str::to_lowercase)
        .collect();
    let speaker_labels = collect_dialogue_speaker_labels(text);
    let focused = extract_focused_passage(query, text, window_chars.max(120));
    extract_novel_bridge_entities(&focused, &query_lower_terms, &speaker_labels)
        .into_iter()
        .map(|(entity, _)| entity)
        .collect()
}

/// Collects lowercase speaker prefixes (`"caroline"`, `"melanie"`, etc.) that appear repeatedly
/// as turn labels (`Speaker: ...`) in a chat transcript so dialogue participants are not mistaken
/// for selective 2-hop bridge entities.
fn collect_dialogue_speaker_labels(text: &str) -> BTreeSet<String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let after_role = trimmed
            .strip_prefix("user:")
            .or_else(|| trimmed.strip_prefix("assistant:"))
            .map_or(trimmed, str::trim);
        if let Some((prefix, _rest)) = after_role.split_once(':') {
            let p = prefix.trim();
            if !p.is_empty()
                && p.len() <= 24
                && p.split_whitespace().count() <= 2
                && p.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '-')
            {
                for w in p.split_whitespace() {
                    if w.len() >= 3 {
                        *counts.entry(w.to_lowercase()).or_insert(0) += 1;
                    }
                }
            }
        }
    }
    counts
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .map(|(k, _)| k)
        .collect()
}

/// Extracts salient novel bridge entities (proper nouns / named actors / IDs) from a short
/// query-matched sentence window, weighted by same-sentence proximity to query terms.
#[allow(clippy::too_many_lines)]
fn extract_novel_bridge_entities(
    focused_window: &str,
    query_lower_terms: &BTreeSet<String>,
    speaker_labels: &BTreeSet<String>,
) -> Vec<(String, f64)> {
    const EXCLUDED: &[&str] = &[
        "the",
        "this",
        "that",
        "these",
        "those",
        "there",
        "here",
        "where",
        "when",
        "what",
        "which",
        "who",
        "whom",
        "whose",
        "why",
        "how",
        "user",
        "assistant",
        "system",
        "date",
        "memory",
        "session",
        "part",
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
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
        "yes",
        "no",
        "well",
        "also",
        "then",
        "after",
        "before",
        "later",
        "today",
        "yesterday",
        "tomorrow",
        "because",
        "while",
        "about",
        "some",
        "many",
        "most",
        "much",
        "very",
        "just",
        "only",
        "still",
        "even",
        "such",
        "however",
        "therefore",
        "although",
        "actually",
        "really",
        "maybe",
        "please",
        "thanks",
        "hello",
        "hi",
        "hey",
        "okay",
        "sure",
        "great",
        "good",
        "nice",
        "they",
        "them",
        "their",
        "she",
        "her",
        "his",
        "him",
        "our",
        "your",
        "you",
        "and",
        "but",
        "for",
        "with",
        "from",
    ];

    let mut weights: BTreeMap<String, f64> = BTreeMap::new();
    for sentence in focused_window.split(['.', '!', '?', '\n']) {
        let trimmed = sentence.trim();
        if trimmed.is_empty() {
            continue;
        }
        let body = trimmed
            .strip_prefix("user:")
            .or_else(|| trimmed.strip_prefix("assistant:"))
            .unwrap_or(trimmed);

        let tokens: Vec<&str> = body.split_whitespace().collect();
        let has_query_anchor = tokens.iter().any(|t| {
            let low = t
                .trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase();
            low.len() >= 3 && query_lower_terms.contains(&low)
        });
        let sent_mult = if has_query_anchor { 3.0 } else { 0.45 };

        for raw_tok in tokens {
            let clean =
                raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            if clean.len() < 3 {
                continue;
            }
            let first = clean.chars().next();
            let is_capitalized = first.is_some_and(char::is_uppercase);
            let has_digit_code =
                clean.chars().any(|c| c.is_ascii_digit()) && clean.chars().any(char::is_alphabetic);
            if !is_capitalized && !has_digit_code {
                continue;
            }
            let lower = clean.to_lowercase();
            if query_lower_terms.contains(&lower)
                || speaker_labels.contains(&lower)
                || EXCLUDED.contains(&lower.as_str())
            {
                continue;
            }
            *weights.entry(clean.to_owned()).or_insert(0.0) += sent_mult;
        }
    }

    let mut ranked: Vec<(String, f64)> = weights.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(4);
    ranked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_bridge_actor_from_focused_sentence_excluding_query_terms() {
        let q: BTreeSet<String> = ["where", "is", "the", "football"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let bridges = extract_novel_bridge_entities(
            "Rouen cathedral stood quiet. Daniel picked up the football in the hallway.",
            &q,
            &BTreeSet::new(),
        );
        assert_eq!(bridges.first().map(|(e, _)| e.as_str()), Some("Daniel"));
    }

    #[test]
    fn speaker_labels_are_excluded_from_bridge_entities() {
        let speakers = collect_dialogue_speaker_labels(
            "user: Caroline: I bought a bike.\nassistant: Melanie: Nice!\nuser: Caroline: Thanks.",
        );
        assert!(speakers.contains("caroline"));
        let q: BTreeSet<String> = ["bike"].into_iter().map(str::to_owned).collect();
        let bridges = extract_novel_bridge_entities(
            "Caroline: I bought a bike from Trek yesterday.",
            &q,
            &speakers,
        );
        assert_eq!(bridges.first().map(|(e, _)| e.as_str()), Some("Trek"));
    }
}
