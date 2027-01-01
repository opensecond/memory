//! Zero-I/O Procedural Playbook matching, reliability scoring, and hook formatting.
//!
//! Shared cleanly between standalone `opensecond-memory` and embedded consumers such as
//! `opensecond-plugin-memory` (`default-features = false`).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::types::{LessonRecord, LessonStatus, PlaybookMatch};

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "have", "what", "when", "where", "which",
    "your", "about", "into", "over", "after", "before", "should", "would", "could", "there",
    "their", "then", "than", "just", "only", "also", "more", "some", "been", "were", "will",
    "does", "doing", "done", "make", "made", "need", "want", "please", "help", "how", "why", "can",
    "you", "our", "are", "was", "not", "but", "all", "any", "use", "using",
];

/// Returns `true` when `lesson` carries structured procedural playbook metadata
/// (`trigger_signature`, `verified_steps`, `anti_patterns`, or `environment_tags`).
#[must_use]
pub fn is_structured_playbook(lesson: &LessonRecord) -> bool {
    lesson
        .trigger_signature
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || !lesson.verified_steps.is_empty()
        || !lesson.anti_patterns.is_empty()
        || !lesson.environment_tags.is_empty()
}

/// Computes a smoothed reliability score in `(0.0, 1.0)` from observed outcomes.
///
/// Uses a Laplace-smoothed empirical rate `(success + 1) / (success + failure + 2)` with a small
/// standing-rule prior so verified playbooks outrank unverified or failing ones without completely
/// hiding newly logged trial rules.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn playbook_reliability_score(lesson: &LessonRecord) -> f64 {
    let s = lesson.success_count as f64;
    let f = lesson.failure_count as f64;
    let base = (s + 1.0) / (s + f + 2.0);
    let standing_bonus = if lesson.status == LessonStatus::Standing {
        0.08
    } else {
        0.0
    };
    (base + standing_bonus).clamp(0.05, 0.99)
}

/// Normalizes a list of environment tags into deduplicated lowercase tokens.
#[must_use]
pub fn normalize_env_tags(raw: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for tag in raw {
        let cleaned = tag.trim().to_ascii_lowercase();
        if !cleaned.is_empty() && seen.insert(cleaned.clone()) {
            out.push(cleaned);
        }
    }
    out
}

/// Tokenizes procedural queries, trigger signatures, and playbook fields into meaningful
/// lowercase alphanumeric terms (supporting Unicode/Arabic and CLI flag tokens like `rust-objcopy`).
#[must_use]
pub fn tokenize_procedural(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut current = String::new();

    let flush = |buf: &mut String, dest: &mut BTreeSet<String>| {
        let trimmed = buf.trim_matches(|c: char| c == '-' || c == '_' || c == '.');
        if trimmed.chars().count() >= 2 && !STOP_WORDS.contains(&trimmed) {
            dest.insert(trimmed.to_owned());
            if trimmed.contains(['-', '_', '.']) {
                for sub in trimmed.split(['-', '_', '.']) {
                    if sub.chars().count() >= 2 && !STOP_WORDS.contains(&sub) {
                        dest.insert(sub.to_owned());
                    }
                }
            }
        }
        buf.clear();
    };

    for ch in text.chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            flush(&mut current, &mut out);
        }
    }
    if !current.is_empty() {
        flush(&mut current, &mut out);
    }
    out
}

/// Matches and ranks active procedural playbooks/lessons against `query` and optional `env_tags`.
///
/// Guarantees **0% stale-lesson leakage**: dropped lessons (`LessonStatus::Dropped`) are never
/// considered or returned.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn match_playbooks(
    query: &str,
    env_tags: &[String],
    lessons: &[LessonRecord],
    limit: usize,
) -> Vec<PlaybookMatch> {
    if limit == 0 || lessons.is_empty() {
        return Vec::new();
    }
    let query_trimmed = query.trim();
    if query_trimmed.is_empty() {
        return Vec::new();
    }
    let query_lower = query_trimmed.to_ascii_lowercase();
    let q_tokens = tokenize_procedural(query_trimmed);
    if q_tokens.is_empty() {
        return Vec::new();
    }
    let env_set: BTreeSet<String> = normalize_env_tags(env_tags).into_iter().collect();

    let mut scored = Vec::new();
    let q_denom = (q_tokens.len() as f64).sqrt().max(1.0);

    for lesson in lessons {
        if lesson.status == LessonStatus::Dropped {
            continue;
        }
        let mut lexical_score = 0.0_f64;
        let mut matched_trigger = false;

        if let Some(trig) = lesson
            .trigger_signature
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let trig_lower = trig.to_ascii_lowercase();
            if query_lower.contains(&trig_lower) || trig_lower.contains(&query_lower) {
                lexical_score += 2.4;
                matched_trigger = true;
            } else {
                let t_tokens = tokenize_procedural(trig);
                let overlap = q_tokens.intersection(&t_tokens).count();
                if overlap > 0 {
                    let coverage = (overlap as f64) / (t_tokens.len().max(1) as f64);
                    lexical_score += ((overlap as f64) / q_denom) * 1.8 + coverage * 1.1;
                    matched_trigger = true;
                }
            }
        }

        let rule_tokens = tokenize_procedural(&lesson.rule);
        let rule_overlap = q_tokens.intersection(&rule_tokens).count();
        if rule_overlap > 0 {
            lexical_score += ((rule_overlap as f64) / q_denom) * 1.25;
        }

        if !lesson.verified_steps.is_empty() {
            let step_text = lesson.verified_steps.join(" ");
            let step_tokens = tokenize_procedural(&step_text);
            let step_overlap = q_tokens.intersection(&step_tokens).count();
            if step_overlap > 0 {
                lexical_score += ((step_overlap as f64) / q_denom) * 0.75;
            }
        }

        if !lesson.anti_patterns.is_empty() {
            let anti_text = lesson.anti_patterns.join(" ");
            let anti_tokens = tokenize_procedural(&anti_text);
            let anti_overlap = q_tokens.intersection(&anti_tokens).count();
            if anti_overlap > 0 {
                lexical_score += ((anti_overlap as f64) / q_denom) * 0.90;
            }
        }

        // Require meaningful lexical relevance before environment or reliability boosts apply.
        if lexical_score < 0.45 {
            continue;
        }

        let matched_env_tags: Vec<String> = lesson
            .environment_tags
            .iter()
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| env_set.contains(t))
            .collect();

        let env_boost = (matched_env_tags.len().min(3) as f64) * 0.30;
        let reliability = playbook_reliability_score(lesson);
        let reliability_mult = 0.60 + 0.80 * reliability;
        let structured_bonus = if is_structured_playbook(lesson) {
            0.12
        } else {
            0.0
        };
        let total = (lexical_score + env_boost + structured_bonus) * reliability_mult;

        scored.push(PlaybookMatch {
            lesson: lesson.clone(),
            score: (total * 1000.0).round() / 1000.0,
            reliability: (reliability * 1000.0).round() / 1000.0,
            matched_trigger,
            matched_env_tags,
        });
    }

    scored.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.reliability.total_cmp(&a.reliability))
            .then_with(|| b.lesson.success_count.cmp(&a.lesson.success_count))
            .then_with(|| a.lesson.lesson_id.cmp(&b.lesson.lesson_id))
    });
    scored.truncate(limit);
    scored
}

/// Renders matched procedural playbooks & anti-pattern warnings into a compact, strictly
/// character-capped `<opensecond-playbooks>` prompt block.
#[must_use]
pub fn render_playbooks_for_hook(matches: &[PlaybookMatch], max_chars: usize) -> String {
    if matches.is_empty() || max_chars < 64 {
        return String::new();
    }
    let header = "<opensecond-playbooks>\n";
    let footer = "</opensecond-playbooks>";
    let budget = max_chars.saturating_sub(header.len() + footer.len());
    let mut body = String::new();

    for m in matches {
        let l = &m.lesson;
        let mut entry = String::new();
        let status = l.status.as_str();
        let _ = writeln!(
            entry,
            "- [#{} {} v{} | ok:{} fail:{} | space:{}] {}",
            l.lesson_id, status, l.version, l.success_count, l.failure_count, l.space, l.rule
        );
        if let Some(trig) = l
            .trigger_signature
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = writeln!(entry, "  trigger: {trig}");
        }
        if !l.environment_tags.is_empty() {
            let _ = writeln!(entry, "  env: {}", l.environment_tags.join(", "));
        }
        if !l.verified_steps.is_empty() {
            let steps = l
                .verified_steps
                .iter()
                .enumerate()
                .take(5)
                .map(|(idx, step)| format!("{}. {}", idx + 1, step.trim()))
                .collect::<Vec<_>>()
                .join(" | ");
            let _ = writeln!(entry, "  steps: {steps}");
        }
        if !l.anti_patterns.is_empty() {
            let avoids = l
                .anti_patterns
                .iter()
                .take(3)
                .map(|a| a.trim())
                .collect::<Vec<_>>()
                .join("; ");
            let _ = writeln!(entry, "  DO NOT: {avoids}");
        }

        if body.len() + entry.len() > budget {
            if body.is_empty() {
                let clipped: String = entry.chars().take(budget.saturating_sub(1)).collect();
                body.push_str(&clipped);
                if !body.ends_with('\n') {
                    body.push('\n');
                }
            }
            break;
        }
        body.push_str(&entry);
    }

    if body.is_empty() {
        return String::new();
    }
    format!("{header}{body}{footer}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_lesson(id: i64, rule: &str) -> LessonRecord {
        LessonRecord {
            lesson_id: id,
            space: "engineering".to_owned(),
            rule: rule.to_owned(),
            said: None,
            wrong: None,
            status: LessonStatus::Standing,
            source: "test".to_owned(),
            created_at: 100,
            updated_at: 100,
            promoted_at: Some(100),
            dropped_at: None,
            trigger_signature: None,
            environment_tags: Vec::new(),
            verified_steps: Vec::new(),
            anti_patterns: Vec::new(),
            success_count: 0,
            failure_count: 0,
            last_verified_at: None,
            version: 1,
            source_fact_id: None,
        }
    }

    #[test]
    fn match_playbooks_ranks_proven_trigger_above_unverified_and_excludes_dropped() {
        let mut proven = sample_lesson(1, "Link macOS release with ld64 strip flags");
        proven.trigger_signature = Some("rust-objcopy SIGABRT libLLVM.dylib".to_owned());
        proven.environment_tags = vec!["macos".to_owned(), "rust".to_owned()];
        proven.verified_steps =
            vec!["Set RUSTFLAGS=-C link-arg=-Wl,-S -C link-arg=-Wl,-x".to_owned()];
        proven.anti_patterns =
            vec!["Do not rely on rust-objcopy strip on Rust 1.100 macOS".to_owned()];
        proven.success_count = 6;
        proven.failure_count = 0;

        let mut failing = sample_lesson(2, "Try rust-objcopy again on macOS");
        failing.trigger_signature = Some("rust-objcopy SIGABRT libLLVM.dylib".to_owned());
        failing.environment_tags = vec!["macos".to_owned()];
        failing.success_count = 0;
        failing.failure_count = 4;

        let mut dropped = sample_lesson(3, "Dropped stale macOS workaround");
        dropped.trigger_signature = Some("rust-objcopy SIGABRT libLLVM.dylib".to_owned());
        dropped.status = LessonStatus::Dropped;

        let hits = match_playbooks(
            "Build failed with rust-objcopy SIGABRT missing libLLVM.dylib on macOS",
            &["macos".to_owned(), "rust".to_owned()],
            &[failing, dropped, proven],
            5,
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].lesson.lesson_id, 1);
        assert!(hits[0].matched_trigger);
        assert!(hits[0].score > hits[1].score);
        assert!(hits.iter().all(|h| h.lesson.lesson_id != 3));

        let rendered = render_playbooks_for_hook(&hits, 900);
        assert!(rendered.contains("<opensecond-playbooks>"));
        assert!(rendered.contains("DO NOT:"));
        assert!(rendered.len() <= 900);
    }
}
