//! Zero-I/O bilingual (English + Arabic) query intent classifier for intent-aware
//! multi-subsystem routing (`ADR 0052`).
//!
//! Classifies incoming recall queries across orthogonal intent dimensions:
//! - [`QueryIntent::TemporalOrUpdate`]: recency, dynamic updates, supersession, dates
//! - [`QueryIntent::PreferenceOrPersona`]: tastes, recommendations, habits, personal background
//! - [`QueryIntent::MultiHopOrSummary`]: cross-session synthesis, timelines, multi-entity chains
//! - [`QueryIntent::Procedural`]: workflows, debugging, commands, step-by-step tasks
//! - [`QueryIntent::FactLookup`]: direct factual or exact-needle lookup
//! - [`QueryIntent::Trivial`]: empty or pure acknowledgement chatter

use serde::{Deserialize, Serialize};

/// Primary classified intent for a recall query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryIntent {
    /// Empty or trivial acknowledgement (`ok`, `thanks`, `تمام`).
    Trivial,
    /// Direct factual or exact-identifier lookup.
    FactLookup,
    /// Time-anchored, recency, or latest-updated state query.
    TemporalOrUpdate,
    /// User preference, recommendation, personal background, or habit query.
    PreferenceOrPersona,
    /// Cross-session synthesis, timeline, multi-entity comparison, or multi-hop query.
    MultiHopOrSummary,
    /// Workflow, troubleshooting, command, or how-to procedural query.
    Procedural,
}

impl QueryIntent {
    /// Canonical lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trivial => "trivial",
            Self::FactLookup => "fact_lookup",
            Self::TemporalOrUpdate => "temporal_or_update",
            Self::PreferenceOrPersona => "preference_or_persona",
            Self::MultiHopOrSummary => "multi_hop_or_summary",
            Self::Procedural => "procedural",
        }
    }
}

/// Multi-dimensional intent profile returned by [`classify_query_intent`].
///
/// Orthogonal boolean flags allow a single query (e.g. *"What is my current favorite coffee
/// shop?"*) to simultaneously activate temporal recency weighting AND living persona scoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct IntentProfile {
    /// Dominant primary intent.
    pub primary: QueryIntent,
    /// Query asks for latest/current/updated state or references dates/time windows.
    pub temporal_or_update: bool,
    /// Query asks for user preferences, recommendations, allergies, habits, or background.
    pub preference_or_persona: bool,
    /// Query asks for summaries, comparisons, timelines, or multi-hop chains.
    pub multihop_or_summary: bool,
    /// Query asks for procedural steps, debugging, or commands.
    pub procedural: bool,
    /// Query asks to count, total, list, or combine evidence across multiple sessions/items.
    pub is_aggregation: bool,
    /// Query asks for chronological event ordering, progression, or whole-history summary.
    pub is_event_ordering: bool,
    /// Query verifies prior self-claims or checks for contradictions/conflicts.
    pub is_contradiction_check: bool,
    /// Query requires a chained multi-hop relational lookup (`of the ... of the ...`).
    pub is_multi_hop_chain: bool,
}

const TRIVIAL_UTTERANCES: &[&str] = &[
    "ok",
    "okay",
    "k",
    "kk",
    "yes",
    "yep",
    "yeah",
    "no",
    "nope",
    "thanks",
    "thank you",
    "thx",
    "ty",
    "got it",
    "sounds good",
    "cool",
    "nice",
    "great",
    "perfect",
    "done",
    "hi",
    "hello",
    "hey",
    "تمام",
    "شكرا",
    "شكراً",
    "ممتاز",
    "طيب",
    "اوك",
    "ماشي",
    "نعم",
    "لا",
    "هلا",
    "اهلا",
];

const TEMPORAL_UPDATE_CUES: &[&str] = &[
    "currently",
    "right now",
    "nowadays",
    "latest",
    "most recent",
    "recently",
    "updated",
    "update",
    "changed",
    "change",
    "switched",
    "switch",
    "moved",
    "still ",
    "anymore",
    "today",
    "yesterday",
    "last week",
    "last month",
    "last year",
    "past week",
    "past month",
    "this week",
    "this month",
    "days ago",
    "weeks ago",
    "months ago",
    "how long",
    "when did",
    "what date",
    "which date",
    "before ",
    "after ",
    "since ",
    "current ",
    "new ",
    "حاليا",
    "حالياً",
    "الآن",
    "الان",
    "مؤخرا",
    "مؤخراً",
    "أمس",
    "امس",
    "اليوم",
    "الأسبوع الماضي",
    "الاسبوع الماضي",
    "الشهر الماضي",
    "آخر ",
    "اخر ",
];

const PREFERENCE_PERSONA_CUES: &[&str] = &[
    "prefer",
    "preference",
    "preferences",
    "recommend",
    "recommendation",
    "suggest",
    "suggestion",
    "favorite",
    "favourite",
    "like to",
    "enjoy",
    "dislike",
    "hate",
    "avoid",
    "allergic",
    "allergy",
    "allergies",
    "diet",
    "dietary",
    "hobby",
    "hobbies",
    "habit",
    "habits",
    "routine",
    "personality",
    "background",
    "therapy",
    "therapist",
    "medical",
    "health",
    "condition",
    "sensitive",
    "taste",
    "style",
    "gift",
    "podcast",
    "restaurant",
    "music",
    "movie",
    "book",
    "what should i",
    "for me",
    "suit me",
    "fit me",
    "what are some",
    "best way to",
    "how can i",
    "could you advise",
    "advise on",
    "looking for something",
    "planning to",
    "help with",
    "أفضل",
    "افضل",
    "حساسية",
    "اقترح",
    "مفضل",
    "هواية",
    "عادات",
];

const MULTIHOP_SUMMARY_CUES: &[&str] = &[
    "summarize",
    "summary",
    "overview",
    "overall",
    "timeline",
    "across",
    "compare",
    "versus",
    "between",
    "relationship",
    "depends on",
    "impact",
    "affected",
    "why did",
    "what happened",
    "who owns",
    "carrying",
    "holding",
    "where is the",
    "before going",
    "after going",
    "all the",
    "both ",
    "history of",
    "decisions",
    "ملخص",
    "مقارنة",
    "الفرق",
    "تاريخ",
];

const PROCEDURAL_CUES: &[&str] = &[
    "how do",
    "how to",
    "steps to",
    "runbook",
    "playbook",
    "workflow",
    "deploy",
    "debug",
    "fix ",
    "error",
    "exception",
    "command",
    "sql",
    "query ",
    "configure",
    "setup",
    "set up",
    "troubleshoot",
    "كيف",
    "خطوات",
];

const AGGREGATION_CUES: &[&str] = &[
    "how many",
    "total ",
    "in total",
    "altogether",
    "combined",
    "all the ",
    "all my ",
    "every ",
    "list all",
    "both ",
    "across ",
    "how much time",
    "how many days",
    "how many weeks",
    "كم عدد",
    "مجموع",
    "كل ",
];

const EVENT_ORDERING_CUES: &[&str] = &[
    "order in which",
    "in what order",
    "walk me through",
    "chronological",
    "sequence of",
    "progressed",
    "progression",
    "timeline",
    "comprehensive summary",
    "write a summary",
    "plot and characters",
    "summary of how",
    "summary of everything",
    "thorough summary",
    "from the first",
    "over time",
    "بالترتيب",
    "بالتسلسل",
];

const CONTRADICTION_CUES: &[&str] = &[
    "have i worked",
    "have i integrated",
    "have i used",
    "have i ever",
    "have i written",
    "have i obtained",
    "have i built",
    "have i implemented",
    "have i fixed",
    "have i added",
    "have i configured",
    "did i ever",
    "have i mentioned",
    "contradict",
    "conflicting",
    "inconsistent",
    "did i say i never",
    "هل سبق",
    "تعارض",
];

const MULTI_HOP_CHAIN_CUES: &[&str] = &[
    "spouse of the",
    "author of the",
    "author of ",
    "capital of the",
    "birthplace of the",
    "mother of the",
    "father of the",
    "creator of the",
    "director of the",
    "country of origin for the",
    "country of citizenship of the",
    "portrayed ",
    "headquarters of the",
];

/// Classifies `query` across English and Arabic intent dimensions in `O(query.len())` time.
#[must_use]
pub fn classify_query_intent(query: &str) -> IntentProfile {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return IntentProfile {
            primary: QueryIntent::Trivial,
            temporal_or_update: false,
            preference_or_persona: false,
            multihop_or_summary: false,
            procedural: false,
            is_aggregation: false,
            is_event_ordering: false,
            is_contradiction_check: false,
            is_multi_hop_chain: false,
        };
    }

    let lower = trimmed.to_lowercase();
    let stripped = lower.trim_matches(|c: char| !c.is_alphanumeric());
    if stripped.is_empty() || TRIVIAL_UTTERANCES.contains(&stripped) {
        return IntentProfile {
            primary: QueryIntent::Trivial,
            temporal_or_update: false,
            preference_or_persona: false,
            multihop_or_summary: false,
            procedural: false,
            is_aggregation: false,
            is_event_ordering: false,
            is_contradiction_check: false,
            is_multi_hop_chain: false,
        };
    }

    let has_iso_date = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .any(|tok| {
            tok.len() == 10
                && tok.as_bytes()[4] == b'-'
                && tok.as_bytes()[7] == b'-'
                && tok
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
        });

    let temporal_or_update = has_iso_date || TEMPORAL_UPDATE_CUES.iter().any(|c| lower.contains(c));
    let preference_or_persona = PREFERENCE_PERSONA_CUES.iter().any(|c| lower.contains(c));
    let is_aggregation = AGGREGATION_CUES.iter().any(|c| lower.contains(c));
    let is_event_ordering = EVENT_ORDERING_CUES.iter().any(|c| lower.contains(c));
    let is_contradiction_check =
        !is_aggregation && CONTRADICTION_CUES.iter().any(|c| lower.contains(c));
    let of_the_count = lower.matches(" of the ").count();
    let is_multi_hop_chain =
        of_the_count >= 2 || MULTI_HOP_CHAIN_CUES.iter().any(|c| lower.contains(c));
    let multihop_or_summary = is_aggregation
        || is_event_ordering
        || is_multi_hop_chain
        || MULTIHOP_SUMMARY_CUES.iter().any(|c| lower.contains(c));
    let procedural = PROCEDURAL_CUES.iter().any(|c| lower.contains(c));

    let primary = if preference_or_persona {
        QueryIntent::PreferenceOrPersona
    } else if temporal_or_update {
        QueryIntent::TemporalOrUpdate
    } else if procedural {
        QueryIntent::Procedural
    } else if multihop_or_summary {
        QueryIntent::MultiHopOrSummary
    } else {
        QueryIntent::FactLookup
    };

    IntentProfile {
        primary,
        temporal_or_update,
        preference_or_persona,
        multihop_or_summary,
        procedural,
        is_aggregation,
        is_event_ordering,
        is_contradiction_check,
        is_multi_hop_chain,
    }
}

/// Deterministic zero-I/O query decomposition for compound multi-session and multi-entity queries.
///
/// Splits conjunction/disjunction clauses (e.g. *"X and Y"*, *"pick up or return"*) and extracts
/// distinct proper-noun entity spans so multi-session retrieval fetches evidence for every
/// sub-topic instead of letting one dominate. Returns at most 3 distinct sub-queries.
#[must_use]
pub fn decompose_query(query: &str) -> Vec<String> {
    let trimmed = query.trim();
    if trimmed.len() < 16 {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();
    let mut sub_queries: Vec<String> = Vec::new();

    for sep in [" and ", " or ", " versus ", " vs "] {
        if let Some((left, right)) = split_once_case_insensitive(trimmed, &lower, sep) {
            let l_clean = left.trim().trim_matches(|c: char| !c.is_alphanumeric());
            let r_clean = right.trim().trim_matches(|c: char| !c.is_alphanumeric());
            if content_word_count(l_clean) >= 2 && content_word_count(r_clean) >= 2 {
                push_unique(&mut sub_queries, l_clean.to_owned());
                push_unique(&mut sub_queries, r_clean.to_owned());
                break;
            }
        }
    }

    let entities = extract_entity_spans(trimmed);
    if entities.len() >= 2 {
        for ent in entities.into_iter().take(3) {
            push_unique(&mut sub_queries, ent);
        }
    }

    sub_queries.truncate(3);
    sub_queries
}

fn split_once_case_insensitive<'a>(
    raw: &'a str,
    lower: &str,
    sep: &str,
) -> Option<(&'a str, &'a str)> {
    let pos = lower.find(sep)?;
    if raw.is_char_boundary(pos) && raw.is_char_boundary(pos + sep.len()) {
        Some((&raw[..pos], &raw[pos + sep.len()..]))
    } else {
        None
    }
}

fn content_word_count(s: &str) -> usize {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .count()
}

fn extract_entity_spans(raw: &str) -> Vec<String> {
    let mut spans: Vec<String> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for (idx, tok) in raw.split_whitespace().enumerate() {
        let cleaned = tok.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '\'');
        let is_cap = cleaned.chars().next().is_some_and(char::is_uppercase)
            && cleaned.chars().count() >= 2
            && !matches!(
                cleaned,
                "How"
                    | "What"
                    | "When"
                    | "Where"
                    | "Which"
                    | "Who"
                    | "Why"
                    | "Can"
                    | "Could"
                    | "Did"
                    | "Does"
                    | "The"
                    | "This"
                    | "That"
                    | "I"
                    | "I'm"
                    | "I've"
                    | "My"
            );
        if is_cap && (idx > 0 || cleaned.chars().count() >= 4) {
            cur.push(cleaned);
        } else if !cur.is_empty() {
            spans.push(cur.join(" "));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        spans.push(cur.join(" "));
    }
    spans
}

fn push_unique(out: &mut Vec<String>, candidate: String) {
    let norm = candidate.to_lowercase();
    if !norm.is_empty() && !out.iter().any(|s| s.to_lowercase() == norm) {
        out.push(candidate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_bilingual_intents_accurately() {
        assert_eq!(
            classify_query_intent("Thanks!").primary,
            QueryIntent::Trivial
        );
        assert_eq!(classify_query_intent("شكراً").primary, QueryIntent::Trivial);

        let pref = classify_query_intent("Can you recommend a podcast for my drive?");
        assert_eq!(pref.primary, QueryIntent::PreferenceOrPersona);
        assert!(pref.preference_or_persona);

        let both = classify_query_intent("What is my current favorite restaurant?");
        assert!(both.preference_or_persona);
        assert!(both.temporal_or_update);

        let agg = classify_query_intent("How many total days did I spend camping across trips?");
        assert!(agg.is_aggregation);
        assert!(agg.multihop_or_summary);

        let subs = decompose_query(
            "How many weeks did it take to watch Marvel Cinematic Universe and Star Wars?",
        );
        assert!(subs.len() >= 2, "expected decomposed clauses, got {subs:?}");

        let temp_ar = classify_query_intent("ماذا قررنا الأسبوع الماضي؟");
        assert!(temp_ar.temporal_or_update);

        let multi = classify_query_intent("Give me an overall summary across all Q3 decisions.");
        assert_eq!(multi.primary, QueryIntent::MultiHopOrSummary);
        assert!(multi.multihop_or_summary);

        let proc_q = classify_query_intent("How to fix the failing SQL migration step?");
        assert_eq!(proc_q.primary, QueryIntent::Procedural);
        assert!(proc_q.procedural);
    }
}
