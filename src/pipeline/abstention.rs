//! Final-stage [`AbstentionGate`] plugin trait and built-in gates (`PassThroughGate`
//! and calibrated [`ThresholdAbstentionGate`]).

use std::collections::BTreeSet;
use std::fmt;

use crate::error::MemoryError;
use crate::pipeline::context::{AbstentionDecision, RecallContext};
use crate::types::RecallHit;

/// Plug-and-play evidence confidence gate that decides whether to return candidate hits or
/// explicitly abstain (`"I don't know"`) when evidence is too weak.
pub trait AbstentionGate: fmt::Debug + Send + Sync {
    /// Stable unique identifier (e.g. `"passthrough"`, `"threshold_gate"`).
    fn id(&self) -> &str;

    /// Plain-language description surfaced in [`crate::pipeline::PipelineManifest`].
    fn description(&self) -> &str;

    /// Evaluates ranked post-rerank hits and either accepts them or abstains cleanly.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] if an external calibrator fails.
    fn evaluate(
        &self,
        ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<AbstentionDecision, MemoryError>;
}

/// Default pass-through gate that never suppresses retrieved candidates.
#[derive(Debug, Clone, Default)]
pub struct PassThroughGate;

impl AbstentionGate for PassThroughGate {
    fn id(&self) -> &'static str {
        "passthrough"
    }

    fn description(&self) -> &'static str {
        "Pass-through abstention gate (returns all fused/reranked hits)"
    }

    fn evaluate(
        &self,
        _ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<AbstentionDecision, MemoryError> {
        Ok(AbstentionDecision::Accept(hits))
    }
}

/// Calibrated confidence gate checking top hit score plus lexical/semantic evidence floors.
///
/// Abstains cleanly on non-empty queries when:
/// - `hits` is empty, OR
/// - the top hit's fused score is below `min_top_score`, OR
/// - neither semantic similarity (`>= min_semantic_override`) nor query content-term coverage
///   (`>= min_term_coverage`) supports the top candidate.
#[derive(Debug, Clone)]
pub struct ThresholdAbstentionGate {
    /// Minimum fused score required on the top hit (`0.0..=2.0`).
    pub min_top_score: f64,
    /// Minimum fraction of non-trivial query content tokens that must appear in the top hit
    /// when no strong semantic embedding match is present (`0.0..=1.0`).
    pub min_term_coverage: f64,
    /// Semantic cosine similarity at or above which lexical term coverage is waived
    /// (preserves cross-lingual Arabic <-> English matches).
    pub min_semantic_override: f64,
}

impl Default for ThresholdAbstentionGate {
    fn default() -> Self {
        Self {
            min_top_score: 0.45,
            min_term_coverage: 0.30,
            min_semantic_override: 0.45,
        }
    }
}

impl ThresholdAbstentionGate {
    /// Builds a [`ThresholdAbstentionGate`] with custom thresholds.
    pub const fn new(
        min_top_score: f64,
        min_term_coverage: f64,
        min_semantic_override: f64,
    ) -> Self {
        Self {
            min_top_score,
            min_term_coverage,
            min_semantic_override,
        }
    }
}

impl AbstentionGate for ThresholdAbstentionGate {
    fn id(&self) -> &'static str {
        "threshold_gate"
    }

    fn description(&self) -> &'static str {
        "Calibrated score, semantic-override, and query-term coverage abstention gate"
    }

    fn evaluate(
        &self,
        ctx: &RecallContext<'_>,
        hits: Vec<RecallHit>,
    ) -> Result<AbstentionDecision, MemoryError> {
        if ctx.query.trim().is_empty() {
            return Ok(AbstentionDecision::Accept(hits));
        }
        let Some(top) = hits.first() else {
            return Ok(AbstentionDecision::Abstain {
                reason: "no candidate memories matched query".to_owned(),
            });
        };
        if top.score < self.min_top_score {
            return Ok(AbstentionDecision::Abstain {
                reason: format!(
                    "top score {:.3} below min_top_score {:.3}",
                    top.score, self.min_top_score
                ),
            });
        }
        let strong_semantic = top
            .embedding_score
            .is_some_and(|sim| sim >= self.min_semantic_override);
        if !strong_semantic && self.min_term_coverage > 0.0 {
            let cov = query_term_coverage(ctx.query, &top.fact.title, &top.fact.value);
            if cov < self.min_term_coverage {
                return Ok(AbstentionDecision::Abstain {
                    reason: format!(
                        "query content coverage {:.2} below min_term_coverage {:.2}",
                        cov, self.min_term_coverage
                    ),
                });
            }
        }
        Ok(AbstentionDecision::Accept(hits))
    }
}

fn query_term_coverage(query: &str, title: &str, value: &str) -> f64 {
    let q_tokens: BTreeSet<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::to_ascii_lowercase)
        .filter(|t| t.len() >= 4)
        .collect();
    if q_tokens.is_empty() {
        return 1.0;
    }
    let hay = format!(
        "{} {}",
        title.to_ascii_lowercase(),
        value.to_ascii_lowercase()
    );
    let matched = q_tokens.iter().filter(|t| hay.contains(t.as_str())).count();
    #[allow(clippy::cast_precision_loss)]
    {
        (matched as f64) / (q_tokens.len() as f64)
    }
}
