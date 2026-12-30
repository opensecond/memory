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

    /// Calibrated conservative preset that abstains on unsupported queries whose salient
    /// content terms are absent from the top retrieved evidence while preserving multi-hop,
    /// preference, and cross-lingual semantic matches.
    #[must_use]
    pub const fn calibrated() -> Self {
        Self {
            min_top_score: 0.35,
            min_term_coverage: 0.25,
            min_semantic_override: 0.40,
        }
    }

    /// Calibrated preset designed to evaluate AFTER Stage-2 cross-encoder reranking
    /// (e.g. `HttpReranker` over `bge-reranker-v2-m3`), where calibrated `[0, 1]` cross-encoder
    /// probabilities cleanly separate true multilingual/paraphrase matches (`>= 0.14`) from
    /// irrelevant distractors (`~0.02–0.08`) without requiring lexical overlap.
    #[must_use]
    pub const fn for_cross_encoder() -> Self {
        Self {
            min_top_score: 0.14,
            min_term_coverage: 0.0,
            min_semantic_override: 0.0,
        }
    }
}

impl AbstentionGate for ThresholdAbstentionGate {
    fn id(&self) -> &'static str {
        "threshold_gate"
    }

    fn description(&self) -> &'static str {
        "Calibrated score, semantic-override, and salient query-term coverage abstention gate"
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
            // Check salient coverage on the top-1 hit (the strongest lexical/fused match)
            // so huge irrelevant sessions in slots #2-#3 cannot mask a missing target entity.
            let cov = top_hits_term_coverage(ctx.query, &hits[..1]);
            if cov < self.min_term_coverage {
                return Ok(AbstentionDecision::Abstain {
                    reason: format!(
                        "top-1 salient query coverage {:.2} below min_term_coverage {:.2}",
                        cov, self.min_term_coverage
                    ),
                });
            }
        }
        Ok(AbstentionDecision::Accept(hits))
    }
}

const ABSTENTION_STOPWORDS: &[&str] = &[
    "about",
    "after",
    "again",
    "also",
    "always",
    "been",
    "before",
    "being",
    "between",
    "both",
    "could",
    "current",
    "currently",
    "describe",
    "detail",
    "details",
    "does",
    "doing",
    "done",
    "during",
    "each",
    "else",
    "ever",
    "every",
    "explain",
    "fact",
    "from",
    "give",
    "have",
    "having",
    "here",
    "hers",
    "into",
    "just",
    "know",
    "last",
    "latest",
    "like",
    "long",
    "made",
    "make",
    "many",
    "mention",
    "mentioned",
    "more",
    "most",
    "much",
    "name",
    "never",
    "only",
    "other",
    "over",
    "past",
    "please",
    "really",
    "recent",
    "recently",
    "remember",
    "said",
    "same",
    "should",
    "since",
    "some",
    "still",
    "such",
    "talk",
    "talked",
    "tell",
    "than",
    "that",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "things",
    "think",
    "this",
    "those",
    "through",
    "time",
    "today",
    "told",
    "user",
    "very",
    "want",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "whom",
    "whose",
    "will",
    "with",
    "without",
    "would",
    "your",
];

fn top_hits_term_coverage(query: &str, top_hits: &[RecallHit]) -> f64 {
    let q_tokens: BTreeSet<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .map(str::to_lowercase)
        .filter(|t| {
            t.chars().count() >= 4 && ABSTENTION_STOPWORDS.binary_search(&t.as_str()).is_err()
        })
        .collect();
    if q_tokens.is_empty() {
        return 1.0;
    }
    let mut combined = String::new();
    for hit in top_hits {
        combined.push(' ');
        combined.push_str(&hit.fact.title.to_lowercase());
        combined.push(' ');
        combined.push_str(&hit.fact.subject.to_lowercase());
        combined.push(' ');
        combined.push_str(&hit.fact.value.to_lowercase());
    }
    let matched = q_tokens
        .iter()
        .filter(|t| {
            if combined.contains(t.as_str()) {
                return true;
            }
            // Light 5-char stem match so plural/verb inflections (e.g. "collect"/"collecting")
            // count cleanly without false abstentions.
            if t.is_ascii() && t.len() >= 6 {
                let stem = &t[..t.len().min(5)];
                combined.contains(stem)
            } else {
                false
            }
        })
        .count();
    #[allow(clippy::cast_precision_loss)]
    {
        (matched as f64) / (q_tokens.len() as f64)
    }
}
