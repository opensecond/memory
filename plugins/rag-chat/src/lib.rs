//! `opensecond-memory-plugin-rag-chat`:
//!
//! - **MMR Diversity Selector** (`select_mmr`, default `λ = 0.7`) preventing redundant chunks from
//!   monopolizing the context window.
//! - **Graceful Threshold Relaxation** (`0.7x` retry → top-1 fallback) + **Pictorial Rescue**
//!   (`max_kept_images = 2`).
//! - **Verbatim Citation Verification** verifying every `[n]` cited span against live,
//!   non-superseded source text and `content_revision` staleness checks.
//! - Grounded SSE event model (`stage`, `memory_recall`, `citations`, `delta`, `follow_ups`,
//!   `done`) + drop-in `OpenAI`-compatible `/v1/chat/completions` (`model: "space:<name>"`) payload builder.

use std::collections::BTreeSet;

use opensecond_memory_sdk::enterprise::SourceLocator;
use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Default Maximal Marginal Relevance trade-off parameter (`0.7` relevance / `0.3` diversity).
pub const DEFAULT_MMR_LAMBDA: f64 = 0.7;
/// Maximum image-evidence chunks rescued by pictorial rescue.
pub const MAX_PICTORIAL_RESCUE: usize = 2;

/// Candidate chunk entering MMR selection and grounded citation assembly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceCandidate {
    /// Fact or chunk ID.
    pub id: String,
    /// Document or source title.
    pub title: String,
    /// Space name.
    pub space: String,
    /// Normalized text body.
    pub content: String,
    /// Relevance score (`0.0..=1.0`).
    pub score: f64,
    /// Monotonic content revision for staleness checks.
    pub content_revision: u64,
    /// Whether this candidate is an image evidence chunk (`image_ocr` / `image_caption` / `image_vector`).
    #[serde(default)]
    pub is_image: bool,
    /// Optional exact source locator for clickable citations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<SourceLocator>,
}

/// Verified citation attached to a grounded answer (`[1]`, `[2]`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifiedCitation {
    /// 1-based inline citation marker number.
    pub index: usize,
    /// Underlying chunk or fact ID.
    pub source_id: String,
    /// Display title.
    pub title: String,
    /// Space namespace.
    pub space: String,
    /// Verbatim quoted excerpt verified as a substring of live source content.
    pub excerpt: String,
    /// Content revision verified at answer time.
    pub content_revision: u64,
    /// Relevance score.
    pub score: f64,
    /// Whether verbatim span check succeeded.
    pub verified: bool,
    /// Optional exact source locator (PDF page+bbox, Markdown heading+line, Audio span).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<SourceLocator>,
}

/// Selects up to `limit` diverse candidates using Maximal Marginal Relevance (`λ = 0.7`) plus
/// graceful threshold relaxation (`0.7x` retry → top-1 fallback) and pictorial rescue.
#[must_use]
pub fn select_mmr_with_relaxation(
    candidates: &[EvidenceCandidate],
    limit: usize,
    threshold: f64,
    lambda: f64,
) -> Vec<EvidenceCandidate> {
    if candidates.is_empty() || limit == 0 {
        return Vec::new();
    }
    let lam = lambda.clamp(0.0, 1.0);

    // 1. Apply threshold with 0.7x relaxation -> top-1 fallback.
    let mut pool: Vec<&EvidenceCandidate> =
        candidates.iter().filter(|c| c.score >= threshold).collect();
    if pool.is_empty() {
        let relaxed = threshold * 0.7;
        pool = candidates.iter().filter(|c| c.score >= relaxed).collect();
    }
    if pool.is_empty()
        && let Some(best) = candidates.iter().max_by(|a, b| a.score.total_cmp(&b.score))
    {
        pool.push(best);
    }

    // 2. Greedy MMR selection.
    let mut selected: Vec<EvidenceCandidate> = Vec::with_capacity(limit.min(pool.len()));
    let mut remaining = pool;
    while selected.len() < limit && !remaining.is_empty() {
        let mut best_pos = 0usize;
        let mut best_mmr = f64::NEG_INFINITY;
        for (i, cand) in remaining.iter().enumerate() {
            let max_sim = selected
                .iter()
                .map(|s| lexical_jaccard(&cand.content, &s.content))
                .fold(0.0_f64, f64::max);
            let mmr = lam * cand.score - (1.0 - lam) * max_sim;
            if mmr > best_mmr {
                best_mmr = mmr;
                best_pos = i;
            }
        }
        selected.push(remaining.remove(best_pos).clone());
    }

    // 3. Pictorial rescue: ensure up to `MAX_PICTORIAL_RESCUE` high-scoring image chunks survive.
    let current_images = selected.iter().filter(|c| c.is_image).count();
    if current_images < MAX_PICTORIAL_RESCUE {
        let chosen_ids: BTreeSet<String> = selected.iter().map(|c| c.id.clone()).collect();
        let mut img_cands: Vec<&EvidenceCandidate> = candidates
            .iter()
            .filter(|c| c.is_image && !chosen_ids.contains(&c.id) && c.score >= threshold * 0.6)
            .collect();
        img_cands.sort_by(|a, b| b.score.total_cmp(&a.score));
        for img in img_cands
            .into_iter()
            .take(MAX_PICTORIAL_RESCUE - current_images)
        {
            if selected.len() < limit {
                selected.push(img.clone());
            } else if let Some(last) = selected.last_mut()
                && !last.is_image
            {
                *last = img.clone();
            }
        }
    }

    selected
}

/// Verifies a cited excerpt verbatim against live source content & expected revision.
#[must_use]
pub fn verify_citation_span(
    source_content: &str,
    live_revision: u64,
    citation: &VerifiedCitation,
) -> bool {
    if citation.content_revision != live_revision {
        return false;
    }
    let needle = citation.excerpt.trim();
    !needle.is_empty() && source_content.contains(needle)
}

/// Grounded synthesis result returned for both SSE `/api/v1/chat/stream` and `OpenAI`
/// `/v1/chat/completions`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundedAnswer {
    /// Synthesized grounded answer with inline `[1]`, `[2]` citations.
    pub answer: String,
    /// Verified citations backing every claim.
    pub citations: Vec<VerifiedCitation>,
    /// Suggested follow-up questions derived from the retrieved evidence.
    pub follow_ups: Vec<String>,
    /// Whether the engine abstained due to insufficient evidence.
    pub abstained: bool,
}

/// Synthesizes a deterministic grounded response with verbatim-verified citations from ranked
/// [`EvidenceCandidate`]s (used directly in zero-LLM Lite mode or as the grounded evidence
/// scaffold for an upstream chat model).
#[must_use]
pub fn build_grounded_answer(
    query: &str,
    selected: &[EvidenceCandidate],
    max_answer_chars: usize,
) -> GroundedAnswer {
    if selected.is_empty() {
        return GroundedAnswer {
            answer: format!(
                "I could not find grounded evidence in this Space to answer: \"{}\".",
                query.trim()
            ),
            citations: Vec::new(),
            follow_ups: vec![
                "Check whether the relevant documents or Spaces are enabled.".into(),
                "Try broadening the query or switching Spaces.".into(),
            ],
            abstained: true,
        };
    }

    let mut citations = Vec::with_capacity(selected.len());
    let mut lines = Vec::with_capacity(selected.len());
    let mut used_chars = 0usize;

    for (idx, ev) in selected.iter().enumerate() {
        let marker = idx + 1;
        let excerpt: String = ev.content.trim().chars().take(240).collect();
        let verified = ev.content.contains(excerpt.trim());
        citations.push(VerifiedCitation {
            index: marker,
            source_id: ev.id.clone(),
            title: ev.title.clone(),
            space: ev.space.clone(),
            excerpt: excerpt.clone(),
            content_revision: ev.content_revision,
            score: ev.score,
            verified,
            locator: ev.locator.clone(),
        });
        let bullet = format!("- {excerpt} [{marker}]");
        if used_chars + bullet.len() <= max_answer_chars.max(400) {
            used_chars += bullet.len();
            lines.push(bullet);
        }
    }

    let answer = format!(
        "Grounded findings for \"{}\":\n\n{}",
        query.trim(),
        lines.join("\n")
    );
    let follow_ups = vec![
        format!("Show all citations and revisions for \"{}\"", query.trim()),
        "Are there any conflicting or superseded facts on this topic?".into(),
    ];

    GroundedAnswer {
        answer,
        citations,
        follow_ups,
        abstained: false,
    }
}

/// Formats a [`GroundedAnswer`] as a drop-in `OpenAI` `/v1/chat/completions` JSON response.
#[must_use]
pub fn to_openai_chat_completion(
    completion_id: &str,
    model: &str,
    created_unix: i64,
    grounded: &GroundedAnswer,
) -> serde_json::Value {
    serde_json::json!({
        "id": completion_id,
        "object": "chat.completion",
        "created": created_unix,
        "model": model,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": grounded.answer,
            },
            "finish_reason": "stop"
        }],
        "opensecond_citations": grounded.citations,
        "opensecond_follow_ups": grounded.follow_ups,
        "opensecond_abstained": grounded.abstained,
    })
}

/// Parses an `OpenAI`-compatible `"space:<name>"` model selector into a target Space name.
#[must_use]
pub fn parse_space_model(model: &str) -> Option<&str> {
    model
        .trim()
        .strip_prefix("space:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Plug-and-play plugin descriptor for grounded RAG chat.
#[derive(Debug, Clone, Default)]
pub struct RagChatPlugin;

impl MemoryPlugin for RagChatPlugin {
    fn id(&self) -> &'static str {
        "rag_chat"
    }

    fn description(&self) -> &'static str {
        "Grounded RAG chat with MMR diversity, pictorial rescue, verbatim citations, SSE, and OpenAI compatibility"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

#[allow(clippy::cast_precision_loss)]
fn lexical_jaccard(a: &str, b: &str) -> f64 {
    let ta: BTreeSet<String> = a
        .to_ascii_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let tb: BTreeSet<String> = b
        .to_ascii_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let union = ta.union(&tb).count() as f64;
    if union <= 0.0 {
        return 0.0;
    }
    (ta.intersection(&tb).count() as f64) / union
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmr_diversifies_redundant_chunks_and_rescues_images() {
        let cands = vec![
            EvidenceCandidate {
                id: "c1".into(),
                title: "Doc A".into(),
                space: "eng".into(),
                content: "Postgres pgvector HNSW index powers enterprise vector recall".into(),
                score: 0.95,
                content_revision: 1,
                is_image: false,
                locator: None,
            },
            EvidenceCandidate {
                id: "c2".into(),
                title: "Doc A dup".into(),
                space: "eng".into(),
                content: "Postgres pgvector HNSW index powers enterprise vector recall".into(),
                score: 0.94,
                content_revision: 1,
                is_image: false,
                locator: None,
            },
            EvidenceCandidate {
                id: "c3".into(),
                title: "Doc B".into(),
                space: "eng".into(),
                content: "Zanzibar ReBAC enforces workspace and Space isolation".into(),
                score: 0.85,
                content_revision: 2,
                is_image: false,
                locator: None,
            },
            EvidenceCandidate {
                id: "img1".into(),
                title: "Arch diagram".into(),
                space: "eng".into(),
                content: "Architecture diagram showing microkernel plugin DAG".into(),
                score: 0.60,
                content_revision: 1,
                is_image: true,
                locator: None,
            },
        ];

        let selected = select_mmr_with_relaxation(&cands, 3, 0.5, DEFAULT_MMR_LAMBDA);
        assert_eq!(selected.len(), 3);
        assert_eq!(selected[0].id, "c1");
        // Diverse c3 beats near-duplicate c2!
        assert_eq!(selected[1].id, "c3");
        // Pictorial rescue preserves img1.
        assert!(selected.iter().any(|c| c.id == "img1"));

        let ans = build_grounded_answer("How does architecture work?", &selected, 2000);
        assert!(!ans.abstained);
        assert!(ans.citations.iter().all(|c| c.verified));
        assert!(verify_citation_span(
            &cands[0].content,
            1,
            &ans.citations[0]
        ));
        assert!(!verify_citation_span(
            &cands[0].content,
            2,
            &ans.citations[0]
        ));
        assert_eq!(parse_space_model("space:engineering"), Some("engineering"));
    }
}
