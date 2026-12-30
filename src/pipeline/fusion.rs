//! [`FusionPolicy`] plugin trait and built-in candidate fusion strategies
//! (`AdaptiveHybridFusion` and `WeightedRrfFusion`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::error::MemoryError;
use crate::pipeline::context::{RecallContext, RetrieverOutput, SignalKind, StoreView};
use crate::pipeline::intent::classify_query_intent;
use crate::types::{FactStatus, RecallHit};

/// Plug-and-play rank/score fusion strategy combining outputs from all active retrievers
/// with FSRS-5 retention and pin weighting.
pub trait FusionPolicy: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"adaptive_hybrid"`, `"weighted_rrf"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::pipeline::PipelineManifest`].
    fn description(&self) -> &str;

    /// Fuses multi-retriever candidate sets into a ranked list of [`RecallHit`]s.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on storage lookup failure.
    fn fuse(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        outputs: &[RetrieverOutput],
    ) -> Result<Vec<RecallHit>, MemoryError>;
}

/// Default adaptive linear fusion preserving exact lexical needle fidelity while seamlessly
/// integrating semantic embeddings, graph spreading activation, custom subsystems, and FSRS-5
/// retention decay.
#[derive(Debug, Clone)]
pub struct AdaptiveHybridFusion {
    /// Weight on lexical (`SignalKind::Lexical`) scores.
    pub lexical_weight: f64,
    /// Weight on dense semantic (`SignalKind::Semantic`) scores when embeddings are present.
    pub semantic_weight: f64,
    /// Weight on graph activation (`SignalKind::Graph`) scores.
    pub graph_weight: f64,
    /// Weight on custom subsystem (`SignalKind::Custom`) scores.
    pub custom_weight: f64,
    /// Minimum cosine similarity required for a semantic-only hit to become a candidate.
    pub min_semantic_candidate: f64,
    /// Base multiplier for FSRS-5 retention weighting (`retention_base + retention_slope * r`).
    pub retention_base: f64,
    /// Slope multiplier for FSRS-5 retrievability `r`.
    pub retention_slope: f64,
    /// Additive bonus for pinned facts.
    pub pin_bonus: f64,
    /// Enable bilingual intent-aware weighting for temporal/update, preference/persona, and
    /// multi-hop/summary queries (default `true`).
    pub use_intent_routing: bool,
}

impl Default for AdaptiveHybridFusion {
    fn default() -> Self {
        Self {
            lexical_weight: 1.0,
            semantic_weight: 1.05,
            graph_weight: 0.35,
            custom_weight: 0.42,
            min_semantic_candidate: 0.40,
            retention_base: 0.88,
            retention_slope: 0.12,
            pin_bonus: 0.10,
            use_intent_routing: true,
        }
    }
}

/// Extracts optional 4-digit year and 2-digit month hints (`"YYYY"`, `"YYYY-MM"`) mentioned in a
/// natural-language query so temporal/as-of-date queries align cleanly with dated memory facts.
fn extract_query_date_hints(query: &str) -> (Vec<String>, Vec<String>) {
    const MONTHS: &[(&str, &str)] = &[
        ("january", "01"),
        ("february", "02"),
        ("march", "03"),
        ("april", "04"),
        ("may", "05"),
        ("june", "06"),
        ("july", "07"),
        ("august", "08"),
        ("september", "09"),
        ("october", "10"),
        ("november", "11"),
        ("december", "12"),
        ("jan ", "01"),
        ("feb ", "02"),
        ("mar ", "03"),
        ("apr ", "04"),
        ("jun ", "06"),
        ("jul ", "07"),
        ("aug ", "08"),
        ("sep ", "09"),
        ("sept ", "09"),
        ("oct ", "10"),
        ("nov ", "11"),
        ("dec ", "12"),
    ];

    let mut years = Vec::new();
    let mut year_months = Vec::new();
    let lower = query.to_ascii_lowercase();

    let mut months_found: Vec<&'static str> = Vec::new();
    for (name, num) in MONTHS {
        if lower.contains(name) && !months_found.contains(num) {
            months_found.push(num);
        }
    }

    for tok in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok.len() == 4
            && let Ok(yr) = tok.parse::<u16>()
            && (1990..=2099).contains(&yr)
        {
            let y = tok.to_owned();
            if !years.contains(&y) {
                for m in &months_found {
                    year_months.push(format!("{y}-{m}"));
                }
                years.push(y);
            }
        }
    }
    (years, year_months)
}

fn temporal_date_bonus(
    fact_title: &str,
    fact_value: &str,
    years: &[String],
    year_months: &[String],
) -> f64 {
    if years.is_empty() {
        return 0.0;
    }
    let header_end = fact_value
        .char_indices()
        .nth(180)
        .map_or(fact_value.len(), |(idx, _)| idx);
    let prefix = &fact_value[..header_end];
    for ym in year_months {
        if fact_title.contains(ym.as_str()) || prefix.contains(ym.as_str()) {
            return 0.34;
        }
    }
    for y in years {
        if fact_title.contains(y.as_str()) || prefix.contains(y.as_str()) {
            return 0.22;
        }
    }
    0.0
}

impl FusionPolicy for AdaptiveHybridFusion {
    fn id(&self) -> &'static str {
        "adaptive_hybrid"
    }

    fn description(&self) -> &'static str {
        "Adaptive lexical + semantic + graph + custom score fusion with FSRS-5 retention weighting"
    }

    #[allow(clippy::too_many_lines)]
    fn fuse(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        outputs: &[RetrieverOutput],
    ) -> Result<Vec<RecallHit>, MemoryError> {
        let mut lexical_hits: BTreeMap<String, Vec<(f64, Option<f64>)>> = BTreeMap::new();
        let mut embedding_scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut graph_scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut custom_scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut candidate_ids: BTreeSet<String> = BTreeSet::new();
        let mut used_embeddings = false;
        let lexical_retriever_count = outputs
            .iter()
            .filter(|o| o.signal == SignalKind::Lexical)
            .count()
            .max(1);

        for out in outputs {
            if out.used_embeddings {
                used_embeddings = true;
            }
            for cand in &out.candidates {
                match cand.signal {
                    SignalKind::Lexical => {
                        lexical_hits
                            .entry(cand.fact_id.clone())
                            .or_default()
                            .push((cand.score.max(0.0), cand.raw_score));
                        candidate_ids.insert(cand.fact_id.clone());
                    }
                    SignalKind::Semantic => {
                        let entry = embedding_scores
                            .entry(cand.fact_id.clone())
                            .or_insert(f64::NEG_INFINITY);
                        if cand.score > *entry {
                            *entry = cand.score;
                        }
                        if cand.score >= self.min_semantic_candidate {
                            candidate_ids.insert(cand.fact_id.clone());
                        }
                    }
                    SignalKind::Graph => {
                        let entry = graph_scores.entry(cand.fact_id.clone()).or_insert(0.0);
                        if cand.score > *entry {
                            *entry = cand.score;
                        }
                        candidate_ids.insert(cand.fact_id.clone());
                    }
                    SignalKind::Custom => {
                        let entry = custom_scores.entry(cand.fact_id.clone()).or_insert(0.0);
                        *entry += cand.score.max(0.0);
                        candidate_ids.insert(cand.fact_id.clone());
                    }
                }
            }
        }

        // Combine lexical scores: exact identity when 1 lexical retriever is active;
        // when multiple lexical retrievers (e.g. FTS5 + Okapi BM25) cooperate, blend by
        // max + mean + agreement while granting a confidence boost to strong exact-IDF hits.
        let mut lexical_scores: BTreeMap<String, f64> = BTreeMap::new();
        for (fid, mut vals) in lexical_hits {
            vals.sort_by(|a, b| b.0.total_cmp(&a.0));
            let top = vals[0].0;
            let max_raw = vals.iter().filter_map(|(_, r)| *r).fold(0.0_f64, f64::max);
            let blended = if lexical_retriever_count == 1 {
                top
            } else {
                #[allow(clippy::cast_precision_loss)]
                let mean =
                    vals.iter().map(|(s, _)| *s).sum::<f64>() / (lexical_retriever_count as f64);
                let agree_bonus = if vals.len() >= 2 {
                    0.14 * vals[1].0
                } else {
                    0.0
                };
                let raw_bonus = if max_raw >= 5.0 {
                    ((max_raw - 5.0) / (16.0 + max_raw)).clamp(0.0, 0.45)
                } else {
                    0.0
                };
                (0.60 * top + 0.40 * mean + agree_bonus + raw_bonus).min(1.65)
            };
            lexical_scores.insert(fid, blended);
        }

        // If query is empty and no retriever emitted candidates, list most recent active facts.
        if ctx.query.is_empty() && candidate_ids.is_empty() {
            for id in store.recent_fact_ids(ctx.space, ctx.limit, ctx.include_superseded)? {
                candidate_ids.insert(id);
            }
        }

        let intent = classify_query_intent(ctx.query);
        let (query_years, query_year_months) = extract_query_date_hints(ctx.query);
        let (eff_ret_base, eff_ret_slope, eff_graph_weight, eff_custom_weight) =
            if self.use_intent_routing {
                let (rb, rs) = if intent.temporal_or_update {
                    (0.68, 0.32)
                } else {
                    (self.retention_base, self.retention_slope)
                };
                let gw = if intent.multihop_or_summary {
                    self.graph_weight * 1.55
                } else {
                    self.graph_weight
                };
                let cw = if intent.preference_or_persona {
                    self.custom_weight * 2.0
                } else if intent.multihop_or_summary || intent.temporal_or_update {
                    self.custom_weight * 1.25
                } else {
                    self.custom_weight
                };
                (rb, rs, gw, cw)
            } else {
                (
                    self.retention_base,
                    self.retention_slope,
                    self.graph_weight,
                    self.custom_weight,
                )
            };

        let mut hits = Vec::with_capacity(candidate_ids.len());
        for id in candidate_ids {
            let Some(fact) = store.get_fact(ctx.space, &id)? else {
                continue;
            };
            if !ctx.include_superseded
                && !matches!(fact.status, FactStatus::Active | FactStatus::Contested)
            {
                continue;
            }
            let lex = lexical_scores.get(&id).copied().unwrap_or(0.0);
            let emb = embedding_scores.get(&id).copied();
            let graph_act = graph_scores.get(&id).copied().unwrap_or(0.0);
            let custom = custom_scores.get(&id).copied().unwrap_or(0.0);
            let (r, health) = store.retention_for(ctx.space, &id, ctx.now_secs)?;

            let retention_weight = eff_ret_base + eff_ret_slope * r.unwrap_or(0.8);
            let emb_contrib = emb.unwrap_or(0.0).max(0.0)
                * if used_embeddings {
                    self.semantic_weight
                } else {
                    0.0
                };
            let date_bonus = if self.use_intent_routing {
                temporal_date_bonus(&fact.title, &fact.value, &query_years, &query_year_months)
            } else {
                0.0
            };
            let base = lex * self.lexical_weight
                + emb_contrib
                + graph_act * eff_graph_weight
                + custom * eff_custom_weight
                + date_bonus
                + if ctx.query.is_empty() { 0.1 } else { 0.0 };
            let pin = if fact.pinned { self.pin_bonus } else { 0.0 };
            let final_score = (base + pin) * retention_weight;

            hits.push(RecallHit {
                fact,
                score: final_score,
                lexical_score: lex,
                graph_activation: graph_act,
                embedding_score: emb,
                retrievability: r,
                health,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.fact.updated_at.cmp(&a.fact.updated_at))
                .then_with(|| a.fact.id.cmp(&b.fact.id))
        });
        Ok(hits)
    }
}

/// Rank-based Reciprocal Rank Fusion (`sum_i weight_i / (k + rank_i)`) across all active
/// retrievers — useful for A/B testing rank fusion against [`AdaptiveHybridFusion`].
#[derive(Debug, Clone)]
pub struct WeightedRrfFusion {
    /// RRF smoothing constant (default `60.0`).
    pub k: f64,
    /// Optional per-retriever-ID weights (unlisted retrievers default to `1.0`).
    pub weights: BTreeMap<String, f64>,
    /// Minimum cosine similarity required for semantic-only hits to enter RRF.
    pub min_semantic_candidate: f64,
}

impl Default for WeightedRrfFusion {
    fn default() -> Self {
        Self {
            k: 60.0,
            weights: BTreeMap::new(),
            min_semantic_candidate: 0.40,
        }
    }
}

impl WeightedRrfFusion {
    /// Sets a custom weight for `retriever_id`.
    #[must_use]
    pub fn with_weight(mut self, retriever_id: impl Into<String>, weight: f64) -> Self {
        self.weights.insert(retriever_id.into(), weight);
        self
    }
}

impl FusionPolicy for WeightedRrfFusion {
    fn id(&self) -> &'static str {
        "weighted_rrf"
    }

    fn description(&self) -> &'static str {
        "Reciprocal Rank Fusion across all active retrievers with configurable per-subsystem weights"
    }

    fn fuse(
        &self,
        ctx: &RecallContext<'_>,
        store: &dyn StoreView,
        outputs: &[RetrieverOutput],
    ) -> Result<Vec<RecallHit>, MemoryError> {
        let mut rrf_scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut lexical_scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut embedding_scores: BTreeMap<String, f64> = BTreeMap::new();
        let mut graph_scores: BTreeMap<String, f64> = BTreeMap::new();

        for out in outputs {
            let weight = self.weights.get(&out.retriever_id).copied().unwrap_or(1.0);
            let mut ranked: Vec<(&str, f64, SignalKind)> = out
                .candidates
                .iter()
                .filter(|c| {
                    c.signal != SignalKind::Semantic || c.score >= self.min_semantic_candidate
                })
                .map(|c| (c.fact_id.as_str(), c.score, c.signal))
                .collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

            for (idx, (fact_id, score, signal)) in ranked.into_iter().enumerate() {
                #[allow(clippy::cast_precision_loss)]
                let contrib = weight / (self.k + (idx as f64) + 1.0);
                *rrf_scores.entry(fact_id.to_owned()).or_insert(0.0) += contrib;
                match signal {
                    SignalKind::Lexical => {
                        lexical_scores.entry(fact_id.to_owned()).or_insert(score);
                    }
                    SignalKind::Semantic => {
                        embedding_scores.entry(fact_id.to_owned()).or_insert(score);
                    }
                    SignalKind::Graph => {
                        graph_scores.entry(fact_id.to_owned()).or_insert(score);
                    }
                    SignalKind::Custom => {}
                }
            }
        }

        if ctx.query.is_empty() && rrf_scores.is_empty() {
            for id in store.recent_fact_ids(ctx.space, ctx.limit, ctx.include_superseded)? {
                rrf_scores.insert(id, 0.01);
            }
        }

        let mut hits = Vec::with_capacity(rrf_scores.len());
        for (id, score) in rrf_scores {
            let Some(fact) = store.get_fact(ctx.space, &id)? else {
                continue;
            };
            if !ctx.include_superseded
                && !matches!(fact.status, FactStatus::Active | FactStatus::Contested)
            {
                continue;
            }
            let (r, health) = store.retention_for(ctx.space, &id, ctx.now_secs)?;
            hits.push(RecallHit {
                fact,
                score,
                lexical_score: lexical_scores.get(&id).copied().unwrap_or(0.0),
                graph_activation: graph_scores.get(&id).copied().unwrap_or(0.0),
                embedding_score: embedding_scores.get(&id).copied(),
                retrievability: r,
                health,
            });
        }

        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.fact.updated_at.cmp(&a.fact.updated_at))
                .then_with(|| a.fact.id.cmp(&b.fact.id))
        });
        Ok(hits)
    }
}
