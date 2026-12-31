//! Optional plug-and-play Write-Time Atomic Fact & Implicit Persona Extractor (`HttpFactExtractor`).
//!
//! Calls any OpenAI-compatible `/v1/chat/completions` endpoint (local `llama.cpp` / Ollama
//! e.g. `Qwen2.5-3B-Instruct` or hosted frontier LLM) at session ingest time to distill noisy
//! multi-turn transcripts into:
//! 1. **Normalized atomic facts** tagged with broad parent semantic categories (e.g. `plant`,
//!    `clothing`, `employment`, `health`, `residence`, `hobby`, `project`, `media`, `travel`)
//!    so category-level counting and update queries recall concrete items even when the user
//!    never uttered the parent category word.
//! 2. **Implicit user traits** (preferences, medical/dietary constraints, habits, hobbies, and
//!    background context) distilled from casual conversation into concise indexed statements.
//!
//! Extracted records are stored as ordinary Space-scoped facts linked to their source session so
//! mandatory tombstone unlearning (`forget_at`) and Space isolation apply identically.

use std::fmt::{self, Write as _};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use opensecond_memory_sdk::error::MemoryError;

/// Configuration for an OpenAI-compatible `/v1/chat/completions` write-time fact extractor.
#[derive(Debug, Clone)]
pub struct ExtractorConfig {
    /// Base or full chat-completions URL (e.g. `http://127.0.0.1:18798` or `.../v1/chat/completions`).
    pub url: String,
    /// Model identifier forwarded in the JSON body.
    pub model: String,
    /// Optional bearer token for hosted APIs.
    pub api_key: Option<String>,
    /// Maximum characters of a session transcript sent per extraction call (default `6_000`).
    pub max_input_chars: usize,
    /// HTTP timeout in seconds (default `30`).
    pub timeout_secs: u64,
}

impl ExtractorConfig {
    /// Creates an [`ExtractorConfig`] targeting a local or remote OpenAI-compatible endpoint.
    pub fn new(url: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            model: model.into(),
            api_key: None,
            max_input_chars: 2_800,
            timeout_secs: 30,
        }
    }
}

/// One normalized atomic fact distilled from a conversation turn or document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtomicFact {
    /// Broad parent semantic category (e.g. `"plant"`, `"clothing"`, `"employment"`, `"health"`).
    #[serde(default)]
    pub category: String,
    /// Subject or entity the fact concerns (e.g. `"user"`, `"Rachel"`, `"Martin Mark"`).
    #[serde(default)]
    pub entity: String,
    /// Concise, self-contained factual statement grounded strictly in the transcript.
    #[serde(default)]
    pub fact: String,
    /// Optional date or temporal anchor explicitly stated in the text/session header.
    #[serde(default)]
    pub date_hint: Option<String>,
    /// True when the statement updates, changes, or supersedes a prior state.
    #[serde(default)]
    pub is_update: bool,
}

/// Structured write-time extraction output for one session or document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedSession {
    /// Normalized atomic facts tagged with parent semantic categories.
    #[serde(default)]
    pub facts: Vec<AtomicFact>,
    /// Concise implicit/explicit user preferences, constraints, health notes, habits, or hobbies.
    #[serde(default)]
    pub traits: Vec<String>,
}

impl ExtractedSession {
    /// Returns `true` when neither atomic facts nor user traits were extracted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty() && self.traits.is_empty()
    }

    /// Formats extracted atomic facts into a compact, high-signal searchable ledger block.
    #[must_use]
    pub fn format_facts_block(&self, session_date: &str) -> Option<String> {
        let valid: Vec<&AtomicFact> = self
            .facts
            .iter()
            .filter(|f| !f.fact.trim().is_empty())
            .collect();
        if valid.is_empty() {
            return None;
        }
        let mut out = if session_date.trim().is_empty() {
            String::from("[Extracted Atomic Facts]\n")
        } else {
            format!("[Extracted Atomic Facts | Date: {}]\n", session_date.trim())
        };
        for f in valid {
            let cat = if f.category.trim().is_empty() {
                "general"
            } else {
                f.category.trim()
            };
            let ent = f.entity.trim();
            let upd = if f.is_update { " (UPDATE)" } else { "" };
            let dt = f
                .date_hint
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map_or_else(String::new, |d| format!(" [{d}]"));
            if ent.is_empty() {
                let _ = writeln!(out, "- [{cat}{upd}]{dt} {}", f.fact.trim());
            } else {
                let _ = writeln!(out, "- [{cat}{upd}]{dt} {ent}: {}", f.fact.trim());
            }
        }
        Some(out.trim_end().to_owned())
    }

    /// Formats extracted user traits into a compact, searchable `user:` statement block compatible
    /// with [`crate::ConsolidationSubsystem`] and cross-encoder reranking.
    #[must_use]
    pub fn format_traits_block(&self, session_date: &str) -> Option<String> {
        let valid: Vec<&str> = self
            .traits
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|t| t.len() >= 8)
            .collect();
        if valid.is_empty() {
            return None;
        }
        let mut out = if session_date.trim().is_empty() {
            String::from("[Extracted User Traits]\n")
        } else {
            format!("[Extracted User Traits | Date: {}]\n", session_date.trim())
        };
        for t in valid {
            // Prefix with `user:` friendly structure while preserving the verbatim statement.
            let _ = writeln!(out, "user: [Preference/Trait] {t}");
        }
        Some(out.trim_end().to_owned())
    }
}

/// Async HTTP write-time atomic fact and implicit persona extractor (`/v1/chat/completions`).
#[derive(Clone)]
pub struct HttpFactExtractor {
    client: reqwest::Client,
    endpoint: String,
    model: String,
    api_key: Option<String>,
    max_input_chars: usize,
}

impl fmt::Debug for HttpFactExtractor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpFactExtractor")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("max_input_chars", &self.max_input_chars)
            .finish_non_exhaustive()
    }
}

const EXTRACTION_SYSTEM_PROMPT: &str = "\
You are a precise personal-memory distiller. Read the dated conversation or note and extract ONLY \
concrete facts, events, status updates, and implicit/explicit user preferences or health/background \
constraints that are EXPLICITLY stated in the text. Never invent dates, names, or facts.

Return STRICT JSON matching this exact schema (no markdown fences, no commentary):
{
  \"facts\": [
    {
      \"category\": \"<broad parent category like plant, clothing, food, restaurant, hobby, project, employment, income, health, residence, media, travel, family, shopping, schedule, event>\",
      \"entity\": \"<person or subject>\",
      \"fact\": \"<concise complete factual sentence including specific items, counts, amounts, places>\",
      \"date_hint\": \"<explicit date if mentioned, else null>\",
      \"is_update\": false
    }
  ],
  \"traits\": [
    \"<concise 1-sentence implicit or explicit user preference, hobby, health/medical condition, habit, therapy/family background, or ask-to-forget directive>\"
  ]
}

Rules:
- Always tag concrete items with their broad parent category (e.g. monstera/fern -> category \"plant\"; blazer/boots/shirt -> category \"clothing\"; Gundam/Spitfire -> category \"model kit / hobby\"; migraine/scoliosis/surgery -> category \"health\").
- Mark \"is_update\": true whenever someone changes jobs, moves, updates a personal record, retires, changes income/health status, or asks to forget an old preference.
- Extract at most 6 high-signal facts and at most 4 high-signal traits. Keep each fact under 20 words. If nothing concrete is present, return {\"facts\":[],\"traits\":[]}.";

impl HttpFactExtractor {
    /// Builds an [`HttpFactExtractor`] from [`ExtractorConfig`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the underlying HTTP client fails to initialize.
    pub fn new(cfg: ExtractorConfig) -> Result<Self, MemoryError> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(cfg.timeout_secs.clamp(5, 180)))
            .build()
            .map_err(|err| MemoryError::Embedding(format!("extractor http client: {err}")))?;
        let trimmed = cfg.url.trim_end_matches('/');
        let endpoint = if trimmed.ends_with("/v1/chat/completions")
            || trimmed.ends_with("/chat/completions")
        {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/v1/chat/completions")
        };
        Ok(Self {
            client,
            endpoint,
            model: cfg.model,
            api_key: cfg.api_key,
            max_input_chars: cfg.max_input_chars.clamp(500, 32_000),
        })
    }

    /// Returns the configured model identifier.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Returns the resolved chat-completions endpoint URL.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Returns the optional Bearer API key, if configured.
    #[must_use]
    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    /// Distills a dated session transcript into structured [`ExtractedSession`] atomic facts and
    /// user traits. Long transcripts are automatically segmented at `max_input_chars` and merged.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the endpoint is unreachable or returns malformed JSON.
    pub async fn extract_session(
        &self,
        session_date: &str,
        transcript: &str,
    ) -> Result<ExtractedSession, MemoryError> {
        let trimmed = transcript.trim();
        if trimmed.is_empty() {
            return Ok(ExtractedSession::default());
        }

        // Keep user turns prioritized when transcripts are very long so assistant verbosity never
        // pushes concrete user disclosures past `max_input_chars`.
        let condensed = condense_for_extraction(trimmed, self.max_input_chars);
        let user_msg = if session_date.trim().is_empty() {
            condensed
        } else {
            format!("Session Date: {}\n\n{}", session_date.trim(), condensed)
        };

        let body = json!({
            "model": self.model,
            "temperature": 0.0,
            "max_tokens": 280,
            "messages": [
                {"role": "system", "content": EXTRACTION_SYSTEM_PROMPT},
                {"role": "user", "content": user_msg}
            ]
        });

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
            .map_err(|err| MemoryError::Embedding(format!("extractor request failed: {err}")))?;
        if !response.status().is_success() {
            return Err(MemoryError::Embedding(format!(
                "extractor endpoint returned HTTP {}",
                response.status()
            )));
        }

        let payload: Value = response
            .json()
            .await
            .map_err(|err| MemoryError::Embedding(format!("invalid extractor JSON: {err}")))?;
        let raw_content = payload
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
            .unwrap_or("");

        Ok(parse_extracted_json(raw_content))
    }
}

/// Condenses oversized transcripts for extraction by preserving ALL user/speaker lines first and
/// keeping compact assistant context lines within `max_chars`.
fn condense_for_extraction(transcript: &str, max_chars: usize) -> String {
    if transcript.chars().count() <= max_chars {
        return transcript.to_owned();
    }
    let mut out = String::new();
    let mut used = 0_usize;
    for line in transcript.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let lower = t.to_ascii_lowercase();
        let line_slice: String = if lower.starts_with("assistant:") && t.chars().count() > 120 {
            format!("{}...", t.chars().take(120).collect::<String>())
        } else {
            t.to_owned()
        };
        let add = line_slice.chars().count() + 1;
        if used + add > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&line_slice);
        used += add;
    }
    if out.is_empty() {
        transcript.chars().take(max_chars).collect()
    } else {
        out
    }
}

/// Tolerantly parses JSON output from a local or hosted LLM (stripping optional markdown fences
/// and recovering the outermost `{ ... }` object).
#[must_use]
pub fn parse_extracted_json(raw: &str) -> ExtractedSession {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ExtractedSession::default();
    }
    if let Ok(parsed) = serde_json::from_str::<ExtractedSession>(trimmed) {
        return parsed;
    }
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}'))
        && end > start
        && let Ok(parsed) = serde_json::from_str::<ExtractedSession>(&trimmed[start..=end])
    {
        return parsed;
    }
    ExtractedSession::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_json_and_formats_blocks() {
        let raw = "```json\n{\"facts\":[{\"category\":\"plant\",\"entity\":\"user\",\"fact\":\"Received a snake plant from sister\",\"date_hint\":null,\"is_update\":false}],\"traits\":[\"Enjoys indoor gardening\"]}\n```";
        let ex = parse_extracted_json(raw);
        assert_eq!(ex.facts.len(), 1);
        assert_eq!(ex.facts[0].category, "plant");
        assert_eq!(ex.traits.len(), 1);

        let fb = ex.format_facts_block("2025-05-01").unwrap();
        assert!(fb.contains("[plant]"));
        assert!(fb.contains("snake plant"));

        let tb = ex.format_traits_block("2025-05-01").unwrap();
        assert!(tb.contains("indoor gardening"));
    }
}
