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

use opensecond_memory_sdk::chunking::extract_focused_passage;
use opensecond_memory_sdk::context::{
    Candidate, RecallContext, RetrieverOutput, RetrieverStage, SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::Retriever;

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

        // 3. Optional Hop-3 expansion on explicit multi-hop relational chains
        //    (e.g. "country of citizenship of the spouse of the author of Our Mutual Friend"):
        //    extract novel bridge entities from the top 2 Hop-2 passages and run one final
        //    Space-isolated FTS lookup, rewarding the newest chronological mention.
        let intent = opensecond_memory_sdk::intent::classify_query_intent(ctx.query);
        if intent.is_multi_hop_chain && !candidates.is_empty() {
            let mut visited_ids: BTreeSet<String> = seed_set
                .iter()
                .map(|s| (*s).to_owned())
                .chain(candidates.iter().map(|c| c.fact_id.clone()))
                .collect();
            let mut seen_terms = query_lower_terms.clone();
            for (ent, _, _) in &top_bridges {
                for tok in ent.split(|c: char| !c.is_alphanumeric()) {
                    if tok.len() >= 2 {
                        seen_terms.insert(tok.to_lowercase());
                    }
                }
            }
            let mut hop3_entities: BTreeMap<String, f64> = BTreeMap::new();
            for hop2 in candidates.iter().take(2) {
                let Some(fact) = store.get_fact(ctx.space, &hop2.fact_id)? else {
                    continue;
                };
                let speakers = collect_dialogue_speaker_labels(&fact.value);
                // Focus around the Hop-2 bridge entity if present, else the query.
                let anchor = top_bridges
                    .first()
                    .map_or(ctx.query, |(e, _, _)| e.as_str());
                let focused =
                    extract_focused_passage(anchor, &fact.value, self.sentence_window_chars);
                for (ent, prox) in extract_novel_bridge_entities(&focused, &seen_terms, &speakers) {
                    *hop3_entities.entry(ent).or_insert(0.0) += hop2.score * prox;
                }
            }
            let mut top_h3: Vec<(String, f64)> = hop3_entities.into_iter().collect();
            top_h3.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            top_h3.truncate(2);

            let mut hop3_cands: BTreeMap<String, f64> = BTreeMap::new();
            for (ent, _) in &top_h3 {
                let mut hits = store.fts_search(ctx.space, ent, ctx.include_superseded)?;
                #[allow(clippy::cast_precision_loss)]
                if total_active >= 8 && (hits.len() as f64 / total_active as f64) > 0.65 {
                    continue;
                }
                hits.truncate(12);
                let mut enriched = Vec::new();
                let mut max_ts = i64::MIN;
                let mut min_ts = i64::MAX;
                for (fid, raw) in hits {
                    if visited_ids.contains(&fid) {
                        continue;
                    }
                    let ts = store.get_fact(ctx.space, &fid)?.map_or(0, |f| f.updated_at);
                    max_ts = max_ts.max(ts);
                    min_ts = min_ts.min(ts);
                    enriched.push((fid, raw, ts));
                }
                let span = (max_ts.saturating_sub(min_ts)).max(1);
                for (rank, (fid, _, ts)) in enriched.into_iter().enumerate() {
                    #[allow(clippy::cast_precision_loss)]
                    let recency =
                        ((ts.saturating_sub(min_ts)) as f64 / span as f64).clamp(0.0, 1.0);
                    #[allow(clippy::cast_precision_loss)]
                    let rank_decay = 1.0 / (1.0 + 0.10 * rank as f64);
                    let sc = (0.30 * rank_decay * (0.65 + 0.55 * recency)).clamp(0.06, 0.48);
                    hop3_cands
                        .entry(fid)
                        .and_modify(|e| {
                            if sc > *e {
                                *e = sc;
                            }
                        })
                        .or_insert(sc);
                }
            }
            for (fact_id, score) in hop3_cands {
                if visited_ids.insert(fact_id.clone()) {
                    candidates.push(Candidate {
                        fact_id,
                        score,
                        raw_score: Some(score),
                        signal: SignalKind::Graph,
                    });
                }
            }
            candidates.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.fact_id.cmp(&b.fact_id))
            });
        }
        candidates.truncate(14);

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
    const RELATIONAL_OBJECT_PREFIXES: &[&str] = &[
        "sport of ",
        "religion of ",
        "citizen of ",
        "capital of ",
        "origin of ",
        "country of ",
        "city of ",
        "born in ",
        "died in ",
        "passed away in ",
        "married to ",
        "spouse of ",
        "authored by ",
        "written by ",
        "founded by ",
        "educated at ",
        "educated is ",
        "affiliated with ",
        "member of ",
        "plays ",
    ];

    // First pass: identify sentences that directly anchor on selective query terms so dense
    // multi-fact lists (e.g. numbered facts in one chunk) do not leak unrelated neighboring lines
    // as false bridge entities.
    let parsed_sentences: Vec<(&str, bool)> = focused_window
        .split(['.', '!', '?', '\n'])
        .filter_map(|sentence| {
            let trimmed = sentence.trim();
            if trimmed.is_empty() {
                return None;
            }
            let body = trimmed
                .strip_prefix("user:")
                .or_else(|| trimmed.strip_prefix("assistant:"))
                .unwrap_or(trimmed);
            let anchor_hits = body
                .split_whitespace()
                .filter(|t| {
                    let low = t
                        .trim_matches(|c: char| !c.is_alphanumeric())
                        .to_lowercase();
                    low.len() >= 3
                        && query_lower_terms.contains(&low)
                        && !EXCLUDED.contains(&low.as_str())
                })
                .count();
            Some((body, anchor_hits > 0))
        })
        .collect();

    let any_anchored = parsed_sentences.iter().any(|(_, anchored)| *anchored);

    let mut weights: BTreeMap<String, f64> = BTreeMap::new();
    for (body, has_query_anchor) in parsed_sentences {
        if any_anchored && !has_query_anchor {
            continue;
        }
        let sent_mult = if has_query_anchor { 3.0 } else { 0.45 };

        // 1. Extract multi-word capitalized phrases and individual proper nouns / IDs.
        let tokens: Vec<&str> = body.split_whitespace().collect();
        let mut phrase_buf: Vec<&str> = Vec::new();
        let flush_phrase = |buf: &mut Vec<&str>, weights: &mut BTreeMap<String, f64>| {
            if buf.len() >= 2 {
                let joined = buf.join(" ");
                let low = joined.to_lowercase();
                if !EXCLUDED.contains(&low.as_str()) {
                    *weights.entry(joined).or_insert(0.0) += sent_mult * 1.45;
                }
            }
            buf.clear();
        };

        for raw_tok in &tokens {
            let clean =
                raw_tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            if clean.len() < 3 {
                flush_phrase(&mut phrase_buf, &mut weights);
                continue;
            }
            let first = clean.chars().next();
            let is_capitalized = first.is_some_and(char::is_uppercase);
            let has_digit_code =
                clean.chars().any(|c| c.is_ascii_digit()) && clean.chars().any(char::is_alphabetic);
            if !is_capitalized && !has_digit_code {
                flush_phrase(&mut phrase_buf, &mut weights);
                continue;
            }
            let lower = clean.to_lowercase();
            if query_lower_terms.contains(&lower)
                || speaker_labels.contains(&lower)
                || EXCLUDED.contains(&lower.as_str())
            {
                flush_phrase(&mut phrase_buf, &mut weights);
                continue;
            }
            phrase_buf.push(clean);
            *weights.entry(clean.to_owned()).or_insert(0.0) += sent_mult;
        }
        flush_phrase(&mut phrase_buf, &mut weights);

        // 2. Inside anchor-matched relational sentences, also extract lowercase bridge objects
        //    (e.g. "associated with the sport of baseball" -> "baseball",
        //     "sport of association football" -> "association football").
        if has_query_anchor {
            let low_body = body.to_lowercase();
            for pat in RELATIONAL_OBJECT_PREFIXES {
                if let Some(pos) = low_body.find(pat) {
                    let rest = low_body[pos + pat.len()..].trim();
                    let obj_words: Vec<&str> = rest
                        .split_whitespace()
                        .take(3)
                        .map(|w| {
                            w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                        })
                        .take_while(|w| {
                            !w.is_empty()
                                && !matches!(
                                    *w,
                                    "and" | "or" | "in" | "at" | "on" | "for" | "with" | "who"
                                )
                        })
                        .collect();
                    if !obj_words.is_empty() {
                        let phrase = obj_words.join(" ");
                        if phrase.len() >= 3
                            && !query_lower_terms.contains(&phrase)
                            && !EXCLUDED.contains(&phrase.as_str())
                        {
                            *weights.entry(phrase).or_insert(0.0) += sent_mult * 1.5;
                        }
                    }
                }
            }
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

    #[test]
    fn extracts_lowercase_relational_bridge_ignoring_unanchored_lines() {
        let q: BTreeSet<String> = ["which", "country", "sport", "steve", "sax"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let bridges = extract_novel_bridge_entities(
            "34. Chanel was founded by Andy Warhol.\n\
             35. Steve Sax is associated with the sport of baseball.\n\
             36. Hines Ward plays for Pittsburgh.",
            &q,
            &BTreeSet::new(),
        );
        assert_eq!(bridges.first().map(|(e, _)| e.as_str()), Some("baseball"));
        assert!(
            !bridges.iter().any(|(e, _)| e == "Chanel" || e == "Hines"),
            "unrelated numbered facts must not leak as bridges: {bridges:?}"
        );
    }
}
