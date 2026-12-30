//! Space-isolated Living Persona Compiler subsystem (`PersonaSubsystem`).
//!
//! Implements BOTH [`IngestStage`] (write-time persona trait extraction + mandatory `on_forget`
//! scrubbing) and [`Retriever`] (`RetrieverStage::Primary`, `SignalKind::Custom`).
//!
//! Scans incoming memories in `O(lines)` time without any LLM calls to compile a Space-scoped
//! living user profile across five structured trait dimensions:
//! - [`PersonaKind::Preference`] (likes, dislikes, favorites, tastes, styles)
//! - [`PersonaKind::Health`] (allergies, medical conditions, dietary restrictions)
//! - [`PersonaKind::Background`] (therapy, family, career, location, education)
//! - [`PersonaKind::Habit`] (routines, hobbies, regular practices)
//! - [`PersonaKind::UpdateOrForget`] (explicit updates, corrections, ask-to-forget directives)
//!
//! When a recall query carries preference, recommendation, or personal-background intent,
//! [`PersonaSubsystem`] scores compiled Space-local persona facts using IDF-weighted lexical
//! and category-affinity matching — surfacing implicit user traits that raw keyword search misses.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::pipeline::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use crate::pipeline::ingest::IngestStage;
use crate::pipeline::intent::classify_query_intent;
use crate::pipeline::retrievers::Retriever;

/// Category of an extracted living persona trait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonaKind {
    /// Stated likes, dislikes, favorites, or recommendation criteria.
    Preference,
    /// Allergies, medical conditions, or dietary constraints.
    Health,
    /// Personal history, therapy background, family, career, or sensitive context.
    Background,
    /// Recurring habits, routines, or hobbies.
    Habit,
    /// Explicit preference updates, corrections, or forget requests.
    UpdateOrForget,
}

/// One compiled living-persona signal linked back to its source fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonaSignal {
    /// Source fact identifier inside the authorized Space.
    pub fact_id: String,
    /// Trait category.
    pub kind: PersonaKind,
    /// Compact normalized excerpt of the persona statement.
    pub excerpt: String,
    /// Write timestamp (Unix seconds) used to prioritize newer updates.
    pub updated_at: i64,
}

#[derive(Debug, Default)]
struct SpacePersonaIndex {
    /// `fact_id -> (updated_at, signals, content_tokens)`
    entries: BTreeMap<String, (i64, Vec<PersonaSignal>, BTreeSet<String>)>,
    /// `token -> set of persona-bearing fact_ids`
    token_postings: BTreeMap<String, BTreeSet<String>>,
    /// `kind -> set of persona-bearing fact_ids`
    kind_postings: BTreeMap<PersonaKind, BTreeSet<String>>,
}

impl SpacePersonaIndex {
    fn insert(
        &mut self,
        fact_id: &str,
        updated_at: i64,
        signals: Vec<PersonaSignal>,
        tokens: BTreeSet<String>,
    ) {
        self.remove(fact_id);
        if signals.is_empty() {
            return;
        }
        for sig in &signals {
            self.kind_postings
                .entry(sig.kind)
                .or_default()
                .insert(fact_id.to_owned());
        }
        for tok in &tokens {
            self.token_postings
                .entry(tok.clone())
                .or_default()
                .insert(fact_id.to_owned());
        }
        self.entries
            .insert(fact_id.to_owned(), (updated_at, signals, tokens));
    }

    fn remove(&mut self, fact_id: &str) {
        if let Some((_, old_signals, old_tokens)) = self.entries.remove(fact_id) {
            for sig in old_signals {
                if let Some(set) = self.kind_postings.get_mut(&sig.kind) {
                    set.remove(fact_id);
                    if set.is_empty() {
                        self.kind_postings.remove(&sig.kind);
                    }
                }
            }
            for tok in old_tokens {
                if let Some(set) = self.token_postings.get_mut(&tok) {
                    set.remove(fact_id);
                    if set.is_empty() {
                        self.token_postings.remove(&tok);
                    }
                }
            }
        }
    }
}

/// Space-isolated zero-LLM Living Persona Compiler (`IngestStage` + `Retriever`).
#[derive(Debug)]
pub struct PersonaSubsystem {
    /// Maximum persona candidates emitted per query (default `12`).
    pub max_candidates: usize,
    /// Output score scale on preference/persona queries (default `0.42`).
    pub preference_scale: f64,
    /// Output score scale on non-preference queries when strong token overlap occurs (default `0.18`).
    pub ambient_scale: f64,
    spaces: RwLock<BTreeMap<String, SpacePersonaIndex>>,
}

impl Default for PersonaSubsystem {
    fn default() -> Self {
        Self {
            max_candidates: 8,
            preference_scale: 0.16,
            ambient_scale: 0.08,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl PersonaSubsystem {
    /// Returns a snapshot of all currently compiled living persona signals inside `space`,
    /// ordered newest first.
    pub fn compiled_profile(&self, space: &str) -> Vec<PersonaSignal> {
        let Ok(guard) = self.spaces.read() else {
            return Vec::new();
        };
        let Some(idx) = guard.get(space) else {
            return Vec::new();
        };
        let mut out: Vec<PersonaSignal> = idx
            .entries
            .values()
            .flat_map(|(_, sigs, _)| sigs.iter().cloned())
            .collect();
        out.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.fact_id.cmp(&b.fact_id))
        });
        out
    }

    /// Returns the number of persona-bearing facts currently indexed inside `space`.
    pub fn indexed_fact_count(&self, space: &str) -> usize {
        self.spaces
            .read()
            .ok()
            .and_then(|map| map.get(space).map(|idx| idx.entries.len()))
            .unwrap_or(0)
    }
}

impl IngestStage for PersonaSubsystem {
    fn id(&self) -> &'static str {
        "living_persona"
    }

    fn description(&self) -> &'static str {
        "Space-isolated Living Persona Compiler tracking preferences, health, habits, and updates with tombstone scrubbing"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let (signals, tokens) =
            extract_persona_signals(&event.fact.id, &event.fact.value, event.fact.updated_at);
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("living_persona lock poisoned".to_owned()))?;
        let idx = guard.entry(event.space.to_owned()).or_default();
        for old_id in event.superseded_fact_ids {
            idx.remove(old_id);
        }
        if signals.is_empty() {
            idx.remove(&event.fact.id);
        } else {
            idx.insert(&event.fact.id, event.fact.updated_at, signals, tokens);
        }
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("living_persona lock poisoned".to_owned()))?;
        if let Some(idx) = guard.get_mut(event.space) {
            idx.remove(event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for PersonaSubsystem {
    fn id(&self) -> &'static str {
        "living_persona"
    }

    fn description(&self) -> &'static str {
        "Retrieves compiled living user-persona traits for preference, recommendation, and personal background queries"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Custom
    }

    #[allow(clippy::too_many_lines)]
    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        if ctx.query.trim().is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let intent = classify_query_intent(ctx.query);
        let target_kinds = infer_query_persona_kinds(ctx.query);
        // Only activate aggressively on preference/persona queries or when specific persona
        // categories (health/therapy/updates) are explicitly queried.
        if !intent.preference_or_persona && target_kinds.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let guard = self
            .spaces
            .read()
            .map_err(|_| MemoryError::Storage("living_persona lock poisoned".to_owned()))?;
        let Some(idx) = guard.get(ctx.space) else {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        };
        if idx.entries.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        #[allow(clippy::cast_precision_loss)]
        let total_docs = idx.entries.len() as f64;
        let q_tokens = tokenize_persona(ctx.query);

        let mut scores: BTreeMap<&str, f64> = BTreeMap::new();
        let mut token_matches: BTreeMap<&str, usize> = BTreeMap::new();

        // 1. IDF-weighted overlap against compiled persona statement tokens.
        for tok in &q_tokens {
            let Some(postings) = idx.token_postings.get(tok) else {
                continue;
            };
            #[allow(clippy::cast_precision_loss)]
            let df = postings.len() as f64;
            let idf = ((total_docs + 1.0) / (df + 0.5)).ln().max(0.25);
            for fid in postings {
                *scores.entry(fid.as_str()).or_insert(0.0) += idf;
                *token_matches.entry(fid.as_str()).or_insert(0) += 1;
            }
        }

        // 2. Category affinity bonus ONLY when the persona-bearing fact ALSO shares concrete
        //    query content tokens (prevents generic "I like..." sessions from crowding out exact matches).
        for kind in &target_kinds {
            if let Some(postings) = idx.kind_postings.get(kind) {
                for fid in postings {
                    if token_matches.contains_key(fid.as_str()) {
                        let bonus = if *kind == PersonaKind::UpdateOrForget {
                            0.80
                        } else {
                            0.45
                        };
                        *scores.entry(fid.as_str()).or_insert(0.0) += bonus;
                    }
                }
            }
        }

        if scores.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        // Slight recency preference among persona signals so latest updated preferences win.
        let min_ts = idx
            .entries
            .values()
            .map(|(ts, _, _)| *ts)
            .min()
            .unwrap_or(0);
        let max_ts = idx
            .entries
            .values()
            .map(|(ts, _, _)| *ts)
            .max()
            .unwrap_or(0);
        #[allow(clippy::cast_precision_loss)]
        let ts_span = (max_ts - min_ts).max(1) as f64;

        let mut ranked: Vec<(String, f64)> = scores
            .into_iter()
            .filter_map(|(fid, raw)| {
                let matched = token_matches.get(fid).copied().unwrap_or(0);
                // Require at least 1 overlapping content token on preference queries and >= 2 on ambient queries.
                let min_overlap = if intent.preference_or_persona { 1 } else { 2 };
                if matched < min_overlap {
                    return None;
                }
                let recency = idx.entries.get(fid).map_or(0.5, |(ts, _, _)| {
                    #[allow(clippy::cast_precision_loss)]
                    {
                        ((*ts - min_ts) as f64 / ts_span).clamp(0.0, 1.0)
                    }
                });
                let total = raw * (0.90 + 0.15 * recency);
                Some((fid.to_owned(), total))
            })
            .collect();
        drop(guard);

        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(self.max_candidates);

        let max_score = ranked
            .iter()
            .map(|(_, s)| *s)
            .fold(0.0_f64, f64::max)
            .max(1e-6);
        let scale = if intent.preference_or_persona {
            self.preference_scale
        } else {
            self.ambient_scale
        };

        let candidates = ranked
            .into_iter()
            .map(|(fact_id, raw)| {
                let norm = (raw / max_score).clamp(0.0, 1.0) * scale;
                Candidate {
                    fact_id,
                    score: norm,
                    raw_score: Some(raw),
                    signal: SignalKind::Custom,
                }
            })
            .collect();

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

const PREF_LINE_CUES: &[&str] = &[
    "i prefer",
    "i really like",
    "i love ",
    "i enjoy",
    "i hate",
    "i dislike",
    "i can't stand",
    "i cannot stand",
    "my favorite",
    "my favourite",
    "i'm a big fan",
    "i am a big fan",
    "i avoid ",
    "not a fan of",
    "don't like ",
    "do not like ",
    "i'm into ",
    "i am into ",
    "i follow ",
    "i've been watching",
    "i've been reading",
    "i own ",
    "i have a few ",
    "helps me relax",
    "helps me unwind",
    "takes part in",
    "أفضل",
    "أحب",
    "لا أحب",
];

const HEALTH_LINE_CUES: &[&str] = &[
    "allergic",
    "allergy",
    "allergies",
    "diagnosed",
    "medication",
    "prescription",
    "chronic",
    "vegetarian",
    "vegan",
    "gluten-free",
    "lactose",
    "diabetic",
    "asthma",
    "migraine",
    "headache",
    "insomnia",
    "back pain",
    "injury",
    "condition",
    "blood pressure",
    "hypertension",
    "surgery",
    "family history",
    "history of",
    "doctor told me",
    "my doctor",
    "physical therapy",
    "حساسية",
];

const BACKGROUND_LINE_CUES: &[&str] = &[
    "my therapist",
    "in therapy",
    "counselor",
    "counselling",
    "counseling",
    "anxiety",
    "depression",
    "grew up",
    "my background",
    "my family",
    "my partner",
    "my spouse",
    "my wife",
    "my husband",
    "my sister",
    "my brother",
    "my parents",
    "my father",
    "my mother",
    "my dad",
    "my mom",
    "aging parents",
    "caregiving",
    "i work as",
    "i'm a ",
    "i am a ",
    "my job",
    "my career",
];

const HABIT_LINE_CUES: &[&str] = &[
    "i usually",
    "every morning",
    "every evening",
    "every weekend",
    "every day",
    "my routine",
    "my hobby",
    "my hobbies",
    "in my free time",
    "on weekends",
    "i practice ",
    "i collect ",
    "regularly ",
    "subscribe to",
    "subscribes to",
    "i play ",
    "finds comfort",
    "tinkering with",
];

const UPDATE_FORGET_CUES: &[&str] = &[
    "please forget",
    "forget that",
    "don't remember",
    "do not remember",
    "never mind",
    "actually i",
    "i switched to",
    "i changed my",
    "i no longer",
    "anymore",
    "stopped ",
    "used to ",
    "instead of",
    "updated my",
    "moved to",
    "انسى",
    "تجاهل",
];

fn extract_persona_signals(
    fact_id: &str,
    value: &str,
    updated_at: i64,
) -> (Vec<PersonaSignal>, BTreeSet<String>) {
    let mut signals: Vec<PersonaSignal> = Vec::new();
    let mut tokens: BTreeSet<String> = BTreeSet::new();

    for line in value.lines() {
        let trimmed = line.trim();
        if trimmed.len() < 12 {
            continue;
        }
        let lower = trimmed.to_lowercase();
        // Skip pure assistant boilerplate lines when structured as dialogue turns.
        if lower.starts_with("assistant:") {
            continue;
        }

        let mut matched_kinds: Vec<PersonaKind> = Vec::new();
        if UPDATE_FORGET_CUES.iter().any(|c| lower.contains(c)) {
            matched_kinds.push(PersonaKind::UpdateOrForget);
        }
        if HEALTH_LINE_CUES.iter().any(|c| lower.contains(c)) {
            matched_kinds.push(PersonaKind::Health);
        }
        if BACKGROUND_LINE_CUES.iter().any(|c| lower.contains(c)) {
            matched_kinds.push(PersonaKind::Background);
        }
        if PREF_LINE_CUES.iter().any(|c| lower.contains(c)) {
            matched_kinds.push(PersonaKind::Preference);
        }
        if HABIT_LINE_CUES.iter().any(|c| lower.contains(c)) {
            matched_kinds.push(PersonaKind::Habit);
        }

        if !matched_kinds.is_empty() {
            for tok in tokenize_persona(trimmed) {
                tokens.insert(tok);
            }
            let excerpt: String = trimmed.chars().take(200).collect();
            for kind in matched_kinds {
                if signals.len() < 12 {
                    signals.push(PersonaSignal {
                        fact_id: fact_id.to_owned(),
                        kind,
                        excerpt: excerpt.clone(),
                        updated_at,
                    });
                }
            }
        }
    }

    (signals, tokens)
}

fn infer_query_persona_kinds(query: &str) -> Vec<PersonaKind> {
    let lower = query.to_lowercase();
    let mut kinds = Vec::new();
    if HEALTH_LINE_CUES.iter().any(|c| lower.contains(c))
        || lower.contains("medical")
        || lower.contains("health")
        || lower.contains("diet")
        || lower.contains("food")
    {
        kinds.push(PersonaKind::Health);
    }
    if lower.contains("therap")
        || lower.contains("background")
        || lower.contains("sensitive")
        || lower.contains("family")
        || lower.contains("career")
    {
        kinds.push(PersonaKind::Background);
    }
    if lower.contains("prefer")
        || lower.contains("recommend")
        || lower.contains("suggest")
        || lower.contains("favorite")
        || lower.contains("favourite")
        || lower.contains("like")
        || lower.contains("enjoy")
        || lower.contains("gift")
    {
        kinds.push(PersonaKind::Preference);
    }
    if lower.contains("habit")
        || lower.contains("routine")
        || lower.contains("hobby")
        || lower.contains("hobbies")
        || lower.contains("usually")
    {
        kinds.push(PersonaKind::Habit);
    }
    if lower.contains("forget")
        || lower.contains("updated")
        || lower.contains("switched")
        || lower.contains("changed")
        || lower.contains("no longer")
        || lower.contains("currently")
    {
        kinds.push(PersonaKind::UpdateOrForget);
    }
    kinds
}

const PERSONA_STOPWORDS: &[&str] = &[
    "about",
    "actually",
    "also",
    "always",
    "and",
    "any",
    "are",
    "assistant",
    "because",
    "been",
    "but",
    "can",
    "could",
    "did",
    "does",
    "dont",
    "for",
    "from",
    "get",
    "got",
    "had",
    "has",
    "have",
    "her",
    "here",
    "him",
    "his",
    "how",
    "into",
    "its",
    "just",
    "know",
    "like",
    "make",
    "more",
    "most",
    "much",
    "not",
    "now",
    "one",
    "only",
    "other",
    "our",
    "out",
    "really",
    "recommend",
    "recommendation",
    "said",
    "she",
    "should",
    "some",
    "suggest",
    "suggestion",
    "tell",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "think",
    "this",
    "those",
    "time",
    "too",
    "user",
    "very",
    "want",
    "was",
    "way",
    "well",
    "were",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "will",
    "with",
    "would",
    "you",
    "your",
];

fn tokenize_persona(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|t| PERSONA_STOPWORDS.binary_search(&t.as_str()).is_err())
        .collect()
}
