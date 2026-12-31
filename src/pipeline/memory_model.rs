//! Local small cognitive memory model client (`[OBSERVE]`, `[REFLECT]`, `[RECALL_GATE]`).
//!
//! Replaces overlapping English-only heuristic extraction, timeline, persona, ledger, and
//! verification tables with a single OpenAI-compatible local small model (default:
//! `opensecond-memory-4b-v1`, fine-tuned from `Qwen/Qwen3-4B-Instruct-2507` across English,
//! Arabic, and Code).
//!
//! # Three Unified Tasks
//! - **`[OBSERVE]`** (async, off hot path): Extracts atomic, coreference-resolved,
//!   epistemically tagged events (`USER_FACT`, `USER_GOAL`, `USER_RULE`, `STATE_UPDATE`,
//!   `CONTRADICTION`, `ASSISTANT_SUGGESTION`) with partial-JSON-array salvage so long
//!   sessions never drop extracted events on token boundaries.
//! - **`[REFLECT]`** (async, sleep-time): Synthesizes cross-session observations into a
//!   bounded 4-section Living Observational Memory Card preserving chronological order,
//!   epistemic tags (`[ASSISTANT_UNCONFIRMED]`, `[USER_RULE]`), `old -> new` state updates,
//!   and `[CONTRADICTION_UNRESOLVED]` pairs.
//! - **`[RECALL_GATE]`** (read-time, compact JSON): Routes multilingual queries in a single
//!   short completion (`need_card`, `need_hops`, `mode`, optional 2–6 word bridge query `q2`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::pipeline::consolidator::{
    ConsolidationOutput, compile_rollups_from_episodes, consolidate_facts_deterministic,
};
use crate::types::{EpisodeItem, FactRecord, LivingRollup, RollupKind};

/// Default local model identifier expected on an OpenAI-compatible inference server.
pub const DEFAULT_MEMORY_MODEL: &str = "opensecond-memory-4b-v1";

/// Canonical system prompt for the `[OBSERVE]` write/consolidation task.
pub const SYSTEM_OBSERVE: &str = "[OBSERVE]\n\
You are OpenSecond's atomic memory observer. Given one raw conversation session (English, Arabic, Code, or mixed), extract EVERY durable memory event as strict JSON matching:\n\
{\"session_id\": \"...\", \"session_date\": \"...\", \"events\": [{\"turn\": \"T#\", \"kind\": \"...\", \"subject\": \"user|assistant|third_party\", \"text\": \"...\", \"event_date\": \"optional\", \"supersedes\": \"optional\"}]}\n\
\n\
Strict epistemic rules:\n\
1. USER_FACT: ONLY actions, owned items, completed milestones, metrics, dates, counts, or identity details explicitly confirmed by the user.\n\
2. USER_GOAL: Future plans, wishes, or unconfirmed intentions stated by the user (never label as USER_FACT).\n\
3. USER_RULE: Explicit standing instructions/formatting/unit preferences stated by the user.\n\
4. STATE_UPDATE: Explicit change, upgrade, migration, cancellation, or numeric/status update (set \"supersedes\" to the old value).\n\
5. CONTRADICTION: Explicit user self-denial or conflict with a prior statement in the session (quote BOTH sides verbatim; never silently resolve).\n\
6. ASSISTANT_SUGGESTION: Any code example, config, rule list, or recommendation proposed ONLY by the assistant and NOT confirmed as adopted by the user.\n\
7. Preserve exact names, numbers, versions, dates, turn IDs, and the original language (do not translate Arabic into English unless mixed in the source). Resolve pronouns to explicit entities. Emit JSON ONLY.";

/// Canonical system prompt for the `[REFLECT]` sleep-time consolidation task.
pub const SYSTEM_REFLECT: &str = "[REFLECT]\n\
You are OpenSecond's sleep-time memory consolidator. Given an existing Living Observational Memory Card (or \"NONE\") and new [OBSERVE] session events, output an updated Living Observational Memory Card in compact Markdown (<= 5500 chars) with EXACTLY these 4 sections:\n\
\n\
## 1. Chronological Atomic Timeline\n\
Dated/turn-tagged atomic bullets in strict chronological order (`[S#|T# | YYYY-MM-DD] ...`) preserving topic progression, exact item lists for multi-session counting, and event sequence.\n\
\n\
## 2. Confirmed User Facts, Goals & Rules\n\
Every bullet MUST start with an explicit epistemic tag:\n\
- `[USER_FACT]` confirmed user actions, owned items, metrics, entities, versions\n\
- `[USER_GOAL]` unconfirmed plans/wishes\n\
- `[USER_RULE]` explicit standing user instructions (quoted verbatim)\n\
- `[ASSISTANT_UNCONFIRMED]` assistant examples/configs/recommendations NOT confirmed adopted by the user (never merge into `[USER_FACT]`)\n\
\n\
## 3. State Updates & Supersessions\n\
Explicit `old -> new` transitions with dates/turns (`[S#|T#]`).\n\
\n\
## 4. Unresolved Contradictions & Denials\n\
Every conflict MUST start with `[CONTRADICTION_UNRESOLVED]` quoting BOTH the earlier claim/evidence AND the later denial verbatim with turn/session citations. Never silently resolve contradictions.\n\
\n\
Preserve exact numbers, versions, dates, names, and source language (English, Arabic, Code). Do not invent facts.";

/// Canonical system prompt for the `[RECALL_GATE]` read-time router task.
pub const SYSTEM_RECALL_GATE: &str = "[RECALL_GATE]\n\
You are OpenSecond's ultra-fast memory recall router. Given a user query, retrieved top-K snippet summaries, and whether a Living Observational Card is available, output ONLY compact JSON:\n\
{\"need_card\": true|false, \"need_hops\": 0|1, \"mode\": \"direct|multi_session|temporal|contradiction|abstain_check\", \"q2\": \"2-6 word bridge query or empty string\"}\n\
Rules:\n\
- Set need_card=true for multi-session counts/lists, chronological ordering, timeline/temporal math, state updates, user preferences/rules, or contradiction checks.\n\
- Set need_hops=1 and a concise q2 (in the query's language) ONLY when top-K snippets clearly miss a linked entity, earlier turn, or counterpart claim needed to answer.\n\
- Set mode=\"abstain_check\" when the query asks for specific details that may only exist as unconfirmed assistant suggestions or may be absent.\n\
Emit compact single-line JSON ONLY.";

/// Configuration for connecting to an OpenAI-compatible local cognitive memory model server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryModelConfig {
    /// Base URL of the OpenAI-compatible server (e.g. `http://127.0.0.1:18997`).
    pub base_url: String,
    /// Model alias/name (defaults to [`DEFAULT_MEMORY_MODEL`]).
    pub model: String,
    /// Optional Bearer API key.
    #[serde(skip_serializing)]
    pub api_key: Option<String>,
    /// Timeout in milliseconds for `[OBSERVE]` / `[REFLECT]` calls (default `45_000`).
    pub observe_timeout_ms: u64,
    /// Timeout in milliseconds for hot-path `[RECALL_GATE]` calls (default `2_500`).
    pub gate_timeout_ms: u64,
}

impl MemoryModelConfig {
    /// Builds a configuration with sensible local inference timeouts.
    #[must_use]
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: None,
            observe_timeout_ms: 45_000,
            gate_timeout_ms: 2_500,
        }
    }
}

/// Epistemic classification assigned by the `[OBSERVE]` model to every extracted event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EpistemicKind {
    /// Confirmed user action, owned item, completed event, metric, version, or date.
    #[serde(rename = "USER_FACT")]
    UserFact,
    /// Unconfirmed future plan, wish, or desire stated by the user.
    #[serde(rename = "USER_GOAL")]
    UserGoal,
    /// Explicit standing user instruction or formatting/unit preference.
    #[serde(rename = "USER_RULE")]
    UserRule,
    /// Explicit state change, upgrade, cancellation, or numeric/status update.
    #[serde(rename = "STATE_UPDATE")]
    StateUpdate,
    /// Explicit user self-denial or conflict against an earlier statement.
    #[serde(rename = "CONTRADICTION")]
    Contradiction,
    /// Assistant-only suggestion/example NOT confirmed as adopted by the user.
    #[serde(rename = "ASSISTANT_SUGGESTION")]
    AssistantSuggestion,
}

impl EpistemicKind {
    /// Canonical uppercase epistemic tag label used in cards and rollups.
    #[must_use]
    pub const fn as_tag(self) -> &'static str {
        match self {
            Self::UserFact => "USER_FACT",
            Self::UserGoal => "USER_GOAL",
            Self::UserRule => "USER_RULE",
            Self::StateUpdate => "STATE_UPDATE",
            Self::Contradiction => "CONTRADICTION",
            Self::AssistantSuggestion => "ASSISTANT_UNCONFIRMED",
        }
    }

    /// Lowercase category bucket for structured L1 [`EpisodeItem`] indexing.
    #[must_use]
    pub const fn item_category(self) -> &'static str {
        match self {
            Self::UserFact => "user_fact",
            Self::UserGoal => "user_goal",
            Self::UserRule => "user_rule",
            Self::StateUpdate => "state_update",
            Self::Contradiction => "contradiction",
            Self::AssistantSuggestion => "assistant_unconfirmed",
        }
    }
}

/// One atomic epistemically-tagged event extracted by `[OBSERVE]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedEvent {
    /// Source turn label (e.g. `"T3"`).
    pub turn: String,
    /// Epistemic status of the event.
    pub kind: EpistemicKind,
    /// Speaker/subject (`"user"`, `"assistant"`, or `"third_party"`).
    pub subject: String,
    /// Concise, coreference-resolved event description in the source language.
    pub text: String,
    /// Optional event occurrence date (`YYYY-MM-DD`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_date: Option<String>,
    /// Optional prior value superseded by a `STATE_UPDATE`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
}

/// Structured output emitted by `[OBSERVE]` for one session or session chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedSession {
    /// Session identifier.
    pub session_id: String,
    /// Session date string.
    pub session_date: String,
    /// Chronologically ordered atomic events.
    pub events: Vec<ObservedEvent>,
}

/// Routing mode returned by `[RECALL_GATE]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallGateMode {
    /// Direct factual lookup satisfied by Stage-1 hits.
    Direct,
    /// Cross-session counting, enumeration, or aggregation.
    MultiSession,
    /// Temporal reasoning, ordering, or bi-temporal state update.
    Temporal,
    /// Potential self-contradiction or claim-vs-denial check.
    Contradiction,
    /// Potential abstention or assistant-suggestion provenance check.
    AbstainCheck,
}

impl RecallGateMode {
    /// Stable lowercase identifier for telemetry traces.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::MultiSession => "multi_session",
            Self::Temporal => "temporal",
            Self::Contradiction => "contradiction",
            Self::AbstainCheck => "abstain_check",
        }
    }
}

/// Compact routing decision emitted by `[RECALL_GATE]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallGateDecision {
    /// Whether the Living Observational Memory Card / L2 rollups should be attached.
    pub need_card: bool,
    /// `0` (fast path) or `1` (execute one bounded bridge micro-query `q2`).
    pub need_hops: u8,
    /// Predicted cognitive recall mode.
    pub mode: RecallGateMode,
    /// Optional 2–6 word second-hop bridge query in the user's language (`""` when `need_hops == 0`).
    pub q2: String,
}

/// Async HTTP client for OpenSecond's unified local cognitive memory model.
#[derive(Debug, Clone)]
pub struct HttpMemoryModel {
    observe_client: reqwest::Client,
    gate_client: reqwest::Client,
    endpoint_url: String,
    model: String,
    api_key: Option<String>,
}

impl HttpMemoryModel {
    /// Builds a new [`HttpMemoryModel`] client from `cfg`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `base_url` or `model` is empty.
    pub fn new(cfg: MemoryModelConfig) -> Result<Self, MemoryError> {
        let trimmed = cfg.base_url.trim().trim_end_matches('/');
        let model = cfg.model.trim();
        if trimmed.is_empty() || model.is_empty() {
            return Err(MemoryError::InvalidInput(
                "memory model base_url and model must be non-empty".to_owned(),
            ));
        }
        let endpoint_url = if trimmed.ends_with("/v1/chat/completions") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/v1/chat/completions")
        };
        let observe_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(
                cfg.observe_timeout_ms.max(2_000),
            ))
            .build()
            .map_err(|e| MemoryError::Storage(format!("build memory model client: {e}")))?;
        let gate_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(
                cfg.gate_timeout_ms.max(500),
            ))
            .build()
            .map_err(|e| MemoryError::Storage(format!("build recall gate client: {e}")))?;

        Ok(Self {
            observe_client,
            gate_client,
            endpoint_url,
            model: model.to_owned(),
            api_key: cfg.api_key,
        })
    }

    /// Returns the configured model alias/name.
    #[must_use]
    pub fn model_name(&self) -> &str {
        &self.model
    }

    /// Returns the backend label recorded in `consolidation_cursors`.
    #[must_use]
    pub fn backend_label(&self) -> String {
        format!("memory_model:{}", self.model)
    }

    /// Runs `[OBSERVE]` on one session transcript, returning validated (or salvaged) events.
    pub async fn observe_session(
        &self,
        session_id: &str,
        session_date: &str,
        transcript: &str,
    ) -> Option<ObservedSession> {
        let compact = compact_transcript_for_observe(transcript, 3_600);
        if compact.is_empty() {
            return None;
        }
        let user_prompt =
            format!("session_id: {session_id}\nsession_date: {session_date}\n{compact}");
        let raw = self
            .complete(
                &self.observe_client,
                SYSTEM_OBSERVE,
                &user_prompt,
                900,
                1.05,
            )
            .await?;
        parse_or_salvage_observe_json(&raw, session_id, session_date)
    }

    /// Runs `[REFLECT]` to synthesize an updated 4-section Living Observational Memory Card.
    pub async fn reflect_card(
        &self,
        existing_card: &str,
        observed_sessions_jsonl: &str,
    ) -> Option<String> {
        let prior = if existing_card.trim().is_empty() {
            "NONE"
        } else {
            existing_card.trim()
        };
        let user_prompt = format!(
            "Existing Living Observational Memory Card:\n{prior}\n\nNew [OBSERVE] Session Events:\n{observed_sessions_jsonl}"
        );
        let raw = self
            .complete(
                &self.observe_client,
                SYSTEM_REFLECT,
                &user_prompt,
                1_800,
                1.06,
            )
            .await?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(truncate_chars(trimmed, 5_600))
        }
    }

    /// Runs `[RECALL_GATE]` on the read path (`max_tokens = 48`, bounded fast timeout).
    pub async fn route_recall(
        &self,
        query: &str,
        top_snippet_summaries: &[String],
        has_card: bool,
    ) -> Option<RecallGateDecision> {
        let mut user_prompt = format!(
            "query: {}\nhas_card: {}\ntop_k_snippets:\n",
            query.trim(),
            has_card
        );
        if top_snippet_summaries.is_empty() {
            user_prompt.push_str("- (none)\n");
        } else {
            for (idx, s) in top_snippet_summaries.iter().take(6).enumerate() {
                let _ = writeln!(user_prompt, "- [{}] {}", idx + 1, truncate_chars(s, 180));
            }
        }
        let raw = self
            .complete(&self.gate_client, SYSTEM_RECALL_GATE, &user_prompt, 48, 1.0)
            .await?;
        parse_recall_gate_json(&raw)
    }

    /// Consolidates one Space's active Level-0 facts using the local 4B model (`[OBSERVE]` ->
    /// structured L1 `EpisodeCard`s -> L2 `LivingRollup`s + optional `[REFLECT]` card),
    /// gracefully falling back to the lightweight deterministic builder per episode if the
    /// local model endpoint is unreachable.
    #[allow(clippy::too_many_lines)]
    pub async fn consolidate_facts(
        &self,
        space: &str,
        facts: &[FactRecord],
        now_secs: i64,
    ) -> ConsolidationOutput {
        let mut base = consolidate_facts_deterministic(space, facts, now_secs);
        if base.episode_cards.is_empty() {
            return base;
        }
        let fact_map: BTreeMap<&str, &FactRecord> =
            facts.iter().map(|f| (f.id.as_str(), f)).collect();

        let mut observed_json_lines: Vec<String> = Vec::new();
        let mut any_model_ok = false;

        for card in &mut base.episode_cards {
            let mut transcript = String::new();
            for (turn_idx, fid) in card.source_fact_ids.iter().enumerate() {
                if let Some(f) = fact_map.get(fid.as_str()) {
                    let body = if f.value.trim().is_empty() {
                        f.title.trim()
                    } else {
                        f.value.trim()
                    };
                    let _ = writeln!(
                        transcript,
                        "[T{}] user: {}",
                        turn_idx + 1,
                        truncate_chars(body, 650)
                    );
                    if transcript.chars().count() >= 3_200 {
                        break;
                    }
                }
            }
            if transcript.is_empty() {
                continue;
            }
            let Some(obs) = self
                .observe_session(&card.session_id, &card.occurred_at, &transcript)
                .await
            else {
                continue;
            };
            if obs.events.is_empty() {
                continue;
            }
            any_model_ok = true;
            if let Ok(line) = serde_json::to_string(&obs) {
                observed_json_lines.push(line);
            }

            let anchor_fid = card
                .source_fact_ids
                .first()
                .cloned()
                .unwrap_or_else(|| card.id.clone());

            // Replace heuristic-derived items/denials with model's epistemically-tagged events.
            let mut summary_parts: Vec<String> = Vec::new();
            let mut items: Vec<EpisodeItem> = Vec::new();
            let mut categories: BTreeSet<String> = BTreeSet::new();
            let mut denials: Vec<(String, String)> = Vec::new();

            for ev in &obs.events {
                let text = truncate_chars(ev.text.trim(), 220);
                if text.is_empty() {
                    continue;
                }
                let cat = ev.kind.item_category().to_owned();
                categories.insert(cat.clone());
                let detail = match (&ev.event_date, &ev.supersedes) {
                    (Some(d), Some(sup)) => {
                        format!("[{} | {d}] {text} (supersedes: {sup})", ev.kind.as_tag())
                    }
                    (Some(d), None) => format!("[{} | {d}] {text}", ev.kind.as_tag()),
                    (None, Some(sup)) => {
                        format!("[{}] {text} (supersedes: {sup})", ev.kind.as_tag())
                    }
                    (None, None) => format!("[{}] {text}", ev.kind.as_tag()),
                };
                if matches!(
                    ev.kind,
                    EpistemicKind::UserFact
                        | EpistemicKind::StateUpdate
                        | EpistemicKind::UserRule
                        | EpistemicKind::Contradiction
                ) && summary_parts.len() < 3
                {
                    summary_parts.push(detail.clone());
                }
                if ev.kind == EpistemicKind::Contradiction {
                    denials.push((anchor_fid.clone(), detail.clone()));
                }
                items.push(EpisodeItem {
                    category: cat,
                    item: truncate_chars(&text, 96),
                    action: ev.kind.as_tag().to_lowercase(),
                    date: ev
                        .event_date
                        .clone()
                        .unwrap_or_else(|| card.occurred_at.clone()),
                    detail,
                    source_fact_id: anchor_fid.clone(),
                });
            }

            if !summary_parts.is_empty() {
                card.summary_md = truncate_chars(&summary_parts.join(" | "), 320);
            }
            if !items.is_empty() {
                card.items = items;
            }
            if !categories.is_empty() {
                card.categories = categories.into_iter().collect();
            }
            if !denials.is_empty() {
                card.denials = denials;
            }
            card.updated_at = now_secs;
        }

        let mut rollups = compile_rollups_from_episodes(space, &base.episode_cards, now_secs);

        // If the local model observed sessions cleanly and total payload fits comfortably,
        // also synthesize a unified Living Observational Memory Card via `[REFLECT]`.
        if any_model_ok && !observed_json_lines.is_empty() && observed_json_lines.len() <= 12 {
            let joined = observed_json_lines.join("\n");
            if let Some(card_md) = self.reflect_card("NONE", &joined).await {
                let all_fids: Vec<String> = base
                    .episode_cards
                    .iter()
                    .flat_map(|c| c.source_fact_ids.iter().cloned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                rollups.push(LivingRollup {
                    space: space.to_owned(),
                    kind: RollupKind::TopicArc,
                    rollup_key: "observational_memory_card".to_owned(),
                    title: "Living Observational Memory Card".to_owned(),
                    body_md: card_md,
                    item_count: base.episode_cards.len(),
                    source_fact_ids: all_fids,
                    version: 1,
                    updated_at: now_secs,
                });
            }
        }

        base.living_rollups = rollups;
        base
    }

    async fn complete(
        &self,
        client: &reqwest::Client,
        system_prompt: &str,
        user_prompt: &str,
        max_tokens: u32,
        repeat_penalty: f32,
    ) -> Option<String> {
        let body = serde_json::json!({
            "model": self.model,
            "temperature": 0.0,
            "max_tokens": max_tokens,
            "repeat_penalty": repeat_penalty,
            "stream": false,
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        });

        let mut req = client.post(&self.endpoint_url).json(&body);
        if let Some(ref key) = self.api_key {
            req = req.bearer_auth(key);
        }

        let resp = match req.send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                tracing::warn!("local memory model HTTP {}", r.status());
                return None;
            }
            Err(err) => {
                tracing::warn!("local memory model request failed: {err}");
                return None;
            }
        };

        let val: serde_json::Value = resp.json().await.ok()?;
        val.pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    }
}

/// Parses an `[OBSERVE]` JSON completion, falling back to partial-array event salvage if
/// output was truncated near `max_tokens` or wrapped in Markdown code fences.
#[must_use]
pub fn parse_or_salvage_observe_json(
    raw: &str,
    fallback_session_id: &str,
    fallback_session_date: &str,
) -> Option<ObservedSession> {
    let cleaned = strip_code_fences(raw);
    if let Ok(mut parsed) = serde_json::from_str::<ObservedSession>(cleaned) {
        if parsed.session_id.trim().is_empty() {
            fallback_session_id.clone_into(&mut parsed.session_id);
        }
        if parsed.session_date.trim().is_empty() {
            fallback_session_date.clone_into(&mut parsed.session_date);
        }
        parsed.events.retain(|e| !e.text.trim().is_empty());
        return Some(parsed);
    }

    // Partial JSON array salvage: walk complete `{...}` objects inside `"events": [ ...`.
    let ev_pos = cleaned.find("\"events\"")?;
    let arr_rel = cleaned[ev_pos..].find('[')?;
    let bytes = cleaned.as_bytes();
    let mut i = ev_pos + arr_rel + 1;
    let mut events: Vec<ObservedEvent> = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n' | b',') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'{' {
            break;
        }
        let Some(end) = find_matching_brace(cleaned, i) else {
            break;
        };
        if let Ok(ev) = serde_json::from_str::<ObservedEvent>(&cleaned[i..=end])
            && !ev.text.trim().is_empty()
        {
            events.push(ev);
        }
        i = end + 1;
    }

    if events.is_empty() {
        return None;
    }
    Some(ObservedSession {
        session_id: fallback_session_id.to_owned(),
        session_date: fallback_session_date.to_owned(),
        events,
    })
}

/// Parses a compact `[RECALL_GATE]` JSON response.
#[must_use]
pub fn parse_recall_gate_json(raw: &str) -> Option<RecallGateDecision> {
    let cleaned = strip_code_fences(raw);
    let candidate = if let (Some(s), Some(e)) = (cleaned.find('{'), cleaned.rfind('}')) {
        if e > s { &cleaned[s..=e] } else { cleaned }
    } else {
        cleaned
    };
    let mut parsed: RecallGateDecision = serde_json::from_str(candidate).ok()?;
    if parsed.need_hops > 1 {
        parsed.need_hops = 1;
    }
    parsed.q2 = truncate_chars(parsed.q2.trim(), 96);
    if parsed.need_hops == 0 {
        parsed.q2.clear();
    }
    Some(parsed)
}

fn strip_code_fences(raw: &str) -> &str {
    let t = raw.trim();
    if let Some(rest) = t.strip_prefix("```json") {
        rest.trim().strip_suffix("```").unwrap_or(rest).trim()
    } else if let Some(rest) = t.strip_prefix("```") {
        rest.trim().strip_suffix("```").unwrap_or(rest).trim()
    } else {
        t
    }
}

fn find_matching_brace(s: &str, start: usize) -> Option<usize> {
    let mut depth = 0_usize;
    let mut in_str = false;
    let mut escape = false;
    for (offset, ch) in s[start..].char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(start + offset);
                }
            }
            _ => {}
        }
    }
    None
}

fn compact_transcript_for_observe(transcript: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    let mut fence_buf = String::new();

    for line in transcript.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_fence {
                in_fence = false;
                let summary = summarize_code_block(&fence_buf);
                let _ = writeln!(out, "[code: {summary}]");
                fence_buf.clear();
            } else {
                in_fence = true;
                fence_buf.clear();
            }
            continue;
        }
        if in_fence {
            fence_buf.push_str(line);
            fence_buf.push('\n');
            continue;
        }
        let clipped = truncate_chars(trimmed, 550);
        if !clipped.is_empty() {
            out.push_str(&clipped);
            out.push('\n');
        }
        if out.chars().count() >= max_chars {
            break;
        }
    }
    truncate_chars(out.trim(), max_chars)
}

fn summarize_code_block(body: &str) -> String {
    let mut sigs = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if sigs.is_empty()
            || t.starts_with("import ")
            || t.starts_with("from ")
            || t.starts_with("use ")
            || t.starts_with("def ")
            || t.starts_with("fn ")
            || t.starts_with("class ")
            || t.starts_with("struct ")
            || t.starts_with('@')
            || t.contains("CREATE TABLE")
            || t.contains("ALTER TABLE")
        {
            sigs.push(truncate_chars(t, 80));
            if sigs.len() >= 4 {
                break;
            }
        }
    }
    if sigs.is_empty() {
        "snippet".to_owned()
    } else {
        sigs.join("; ")
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clean_and_arabic_observe_json() {
        let raw = r#"{"session_id":"S2","session_date":"2026-02-18","events":[{"turn":"T3","kind":"STATE_UPDATE","subject":"user","text":"غيّرت دقة النسخ من 128 kbps إلى 192 kbps","event_date":"2026-02-18","supersedes":"128 kbps"},{"turn":"T5","kind":"ASSISTANT_SUGGESTION","subject":"assistant","text":"اقترح المساعد مجلد ندى-83 كمثال فقط"}]}"#;
        let obs = parse_or_salvage_observe_json(raw, "S?", "unknown").expect("parse");
        assert_eq!(obs.session_id, "S2");
        assert_eq!(obs.events.len(), 2);
        assert_eq!(obs.events[0].kind, EpistemicKind::StateUpdate);
        assert_eq!(obs.events[0].supersedes.as_deref(), Some("128 kbps"));
        assert_eq!(obs.events[1].kind, EpistemicKind::AssistantSuggestion);
        assert_eq!(obs.events[1].kind.as_tag(), "ASSISTANT_UNCONFIRMED");
    }

    #[test]
    fn salvages_truncated_observe_json_array() {
        let truncated = r#"{"session_id":"S4","session_date":"2026-05-01","events":[{"turn":"T1","kind":"USER_RULE","subject":"user","text":"Always report temperatures in Celsius."},{"turn":"T3","kind":"CONTRADICTION","subject":"user","text":"Said obtained API key on Mar 10 vs later denied ever obtaining one."},{"turn":"T5","kind":"USER_FACT","subject":"user","text":"truncated mid-str"#;
        let obs = parse_or_salvage_observe_json(truncated, "S4", "2026-05-01").expect("salvage");
        assert_eq!(obs.events.len(), 2);
        assert_eq!(obs.events[0].kind, EpistemicKind::UserRule);
        assert_eq!(obs.events[1].kind, EpistemicKind::Contradiction);
    }

    #[test]
    fn parses_recall_gate_json_en_and_ar() {
        let raw =
            r#"{"need_card":true,"need_hops":1,"mode":"contradiction","q2":"توقيع إذن البائع"}"#;
        let dec = parse_recall_gate_json(raw).expect("parse gate");
        assert!(dec.need_card);
        assert_eq!(dec.need_hops, 1);
        assert_eq!(dec.mode, RecallGateMode::Contradiction);
        assert_eq!(dec.q2, "توقيع إذن البائع");
    }
}
