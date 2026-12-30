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
    pub async fn rerank_hits(
        &self,
        query: &str,
        mut hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError> {
        if hits.len() <= 1 || query.trim().is_empty() {
            return Ok(hits);
        }
        let window = hits.len().min(self.max_candidates);
        let documents: Vec<String> = hits[..window]
            .iter()
            .map(|h| {
                // Focus long transcripts to <= 1,400 chars so 512-token cross-encoders never clip
                // buried needles past their context limit.
                let body = if h.fact.value.chars().count() > 1_400 {
                    extract_focused_passage(query, &h.fact.value, 1_400)
                } else {
                    h.fact.value.clone()
                };
                format!("{}: {body}", h.fact.title)
            })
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

        for (hit, sc) in hits[..window].iter_mut().zip(scores) {
            if let Some(rel) = sc {
                hit.score = if has_raw_logits {
                    1.0 / (1.0 + (-f64::midpoint(rel, 3.5)).exp())
                } else {
                    rel
                };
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
