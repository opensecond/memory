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

    let temporal_or_update =
        has_iso_date || TEMPORAL_UPDATE_CUES.iter().any(|c| lower.contains(c));
    let preference_or_persona = PREFERENCE_PERSONA_CUES.iter().any(|c| lower.contains(c));
    let multihop_or_summary = MULTIHOP_SUMMARY_CUES.iter().any(|c| lower.contains(c));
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
