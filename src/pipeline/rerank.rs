//! Stage-2 [`Reranker`] plugin trait, default [`PassThroughReranker`], and optional
//! async HTTP cross-encoder [`HttpReranker`] (ported from ADR 0052).
//!
//! Designed so a neural cross-encoder reranker (`llama.cpp --reranking`, Cohere, Jina, TEI
//! `/v1/rerank`) drops straight into Stage 2 without touching retrieval, fusion, storage, or MCP.

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};

use crate::error::MemoryError;
use crate::pipeline::chunking::extract_focused_passage;
use crate::pipeline::context::RecallContext;
use crate::pipeline::persona::PersonaSignal;
use crate::types::RecallHit;

/// Plug-and-play Stage-2 synchronous reranker operating on fused candidate [`RecallHit`]s.
pub trait Reranker: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"passthrough"`, `"lexical_phrase"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::pipeline::PipelineManifest`].
    fn description(&self) -> &str;

    /// Re-scores and/or re-orders fused candidate hits for `ctx`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if reranking fails.
    fn rerank(
        &self,
        ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError>;
}

/// Zero-overhead default reranker that preserves fused order verbatim.
#[derive(Debug, Clone, Default)]
pub struct PassThroughReranker;

impl Reranker for PassThroughReranker {
    fn id(&self) -> &'static str {
        "passthrough"
    }

    fn description(&self) -> &'static str {
        "Pass-through Stage-2 reranker (preserves fused ranking with zero latency)"
    }

    fn rerank(
        &self,
        _ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError> {
        Ok(hits)
    }
}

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
            let tail: String = query
                .chars()
                .skip(q_char_len.saturating_sub(350))
                .collect();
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
        let has_raw_logits = scores
            .iter()
            .flatten()
            .any(|&s| !(0.0..=1.0).contains(&s));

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
            let max_ce = ce_probs.iter().flatten().copied().fold(0.0_f64, f64::max);
            let min_ce = ce_probs.iter().flatten().copied().fold(1.0_f64, f64::min);
            let spread = (max_ce - min_ce).clamp(0.0, 1.0);
            let max_stage1 = hits[..window]
                .iter()
                .map(|h| h.score)
                .fold(0.0_f64, f64::max)
                .max(1e-6);
            // Confidence-adaptive Stage-1 + Stage-2 fusion:
            // - If the cross-encoder rejects EVERY candidate (max_ce < 0.08), preserve raw ce_prob
            //   so post-rerank abstention gates fire cleanly on unanswerable queries.
            // - On concise natural-language queries (<= 240 chars) with wide cross-encoder spread,
            //   cross-encoder dominates (up to 0.86).
            // - On long paragraph-length prompts (> 240 chars) or flat/uncertain logits, cap
            //   ce_weight so 512-token cross-encoders preserve strong Stage-1 lexical+vector needles.
            let max_ce_weight = if q_char_len > 240 { 0.35 } else { 0.86 };
            let ce_weight = (0.30 + 1.05 * spread).clamp(0.30, max_ce_weight);
            for (hit, maybe_ce) in hits[..window].iter_mut().zip(ce_probs) {
                if let Some(ce) = maybe_ce {
                    if max_ce < 0.08 {
                        hit.score = ce;
                    } else {
                        let s1_norm = (hit.score / max_stage1).clamp(0.0, 1.0);
                        hit.score = ce_weight * ce + (1.0 - ce_weight) * s1_norm;
                    }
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
            let tail: String = query
                .chars()
                .skip(q_char_len.saturating_sub(350))
                .collect();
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
        let ce_probs: Vec<f64> = raw_scores
            .into_iter()
            .map(|sc| {
                sc.map_or(0.0, |rel| {
                    if has_raw_logits {
                        1.0 / (1.0 + (-f64::midpoint(rel, 3.5)).exp())
                    } else {
                        rel
                    }
                })
            })
            .collect();

        let max_ce = ce_probs.iter().copied().fold(0.0_f64, f64::max);
        let min_ce = ce_probs.iter().copied().fold(1.0_f64, f64::min);
        let spread = (max_ce - min_ce).clamp(0.0, 1.0);
        let abstained = max_ce < 0.08;
        let max_stage1 = candidates[..window]
            .iter()
            .map(|(_, _, s)| *s)
            .fold(0.0_f64, f64::max)
            .max(1e-6);

        let mut out: Vec<RerankedText> = Vec::with_capacity(candidates.len());
        let max_ce_weight = if q_char_len > 240 { 0.35 } else { 0.86 };
        let ce_weight = (0.30 + 1.05 * spread).clamp(0.30, max_ce_weight);
        for (idx, ((_, _, s1), ce)) in candidates[..window].iter().zip(ce_probs).enumerate() {
            let score = if !has_raw_logits || abstained {
                ce
            } else {
                let s1_norm = (s1 / max_stage1).clamp(0.0, 1.0);
                ce_weight * ce + (1.0 - ce_weight) * s1_norm
            };
            out.push(RerankedText {
                index: idx,
                score,
                cross_encoder_score: ce,
            });
        }
        out.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.index.cmp(&b.index)));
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

    /// Semantically reranks a Space's compiled [`PersonaSignal`] entries against `query` in one
    /// `/v1/rerank` batch so subtle implicit health/preference/background traits with zero lexical
    /// overlap rise to the top of the `[Compiled Living Persona]` card.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the endpoint fails or returns invalid JSON.
    pub async fn rerank_persona_signals(
        &self,
        query: &str,
        signals: &[PersonaSignal],
        top_k: usize,
    ) -> Result<Vec<PersonaSignal>, MemoryError> {
        if signals.is_empty() || query.trim().is_empty() || top_k == 0 {
            return Ok(Vec::new());
        }
        // Deduplicate by excerpt text before sending up to 64 unique traits to the cross-encoder.
        let mut unique: Vec<PersonaSignal> = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for sig in signals {
            if seen.insert(sig.excerpt.clone()) {
                unique.push(sig.clone());
                if unique.len() >= 64 {
                    break;
                }
            }
        }
        if unique.len() <= 1 {
            return Ok(unique);
        }

        let documents: Vec<String> = unique
            .iter()
            .map(|s| format!("({:?}) {}", s.kind, s.excerpt))
            .collect();
        let mut body = json!({
            "query": query,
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
            .map_err(|err| MemoryError::Embedding(format!("persona rerank failed: {err}")))?;
        if !response.status().is_success() {
            return Err(MemoryError::Embedding(format!(
                "persona rerank returned HTTP {}",
                response.status()
            )));
        }
        let payload: Value = response
            .json()
            .await
            .map_err(|err| MemoryError::Embedding(format!("invalid persona rerank JSON: {err}")))?;
        let results = payload
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                MemoryError::Embedding("persona rerank response missing results".to_owned())
            })?;

        let mut ranked: Vec<(f64, PersonaSignal)> = Vec::with_capacity(unique.len());
        let mut scores = vec![f64::NEG_INFINITY; unique.len()];
        for item in results {
            if let Some(idx) = item
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                && idx < unique.len()
                && let Some(sc) = item
                    .get("relevance_score")
                    .or_else(|| item.get("score"))
                    .and_then(Value::as_f64)
            {
                scores[idx] = sc;
            }
        }
        for (sig, sc) in unique.into_iter().zip(scores) {
            ranked.push((sc, sig));
        }
        ranked.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
                .then_with(|| a.1.fact_id.cmp(&b.1.fact_id))
        });
        Ok(ranked
            .into_iter()
            .take(top_k)
            .map(|(_, sig)| sig)
            .collect())
    }
}
