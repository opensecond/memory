//! Stage-2 async HTTP cross-encoder [`HttpReranker`] (ported from ADR 0052).
//!
//! Designed so a neural cross-encoder reranker (`llama.cpp --reranking`, Cohere, Jina, TEI
//! `/v1/rerank`) drops straight into Stage 2 without touching retrieval, fusion, storage, or MCP.

use std::fmt;
use std::time::Duration;

use opensecond_memory_sdk::chunking::extract_focused_passage;
use opensecond_memory_sdk::error::MemoryError;
pub use opensecond_memory_sdk::traits::{PassThroughReranker, Reranker};
use opensecond_memory_sdk::types::RecallHit;
use serde_json::{Value, json};

/// Configuration for an `OpenAI` / `llama.cpp` / Jina / Cohere compatible `/v1/rerank` endpoint.
#[derive(Debug, Clone)]
pub struct RerankConfig {
    /// Base or full rerank endpoint URL (e.g. `http://127.0.0.1:8797` or `.../v1/rerank`).
    pub url: String,
    /// Optional model identifier forwarded in the JSON body.
    pub model: Option<String>,
    /// Optional bearer token for hosted reranker APIs.
    pub api_key: Option<String>,
    /// Maximum fused candidates sent to the cross-encoder (default `30`).
    pub max_candidates: usize,
}

impl RerankConfig {
    /// Creates a [`RerankConfig`] for a local or remote rerank endpoint.
    pub fn new(url: impl Into<String>, model: Option<String>) -> Self {
        Self {
            url: url.into(),
            model,
            api_key: None,
            max_candidates: 30,
        }
    }
}

/// One candidate text reranked by [`HttpReranker::rerank_scored_texts`].
#[derive(Debug, Clone, PartialEq)]
pub struct RerankedText {
    /// Zero-based index into the caller's input candidate slice.
    pub index: usize,
    /// Confidence-adaptive blended Stage-1 + Stage-2 cross-encoder score in `[0.0, 1.0]`.
    pub score: f64,
    /// Calibrated cross-encoder probability in `[0.0, 1.0]` before Stage-1 blending.
    pub cross_encoder_score: f64,
}

/// Async HTTP Stage-2 cross-encoder reranker (`POST <url>/v1/rerank`, ADR 0052).
#[derive(Clone)]
pub struct HttpReranker {
    client: reqwest::Client,
    endpoint: String,
    model: Option<String>,
    api_key: Option<String>,
    max_candidates: usize,
}

impl fmt::Debug for HttpReranker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpReranker")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("max_candidates", &self.max_candidates)
            .finish_non_exhaustive()
    }
}

impl HttpReranker {
    /// Builds an [`HttpReranker`] from [`RerankConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the underlying HTTP client fails to initialize.
    pub fn new(cfg: RerankConfig) -> Result<Self, MemoryError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|err| MemoryError::Embedding(format!("reranker http client: {err}")))?;
        let trimmed = cfg.url.trim_end_matches('/');
        let endpoint = if trimmed.ends_with("/v1/rerank") || trimmed.ends_with("/rerank") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/v1/rerank")
        };
        Ok(Self {
            client,
            endpoint,
            model: cfg.model,
            api_key: cfg.api_key,
            max_candidates: cfg.max_candidates.clamp(1, 100),
        })
    }

    /// Returns the resolved rerank endpoint URL.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns the optional model identifier, if configured.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Returns the optional Bearer API key, if configured.
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// Calls `POST <endpoint>` and reorders `hits` by cross-encoder `relevance_score`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the endpoint is unreachable or returns an invalid body.
    #[allow(clippy::too_many_lines)]
    pub async fn rerank_hits(
        &self,
        query: &str,
        mut hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError> {
        if hits.len() <= 1 || query.trim().is_empty() {
            return Ok(hits);
        }
        let window = hits.len().min(self.max_candidates);
        // Protect 512-token cross-encoders when the query itself is long (e.g. paragraph-length
        // prompts): keep both leading and trailing query context and dynamically size doc budget
        // so `query + document` never overflows the cross-encoder window.
        let q_char_len = query.chars().count();
        let rerank_query: String = if q_char_len > 700 {
            let head: String = query.chars().take(350).collect();
            let tail: String = query.chars().skip(q_char_len.saturating_sub(350)).collect();
            format!("{head} ... {tail}")
        } else {
            query.to_owned()
        };
        let doc_budget = 1_650_usize
            .saturating_sub(rerank_query.chars().count())
            .clamp(500, 1_400);

        let documents: Vec<String> = hits[..window]
            .iter()
            .map(|h| {
                // Focus long transcripts to <= doc_budget chars so 512-token cross-encoders never
                // clip buried needles past their context limit.
                let body = if h.fact.value.chars().count() > doc_budget {
                    extract_focused_passage(query, &h.fact.value, doc_budget)
                } else {
                    h.fact.value.clone()
                };
                format!("{}: {body}", h.fact.title)
            })
            .collect();

        let mut body = json!({
            "query": rerank_query,
            "documents": documents,
        });
        if let Some(model) = &self.model {
            body["model"] = Value::from(model.as_str());
        }

        let mut req = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&body);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }

        let response = req
            .send()
            .await
            .map_err(|err| MemoryError::Embedding(format!("rerank request failed: {err}")))?;
        if !response.status().is_success() {
            return Err(MemoryError::Embedding(format!(
                "rerank endpoint returned HTTP {}",
                response.status()
            )));
        }

        let payload: Value = response
            .json()
            .await
            .map_err(|err| MemoryError::Embedding(format!("invalid rerank JSON: {err}")))?;
        let results = payload
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                MemoryError::Embedding("rerank response missing results array".to_owned())
            })?;

        let mut scores: Vec<Option<f64>> = vec![None; window];
        for item in results {
            let Some(idx) = item
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            else {
                continue;
            };
            if idx < window {
                let sc = item
                    .get("relevance_score")
                    .or_else(|| item.get("score"))
                    .and_then(Value::as_f64);
                scores[idx] = sc;
            }
        }

        // Detect raw logit outputs (e.g. llama.cpp --reranking / BGE cross-encoders returning
        // unbounded logits like -11..+10) and map monotonically into (0, 1) while preserving exact
        // cross-encoder ranking order. Endpoints already returning [0, 1] probabilities pass verbatim.
        let has_raw_logits = scores.iter().flatten().any(|&s| !(0.0..=1.0).contains(&s));

        let ce_probs: Vec<Option<f64>> = scores
            .iter()
            .map(|sc| {
                sc.map(|rel| {
                    if has_raw_logits {
                        1.0 / (1.0 + (-f64::midpoint(rel, 3.5)).exp())
                    } else {
                        rel
                    }
                })
            })
            .collect();

        if has_raw_logits {
            let stage1_scores: Vec<f64> = hits[..window].iter().map(|h| h.score).collect();
            let (blended, _abstained) =
                fuse_raw_logit_scores(q_char_len, &scores, &ce_probs, &stage1_scores);
            for (hit, maybe_score) in hits[..window].iter_mut().zip(blended) {
                if let Some(score) = maybe_score {
                    hit.score = score;
                }
            }
        } else {
            for (hit, maybe_ce) in hits[..window].iter_mut().zip(ce_probs) {
                if let Some(rel) = maybe_ce {
                    hit.score = rel;
                }
            }
        }

        let mut head = hits.split_off(window);
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.fact.updated_at.cmp(&a.fact.updated_at))
                .then_with(|| a.fact.id.cmp(&b.fact.id))
        });
        hits.append(&mut head);
        Ok(hits)
    }

    /// Reranks arbitrary `(title, body, stage1_score)` candidates against `query` using the exact
    /// same 512-token long-query budgeting, focused-passage centering, calibrated logit sigmoid,
    /// and confidence-adaptive Stage-1/Stage-2 fusion used by [`HttpReranker::rerank_hits`].
    ///
    /// Returns `(ranked_candidates, abstained_by_cross_encoder)` where `abstained_by_cross_encoder`
    /// is `true` when the cross-encoder scored EVERY candidate below the calibrated abstention
    /// floor (`0.08`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the endpoint is unreachable or returns invalid JSON.
    #[allow(clippy::too_many_lines)]
    pub async fn rerank_scored_texts(
        &self,
        query: &str,
        candidates: &[(String, String, f64)],
    ) -> Result<(Vec<RerankedText>, bool), MemoryError> {
        if candidates.is_empty() || query.trim().is_empty() {
            return Ok((Vec::new(), false));
        }
        let window = candidates.len().min(self.max_candidates);
        let q_char_len = query.chars().count();
        let rerank_query: String = if q_char_len > 700 {
            let head: String = query.chars().take(350).collect();
            let tail: String = query.chars().skip(q_char_len.saturating_sub(350)).collect();
            format!("{head} ... {tail}")
        } else {
            query.to_owned()
        };
        let doc_budget = 1_650_usize
            .saturating_sub(rerank_query.chars().count())
            .clamp(500, 1_400);

        let documents: Vec<String> = candidates[..window]
            .iter()
            .map(|(title, body, _)| {
                let focused = if body.chars().count() > doc_budget {
                    extract_focused_passage(query, body, doc_budget)
                } else {
                    body.clone()
                };
                if title.trim().is_empty() {
                    focused
                } else {
                    format!("{title}: {focused}")
                }
            })
            .collect();

        let mut body = json!({
            "query": rerank_query,
            "documents": documents,
        });
        if let Some(model) = &self.model {
            body["model"] = Value::from(model.as_str());
        }
        let mut req = self
            .client
            .post(&self.endpoint)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .json(&body);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }

        let response = req
            .send()
            .await
            .map_err(|err| MemoryError::Embedding(format!("rerank request failed: {err}")))?;
        if !response.status().is_success() {
            return Err(MemoryError::Embedding(format!(
                "rerank endpoint returned HTTP {}",
                response.status()
            )));
        }
        let payload: Value = response
            .json()
            .await
            .map_err(|err| MemoryError::Embedding(format!("invalid rerank JSON: {err}")))?;
        let results = payload
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                MemoryError::Embedding("rerank response missing results array".to_owned())
            })?;

        let mut raw_scores: Vec<Option<f64>> = vec![None; window];
        for item in results {
            let Some(idx) = item
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
            else {
                continue;
            };
            if idx < window {
                raw_scores[idx] = item
                    .get("relevance_score")
                    .or_else(|| item.get("score"))
                    .and_then(Value::as_f64);
            }
        }

        let has_raw_logits = raw_scores
            .iter()
            .flatten()
            .any(|&s| !(0.0..=1.0).contains(&s));
        let ce_probs_opt: Vec<Option<f64>> = raw_scores
            .iter()
            .map(|sc| {
                sc.map(|rel| {
                    if has_raw_logits {
                        1.0 / (1.0 + (-f64::midpoint(rel, 3.5)).exp())
                    } else {
                        rel
                    }
                })
            })
            .collect();
        let stage1_scores: Vec<f64> = candidates[..window].iter().map(|(_, _, s)| *s).collect();
        let max_stage1 = stage1_scores
            .iter()
            .copied()
            .fold(0.0_f64, f64::max)
            .max(1e-6);
        let (blended_opt, abstained) = if has_raw_logits {
            fuse_raw_logit_scores(q_char_len, &raw_scores, &ce_probs_opt, &stage1_scores)
        } else {
            let max_ce = ce_probs_opt
                .iter()
                .flatten()
                .copied()
                .fold(0.0_f64, f64::max);
            (ce_probs_opt.clone(), max_ce < 0.08)
        };

        let mut out: Vec<RerankedText> = Vec::with_capacity(candidates.len());
        for (idx, (blended, ce_opt)) in blended_opt.into_iter().zip(ce_probs_opt).enumerate() {
            let ce = ce_opt.unwrap_or(0.0);
            let score = blended.unwrap_or(ce);
            out.push(RerankedText {
                index: idx,
                score,
                cross_encoder_score: ce,
            });
        }
        out.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.index.cmp(&b.index))
        });
        for (idx, (_, _, s1)) in candidates.iter().enumerate().skip(window) {
            let s1_norm = (s1 / max_stage1).clamp(0.0, 1.0) * 0.05;
            out.push(RerankedText {
                index: idx,
                score: s1_norm,
                cross_encoder_score: 0.0,
            });
        }
        Ok((out, abstained))
    }
}

/// Confidence-adaptive Stage-1 + Stage-2 fusion for raw cross-encoder logits.
///
/// - When every candidate falls below the calibrated abstention floor (`max_ce < 0.08`), returns
///   raw calibrated probabilities and `abstained = true`.
/// - When raw logits maintain a wide `>= 2.0` spread (including cross-lingual queries where raw
///   logits sit negative), blends max-normalized probabilities with linear min-max logit scaling so
///   cross-lingual vector-only hits are not overpowered by same-language lexical distractors.
/// - On long paragraph-length prompts (`> 240` chars), caps `ce_weight` at `0.35` to preserve
///   Stage-1 lexical+vector needles beyond 512-token cross-encoder windows.
fn fuse_raw_logit_scores(
    q_char_len: usize,
    raw_scores: &[Option<f64>],
    ce_probs: &[Option<f64>],
    stage1_scores: &[f64],
) -> (Vec<Option<f64>>, bool) {
    let raw_max = raw_scores
        .iter()
        .flatten()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let raw_min = raw_scores
        .iter()
        .flatten()
        .copied()
        .fold(f64::INFINITY, f64::min);
    let logit_spread = if raw_max.is_finite() && raw_min.is_finite() {
        (raw_max - raw_min).max(0.0)
    } else {
        0.0
    };
    let max_ce = ce_probs.iter().flatten().copied().fold(0.0_f64, f64::max);
    let min_ce = ce_probs.iter().flatten().copied().fold(1.0_f64, f64::min);
    let spread = (max_ce - min_ce).clamp(0.0, 1.0);
    let eff_spread = if logit_spread >= 2.0 {
        (logit_spread / 6.0).clamp(spread, 1.0)
    } else {
        spread
    };
    let abstained = max_ce < 0.08;
    let max_stage1 = stage1_scores
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        .max(1e-6);
    let max_ce_weight = if q_char_len > 240 {
        0.35
    } else if logit_spread >= 6.0 {
        0.93
    } else {
        0.86
    };
    let ce_weight = (0.30 + 1.05 * eff_spread).clamp(0.30, max_ce_weight);

    let out = raw_scores
        .iter()
        .zip(ce_probs)
        .zip(stage1_scores)
        .map(|((maybe_raw, maybe_ce), &s1)| {
            maybe_ce.map(|ce| {
                if abstained {
                    ce
                } else {
                    let ce_norm = if logit_spread >= 2.0 && max_ce > 0.0 {
                        let prob_norm = (ce / max_ce).clamp(0.0, 1.0);
                        let logit_norm = maybe_raw.map_or(prob_norm, |r| {
                            ((r - raw_min) / logit_spread).clamp(0.0, 1.0)
                        });
                        0.5 * prob_norm + 0.5 * logit_norm
                    } else {
                        ce
                    };
                    let s1_norm = (s1 / max_stage1).clamp(0.0, 1.0);
                    ce_weight * ce_norm + (1.0 - ce_weight) * s1_norm
                }
            })
        })
        .collect();
    (out, abstained)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_probs(raw: &[Option<f64>]) -> Vec<Option<f64>> {
        raw.iter()
            .map(|sc| sc.map(|rel| 1.0 / (1.0 + (-f64::midpoint(rel, 3.5)).exp())))
            .collect()
    }

    #[test]
    fn cross_lingual_negative_logit_margin_outranks_same_language_distractor() {
        let raw = vec![Some(0.25), Some(-7.8), Some(-7.1), Some(-11.0)];
        let probs = to_probs(&raw);
        let s1 = vec![1.0, 1.0, 0.45, 0.30];
        let (scores, abstained) = fuse_raw_logit_scores(36, &raw, &probs, &s1);
        assert!(!abstained);
        let anchor = scores[0].expect("anchor");
        let distractor = scores[1].expect("distractor");
        let cross_lingual_gold = scores[2].expect("gold");
        assert!(anchor > cross_lingual_gold);
        assert!(
            cross_lingual_gold > distractor,
            "cross-lingual gold ({cross_lingual_gold:.4}) must outrank lexical distractor ({distractor:.4})"
        );
    }

    #[test]
    fn abstains_when_all_raw_logits_fall_below_floor() {
        let raw = vec![Some(-9.8), Some(-10.5), Some(-11.2)];
        let probs = to_probs(&raw);
        let s1 = vec![1.0, 0.8, 0.6];
        let (_scores, abstained) = fuse_raw_logit_scores(20, &raw, &probs, &s1);
        assert!(abstained);
    }
}
