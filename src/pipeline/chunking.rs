//! Zero-I/O query-focused passage extraction and fair per-hit context packing.
//!
//! Solves two classic long-context memory failure modes without any LLM calls:
//! 1. **Tail truncation inside long sessions:** Instead of taking the first `N` characters of a
//!    15,000-character transcript (missing facts buried at turn #50), [`extract_focused_passage`]
//!    scores contiguous turn windows against salient query terms and returns the highest-evidence
//!    excerpt(s) within `max_chars`.
//! 2. **Rank-1 context starvation:** [`pack_recall_snippets`] enforces a fair per-hit character
//!    budget so one massive Rank-1 conversation can never crowd out Rank-2..Rank-5 memories on
//!    multi-session questions, while optionally surfacing Space-scoped [`PersonaSignal`] traits
//!    for preference/persona queries.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::pipeline::intent::classify_query_intent;
use crate::pipeline::persona::{PersonaKind, PersonaSignal};
use crate::pipeline::verifier::find_contradiction_pair;
use crate::types::RecallHit;

/// One budgeted, query-focused memory passage ready to pass to an LLM reader or MCP caller.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackedMemorySnippet {
    /// Fact identifier (or `"living_persona"` for the synthetic Space-scoped persona card).
    pub fact_id: String,
    /// Subject / session identifier.
    pub subject: String,
    /// Original fact title (preserving date/session headers).
    pub title: String,
    /// Focused passage text fitted within the per-hit budget.
    pub text: String,
    /// Ranking score from the memory pipeline.
    pub score: f64,
}

const PASSAGE_STOPWORDS: &[&str] = &[
    "about", "after", "again", "all", "also", "always", "and", "any", "are", "because", "been",
    "before", "being", "between", "both", "but", "can", "could", "did", "does", "doing", "done",
    "for", "from", "get", "got", "had", "has", "have", "having", "her", "here", "him", "his",
    "how", "into", "its", "just", "know", "like", "make", "many", "more", "most", "much", "not",
    "now", "one", "only", "other", "our", "out", "over", "really", "remember", "said", "same",
    "she", "should", "some", "still", "such", "tell", "than", "that", "the", "their", "them",
    "then", "there", "these", "they", "thing", "think", "this", "those", "time", "told", "too",
    "user", "very", "want", "was", "way", "well", "were", "what", "when", "where", "which", "who",
    "whom", "whose", "why", "will", "with", "would", "you", "your",
];

fn extract_query_terms(query: &str) -> Vec<String> {
    let mut terms: BTreeSet<String> = BTreeSet::new();
    for raw in query.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-') {
        let lower = raw.to_lowercase();
        let char_len = lower.chars().count();
        if (char_len >= 3 || lower.chars().any(|c| c.is_ascii_digit()))
            && PASSAGE_STOPWORDS.binary_search(&lower.as_str()).is_err()
        {
            terms.insert(lower);
        }
    }
    terms.into_iter().collect()
}

/// Splits a long multi-turn transcript or document into overlapping turn-coherent sub-chunks
/// bounded by `max_chunk_chars` Unicode characters (with `overlap_lines` shared context lines).
///
/// Short texts (`<= max_chunk_chars`) return a single chunk unchanged. Ideal for indexing long
/// sessions so dense embeddings and lexical search locate isolated turns without diluting or
/// truncating facts buried deep in a conversation.
#[must_use]
pub fn split_turn_chunks(text: &str, max_chunk_chars: usize, overlap_lines: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let cap = max_chunk_chars.max(200);
    if trimmed.chars().count() <= cap {
        return vec![trimmed.to_owned()];
    }

    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() <= 1 {
        let chars: Vec<char> = trimmed.chars().collect();
        let stride = (cap * 80 / 100).max(100);
        let mut chunks = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            let end = (i + cap).min(chars.len());
            chunks.push(chars[i..end].iter().collect());
            if end >= chars.len() {
                break;
            }
            i += stride;
        }
        return chunks;
    }

    let mut chunks = Vec::new();
    let mut start = 0_usize;
    while start < lines.len() {
        let mut end = start;
        let mut chars = 0_usize;
        while end < lines.len() {
            let l_len = lines[end].chars().count() + 1;
            if end > start && chars + l_len > cap {
                break;
            }
            chars += l_len;
            end += 1;
            if chars >= cap {
                break;
            }
        }
        let chunk = join_lines_capped(&lines[start..end], cap);
        if !chunk.trim().is_empty() {
            chunks.push(chunk);
        }
        if end >= lines.len() {
            break;
        }
        let step_back = overlap_lines.min(end.saturating_sub(start + 1));
        start = end.saturating_sub(step_back);
    }
    chunks
}

/// Extracts the highest-relevance contiguous passage(s) from `value` for `query` within
/// `max_chars` Unicode characters, preserving complete lines/turns whenever possible.
///
/// If `value` already fits within `max_chars`, it is returned untouched.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn extract_focused_passage(query: &str, value: &str, max_chars: usize) -> String {
    let trimmed = value.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }

    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() <= 1 {
        return extract_single_line_window(query, trimmed, max_chars);
    }

    let q_terms = extract_query_terms(query);
    if q_terms.is_empty() {
        return take_chars(trimmed, max_chars);
    }

    // Score each line by distinct query-term hits + numeric/rare match weight.
    // In personal/conversational transcripts (`user:` / `assistant:`), give `user:` turns a
    // moderate evidence bonus so long verbose assistant replies never drown out the user's own
    // factual statements, acquisitions, or updates.
    let has_dialogue_roles = lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("user:") || t.starts_with("assistant:")
    });
    let line_scores: Vec<f64> = lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let low = line.to_lowercase();
            let mut score = 0.0_f64;
            let mut distinct = 0_usize;
            for term in &q_terms {
                let matched = low.contains(term.as_str())
                    || (term.is_ascii() && term.len() >= 6 && low.contains(&term[..5]));
                if matched {
                    distinct += 1;
                    let rarity_boost = if term.chars().any(|c| c.is_ascii_digit()) {
                        1.6
                    } else if term.len() >= 7 {
                        1.3
                    } else {
                        1.0
                    };
                    score += rarity_boost;
                }
            }
            if distinct >= 2 {
                #[allow(clippy::cast_precision_loss)]
                {
                    score += (distinct as f64) * 0.65;
                }
            }
            if score > 0.0 && has_dialogue_roles && line.trim_start().starts_with("user:") {
                score *= 1.75;
            }
            // Tiny recency tie-break toward later turns inside the same session (updates).
            #[allow(clippy::cast_precision_loss)]
            let pos_frac = (idx as f64) / (lines.len().max(1) as f64);
            if score > 0.0 {
                score + 0.05 * pos_frac
            } else {
                0.0
            }
        })
        .collect();

    // Build up to 2 focused windows (best peak + optional second distant peak) within `max_chars`.
    let has_two_windows = max_chars >= 1_200;
    let first_budget = if has_two_windows {
        (max_chars * 62) / 100
    } else {
        max_chars
    };

    let (w1_start, w1_end, w1_score) = best_line_window(&lines, &line_scores, first_budget, None);
    if w1_score <= 0.0 {
        // No lexical match inside this document (e.g. pure semantic/cross-lingual match):
        // return head + tail slice so both opening context and latest turns remain visible.
        return head_and_tail(trimmed, max_chars);
    }

    // If a dialogue window landed strictly inside an assistant reply (no `user:` line present),
    // anchor it with the nearest preceding `user:` prompt so the user's assertion/context is never
    // clipped away by verbose assistant lists.
    let anchor_user_prefix: Option<String> = if has_dialogue_roles
        && w1_start > 0
        && !lines[w1_start..w1_end]
            .iter()
            .any(|l| l.trim_start().starts_with("user:"))
    {
        (0..w1_start)
            .rev()
            .find(|&i| lines[i].trim_start().starts_with("user:"))
            .map(|u_idx| take_chars(lines[u_idx], (max_chars * 32) / 100))
    } else {
        None
    };

    if let Some(prefix) = anchor_user_prefix {
        let prefix_len = prefix.chars().count();
        let body_budget = max_chars.saturating_sub(prefix_len + 7);
        if body_budget >= 200 {
            let (full_s, full_e, _) = best_line_window(&lines, &line_scores, body_budget, None);
            let body = join_lines_capped(&lines[full_s..full_e], body_budget);
            return format!("{prefix}\n[...]\n{body}");
        }
    }

    let first_text = join_lines_capped(&lines[w1_start..w1_end], first_budget);
    if !has_two_windows {
        return first_text;
    }

    let remaining = max_chars.saturating_sub(first_text.chars().count() + 7);
    if remaining < 240 {
        return first_text;
    }

    let (w2_start, w2_end, w2_score) =
        best_line_window(&lines, &line_scores, remaining, Some((w1_start, w1_end)));
    if w2_score <= 0.0 {
        // Expand single window to fill full `max_chars` cleanly.
        let (full_s, full_e, _) = best_line_window(&lines, &line_scores, max_chars, None);
        return join_lines_capped(&lines[full_s..full_e], max_chars);
    }

    let second_text = join_lines_capped(&lines[w2_start..w2_end], remaining);
    if w1_start < w2_start {
        format!("{first_text}\n[...]\n{second_text}")
    } else {
        format!("{second_text}\n[...]\n{first_text}")
    }
}

fn best_line_window(
    lines: &[&str],
    scores: &[f64],
    char_budget: usize,
    exclude: Option<(usize, usize)>,
) -> (usize, usize, f64) {
    let n = lines.len();
    // Locate the highest-scoring peak line outside `exclude` and center the window around it
    // so both preceding table headers / questions AND following answers remain intact.
    let mut peak_idx: Option<usize> = None;
    let mut peak_score = 0.0_f64;
    for (i, &s) in scores.iter().enumerate() {
        if let Some((ex_s, ex_e)) = exclude
            && i >= ex_s
            && i < ex_e
        {
            continue;
        }
        if s > peak_score {
            peak_score = s;
            peak_idx = Some(i);
        }
    }
    let Some(center) = peak_idx else {
        return (0, 1.min(n), 0.0);
    };

    let mut start = center;
    let mut end = center + 1;
    let mut chars = lines[center].chars().count() + 1;
    let mut acc = scores[center];
    let back_target = (char_budget * 40) / 100;
    let mut back_chars = 0_usize;

    // Expand backward up to 40% of budget (captures preceding question / table header).
    while start > 0 && back_chars < back_target && chars < char_budget {
        let prev = start - 1;
        if let Some((ex_s, ex_e)) = exclude
            && prev >= ex_s
            && prev < ex_e
        {
            break;
        }
        let l_len = lines[prev].chars().count() + 1;
        if chars + l_len > char_budget {
            break;
        }
        start = prev;
        chars += l_len;
        back_chars += l_len;
        acc += scores[prev];
    }

    // Expand forward to fill remaining budget (captures complete answer / list items).
    while end < n && chars < char_budget {
        if let Some((ex_s, ex_e)) = exclude
            && end >= ex_s
            && end < ex_e
        {
            break;
        }
        let l_len = lines[end].chars().count() + 1;
        if chars + l_len > char_budget {
            break;
        }
        chars += l_len;
        acc += scores[end];
        end += 1;
    }

    // If forward hit EOF with budget left, fill backward further.
    while start > 0 && chars < char_budget {
        let prev = start - 1;
        if let Some((ex_s, ex_e)) = exclude
            && prev >= ex_s
            && prev < ex_e
        {
            break;
        }
        let l_len = lines[prev].chars().count() + 1;
        if chars + l_len > char_budget {
            break;
        }
        start = prev;
        chars += l_len;
        acc += scores[prev];
    }

    (start, end, acc)
}

fn extract_single_line_window(query: &str, text: &str, max_chars: usize) -> String {
    let q_terms = extract_query_terms(query);
    let lower = text.to_lowercase();
    let mut best_byte: Option<usize> = None;
    for term in &q_terms {
        if let Some(pos) = lower.find(term.as_str()) {
            best_byte = Some(best_byte.map_or(pos, |b| b.min(pos)));
        }
    }
    let Some(byte_pos) = best_byte else {
        return head_and_tail(text, max_chars);
    };
    let chars: Vec<char> = text.chars().collect();
    let match_char = text[..byte_pos.min(text.len())].chars().count();
    let half = max_chars / 2;
    let start = match_char.saturating_sub(half);
    let end = (start + max_chars).min(chars.len());
    let start = end.saturating_sub(max_chars);
    chars[start..end].iter().collect()
}

fn join_lines_capped(lines: &[&str], max_chars: usize) -> String {
    let joined = lines.join("\n");
    take_chars(&joined, max_chars)
}

fn take_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn head_and_tail(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        return s.to_owned();
    }
    let head_len = (max_chars * 55) / 100;
    let tail_len = max_chars.saturating_sub(head_len + 7);
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len().saturating_sub(tail_len)..]
        .iter()
        .collect();
    format!("{head}\n[...]\n{tail}")
}

/// Formats a compact `[Conflicting Claims Detected — Paired Provenance]` header when `query`
/// asks to verify prior self-claims (`intent.is_contradiction_check`) and `hits` contain BOTH
/// an affirmative claim and a denial/negation claim sharing selective query terms.
///
/// Strictly additive and grounded to verbatim excerpts with fact provenance so downstream
/// Readers and Agents explicitly report the unresolved conflict instead of silently picking
/// only one side.
#[must_use]
pub fn format_contradiction_pair_header(
    query: &str,
    hits: &[RecallHit],
    max_chars: usize,
) -> Option<String> {
    if hits.is_empty() || max_chars < 120 {
        return None;
    }
    if !classify_query_intent(query).is_contradiction_check {
        return None;
    }
    let ((aff_label, aff_text), (den_label, den_text)) = find_contradiction_pair(query, hits)?;
    let full = format!(
        "[Conflicting Claims Detected — Paired Provenance]\n\
         - Affirmative ({aff_label}): {aff_text}\n\
         - Contradicting/Denial ({den_label}): {den_text}"
    );
    Some(take_chars(&full, max_chars))
}

/// Formats the Space's most relevant [`PersonaSignal`] entries as a compact `[Compiled Living Persona]`
/// header when `query` carries preference/persona/personal-background intent.
#[must_use]
pub fn format_persona_header(
    query: &str,
    profile: &[PersonaSignal],
    max_chars: usize,
) -> Option<String> {
    if profile.is_empty() || max_chars < 80 {
        return None;
    }
    let intent = classify_query_intent(query);
    if !intent.preference_or_persona {
        return None;
    }

    let q_terms = extract_query_terms(query);
    let mut scored: Vec<(f64, &PersonaSignal)> = profile
        .iter()
        .map(|sig| {
            let low = sig.excerpt.to_lowercase();
            let mut s = match sig.kind {
                PersonaKind::UpdateOrForget => 1.4,
                PersonaKind::Health => 1.2,
                PersonaKind::Preference => 1.1,
                PersonaKind::Background | PersonaKind::Habit => 1.0,
            };
            for term in &q_terms {
                if low.contains(term.as_str()) {
                    s += 2.0;
                }
            }
            (s, sig)
        })
        .collect();

    scored.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
            .then_with(|| a.1.fact_id.cmp(&b.1.fact_id))
    });

    let mut out = String::from("[Compiled Living Persona — Space Profile]\n");
    let mut seen_excerpts: BTreeSet<&str> = BTreeSet::new();
    let mut added = 0_usize;
    for (_, sig) in scored {
        if !seen_excerpts.insert(sig.excerpt.as_str()) {
            continue;
        }
        let line = format!("- ({:?}) {}\n", sig.kind, sig.excerpt);
        if out.chars().count() + line.chars().count() > max_chars {
            break;
        }
        out.push_str(&line);
        added += 1;
        if added >= 8 {
            break;
        }
    }
    (added > 0).then_some(out.trim_end().to_owned())
}

/// Packs ranked [`RecallHit`]s into fair per-hit focused passages within `max_total_chars`,
/// guaranteeing that one oversized Rank-1 transcript cannot starve Ranks #2..#k and optionally
/// prepending the Space's compiled living persona card for preference/persona queries.
#[must_use]
pub fn pack_recall_snippets(
    query: &str,
    hits: &[RecallHit],
    persona_profile: Option<&[PersonaSignal]>,
    max_total_chars: usize,
    per_hit_cap: usize,
) -> Vec<PackedMemorySnippet> {
    pack_recall_snippets_inner(
        query,
        hits,
        persona_profile,
        false,
        max_total_chars,
        per_hit_cap,
    )
}

/// Variant of [`pack_recall_snippets`] that preserves the caller's pre-ranked `persona_profile`
/// order (e.g. from [`crate::pipeline::HttpReranker::rerank_persona_signals`]) verbatim inside
/// the `[Compiled Living Persona — Space Profile]` header.
#[must_use]
pub fn pack_recall_snippets_ranked(
    query: &str,
    hits: &[RecallHit],
    ranked_persona: Option<&[PersonaSignal]>,
    max_total_chars: usize,
    per_hit_cap: usize,
) -> Vec<PackedMemorySnippet> {
    pack_recall_snippets_inner(
        query,
        hits,
        ranked_persona,
        true,
        max_total_chars,
        per_hit_cap,
    )
}

fn format_persona_header_ordered(profile: &[PersonaSignal], max_chars: usize) -> Option<String> {
    if profile.is_empty() || max_chars < 80 {
        return None;
    }
    let mut out = String::from("[Compiled Living Persona — Space Profile]\n");
    let mut seen_excerpts: BTreeSet<&str> = BTreeSet::new();
    let mut added = 0_usize;
    for sig in profile {
        if !seen_excerpts.insert(sig.excerpt.as_str()) {
            continue;
        }
        let line = format!("- ({:?}) {}\n", sig.kind, sig.excerpt);
        if out.chars().count() + line.chars().count() > max_chars {
            break;
        }
        out.push_str(&line);
        added += 1;
        if added >= 10 {
            break;
        }
    }
    (added > 0).then_some(out.trim_end().to_owned())
}

fn pack_recall_snippets_inner(
    query: &str,
    hits: &[RecallHit],
    persona_profile: Option<&[PersonaSignal]>,
    persona_pre_ranked: bool,
    max_total_chars: usize,
    per_hit_cap: usize,
) -> Vec<PackedMemorySnippet> {
    if hits.is_empty() || max_total_chars == 0 {
        return Vec::new();
    }

    let mut out: Vec<PackedMemorySnippet> = Vec::with_capacity(hits.len() + 2);
    let mut used_chars = 0_usize;

    let contra_budget = (max_total_chars / 8).clamp(240, 800);
    if let Some(contra_header) = format_contradiction_pair_header(query, hits, contra_budget) {
        used_chars += contra_header.chars().count();
        out.push(PackedMemorySnippet {
            fact_id: "contradiction_pair".to_owned(),
            subject: "contradiction_pair".to_owned(),
            title: "Conflicting Claims Detected".to_owned(),
            text: contra_header,
            score: hits.first().map_or(1.0, |h| h.score + 0.02),
        });
    }

    if let Some(profile) = persona_profile {
        let persona_budget = (max_total_chars / 7).clamp(400, 1_800);
        let header = if persona_pre_ranked {
            classify_query_intent(query)
                .preference_or_persona
                .then(|| format_persona_header_ordered(profile, persona_budget))
                .flatten()
        } else {
            format_persona_header(query, profile, persona_budget)
        };
        if let Some(header) = header {
            used_chars += header.chars().count();
            out.push(PackedMemorySnippet {
                fact_id: "living_persona".to_owned(),
                subject: "living_persona".to_owned(),
                title: "Compiled Living Persona".to_owned(),
                text: header,
                score: hits.first().map_or(1.0, |h| h.score + 0.01),
            });
        }
    }

    let remaining_total = max_total_chars.saturating_sub(used_chars);
    let fair_share = (remaining_total / hits.len().max(1)).max(400);
    let effective_cap = per_hit_cap.max(400).min(fair_share.max(per_hit_cap));

    for (idx, hit) in hits.iter().enumerate() {
        let rem = max_total_chars.saturating_sub(used_chars);
        if rem < 120 {
            break;
        }
        // Guarantee later hits still receive fair room instead of letting hit #0 consume everything.
        let hits_left = hits.len().saturating_sub(idx);
        let dynamic_cap = (rem / hits_left.max(1))
            .max(600)
            .min(effective_cap)
            .min(rem);
        let focused = extract_focused_passage(query, &hit.fact.value, dynamic_cap);
        used_chars += focused.chars().count();
        out.push(PackedMemorySnippet {
            fact_id: hit.fact.id.clone(),
            subject: hit.fact.subject.clone(),
            title: hit.fact.title.clone(),
            text: focused,
            score: hit.score,
        });
    }

    out
}

/// Expands a winning sub-chunk back into a centered `max_chars` window from its full parent
/// session transcript, preserving both sub-chunk semantic precision and surrounding turn context.
///
/// If `parent_text` already fits within `max_chars`, it is returned verbatim. If `chunk_text`
/// cannot be located inside `parent_text`, falls back to [`extract_focused_passage`].
#[must_use]
pub fn expand_parent_passage(
    query: &str,
    chunk_text: &str,
    parent_text: &str,
    max_chars: usize,
) -> String {
    if max_chars == 0 || parent_text.is_empty() {
        return String::new();
    }
    if parent_text.chars().count() <= max_chars {
        return parent_text.to_owned();
    }

    let parent_lines: Vec<&str> = parent_text.lines().collect();
    if parent_lines.len() <= 1 {
        return extract_focused_passage(query, parent_text, max_chars);
    }

    // Locate the anchor line inside parent_lines matching a distinctive line from chunk_text.
    let chunk_lines: Vec<&str> = chunk_text
        .lines()
        .map(str::trim)
        .filter(|l| l.len() >= 16)
        .collect();
    let mut match_lines: Vec<usize> = Vec::new();
    if !chunk_lines.is_empty() {
        let probe = chunk_lines[chunk_lines.len() / 2];
        for (idx, pl) in parent_lines.iter().enumerate() {
            if pl.trim() == probe || pl.contains(probe) {
                match_lines.push(idx);
                break;
            }
        }
        if match_lines.is_empty() {
            for candidate in &chunk_lines {
                if let Some((idx, _)) = parent_lines
                    .iter()
                    .enumerate()
                    .find(|(_, pl)| pl.contains(*candidate))
                {
                    match_lines.push(idx);
                    break;
                }
            }
        }
    }

    let Some(&center) = match_lines.first() else {
        return extract_focused_passage(query, parent_text, max_chars);
    };

    // Expand outward symmetrically (45% backward, 55% forward) from the winning sub-chunk anchor.
    let back_budget = (max_chars * 45) / 100;
    let mut start = center;
    let mut back_used = 0_usize;
    while start > 0 {
        let len = parent_lines[start - 1].chars().count() + 1;
        if back_used + len > back_budget {
            break;
        }
        start -= 1;
        back_used += len;
    }

    // In multi-turn transcripts (`user:` / `assistant:`), if the expanded window starts inside a
    // long `assistant:` reply (so the triggering `user:` turn lies before `start`), prepend the
    // nearest preceding `user:` line so user-declared facts, quantities, and updates are never
    // truncated away by verbose assistant lists.
    let has_dialogue_roles = parent_lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("user:") || t.starts_with("assistant:")
    });
    let mut out = String::new();
    let mut used = 0_usize;
    if has_dialogue_roles && start > 0 && !parent_lines[start].trim_start().starts_with("user:") {
        if let Some(u_idx) = (0..start)
            .rev()
            .find(|&i| parent_lines[i].trim_start().starts_with("user:"))
        {
            let prefix_cap = (max_chars * 35) / 100;
            if prefix_cap >= 80 {
                let prefix = take_chars(parent_lines[u_idx], prefix_cap);
                out.push_str(&prefix);
                out.push_str("\n[...]\n");
                used = out.chars().count();
            }
        }
    }

    for (idx, line) in parent_lines[start..].iter().enumerate() {
        let add = line.chars().count() + usize::from(idx > 0);
        if used + add > max_chars {
            if idx == 0 {
                let rem = max_chars.saturating_sub(used);
                let clipped: String = line.chars().take(rem).collect();
                out.push_str(&clipped);
            }
            break;
        }
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
        used += add;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focused_passage_extracts_buried_needle_from_long_transcript() {
        let mut lines = Vec::new();
        for i in 0..80 {
            lines.push(format!(
                "user: General filler conversation line number {i} discussing daily weather and traffic."
            ));
        }
        lines.push(
            "user: I bought my Bianchi road bike on March 14, 2024 for $1,450 in Lisbon."
                .to_owned(),
        );
        for i in 80..120 {
            lines.push(format!(
                "assistant: Follow-up acknowledgement line number {i} about errands."
            ));
        }
        let transcript = lines.join("\n");
        assert!(transcript.len() > 8_000);

        let excerpt = extract_focused_passage(
            "How much did I pay for my Bianchi road bike?",
            &transcript,
            1_200,
        );
        assert!(excerpt.chars().count() <= 1_200);
        assert!(
            excerpt.contains("Bianchi road bike") && excerpt.contains("$1,450"),
            "focused passage must locate buried turn #80, got: {excerpt}"
        );
    }

    #[test]
    fn focused_passage_preserves_opening_user_turn_above_verbose_assistant_list() {
        let mut lines = vec![
            "user: I just picked up a new orchid from the nursery today, any care tips?".to_owned(),
            "assistant: Congratulations! Here is a comprehensive soil and fertilizer guide:"
                .to_owned(),
        ];
        for i in 0..40 {
            lines.push(format!(
                "- Step {i}: Monitor potting moisture and general indoor lighting carefully."
            ));
        }
        lines.push(
            "- Final note: Healthy plants thrive with balanced plant food and consistent watering."
                .to_owned(),
        );
        let transcript = lines.join("\n");
        let excerpt = extract_focused_passage(
            "How many plants did I acquire in the last month?",
            &transcript,
            900,
        );
        assert!(
            excerpt.contains("new orchid"),
            "must preserve the triggering user: turn even when assistant lines repeat query terms, got: {excerpt}"
        );
    }

    #[test]
    fn expand_parent_passage_prepends_triggering_user_turn_for_assistant_subchunk() {
        let mut lines = vec![
            "user: Great news, Wells Fargo increased my mortgage pre-approval to $400,000 today!"
                .to_owned(),
            "assistant: Congratulations on the $400,000 pre-approval! Here are closing steps:"
                .to_owned(),
        ];
        for i in 0..35 {
            lines.push(format!(
                "- Closing item {i}: Review escrow fees, title insurance, and inspection dates."
            ));
        }
        let target_chunk =
            "- Closing item 30: Review escrow fees, title insurance, and inspection dates.";
        let parent = lines.join("\n");
        let expanded = expand_parent_passage(
            "What was my mortgage pre-approval from Wells Fargo?",
            target_chunk,
            &parent,
            900,
        );
        assert!(
            expanded.contains("$400,000"),
            "expanded parent window must prepend triggering user: turn, got: {expanded}"
        );
    }

    #[test]
    fn contradiction_pair_header_surfaces_both_affirmative_and_denial_provenance() {
        use crate::types::{AuthorityTier, FactRecord, FactStatus};

        let make_hit = |id: &str, title: &str, value: &str| RecallHit {
            fact: FactRecord {
                id: id.to_owned(),
                space: "s1".to_owned(),
                subject: "sess".to_owned(),
                attribute: "session".to_owned(),
                title: title.to_owned(),
                value: value.to_owned(),
                category: "session".to_owned(),
                authority: AuthorityTier::Owner,
                source: "user".to_owned(),
                evidence: None,
                slot_key: format!("s1:{id}"),
                entity_id: "ent:user".to_owned(),
                claim_id: format!("claim:{id}"),
                status: FactStatus::Active,
                superseded_by: None,
                pinned: false,
                valid_from: 100,
                valid_until: None,
                created_at: 100,
                updated_at: 100,
                last_recalled_at: None,
                tags: Vec::new(),
            },
            score: 0.9,
            lexical_score: 0.9,
            graph_activation: 0.0,
            embedding_score: None,
            retrievability: Some(1.0),
            health: "solid".to_owned(),
        };

        let hits = vec![
            make_hit(
                "f1",
                "Session 1",
                "user: I set up OPENWEATHER_API_KEY as my API key in .env.",
            ),
            make_hit(
                "f2",
                "Session 2",
                "user: I have never obtained an API key for this project.",
            ),
        ];
        let hdr = format_contradiction_pair_header(
            "Have I obtained an API key for this project?",
            &hits,
            800,
        )
        .expect("should emit paired contradiction header");
        assert!(hdr.contains("Conflicting Claims Detected"));
        assert!(hdr.contains("OPENWEATHER_API_KEY"));
        assert!(hdr.contains("never obtained"));
    }
}
