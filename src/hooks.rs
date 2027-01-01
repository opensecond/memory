//! Fast lifecycle hooks (`session-start`, `user-prompt`, `session-end`) for ambient cross-project
//! memory recall and auto-capture inside Claude Code, Codex, T3 Code, and generic agent harnesses.

use std::fmt::Write as _;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::MemoryError;
use crate::pipeline::extractor::HttpFactExtractor;
use crate::pipeline::intent::{QueryIntent, classify_query_intent};
use crate::store::{MemoryEngine, now_unix_secs};
use crate::types::{IngestRequest, RecallRequest};

/// Output format emitted by `opensecond-memory hook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookFormat {
    /// Plain Markdown/XML block suitable for prompt injection.
    Text,
    /// Structured JSON summary.
    Json,
    /// Claude Code `hookSpecificOutput` JSON envelope.
    Claude,
}

/// Optional JSON payload read from stdin when invoked as a Claude Code / harness hook.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HookStdinPayload {
    /// User prompt string (`UserPromptSubmit`).
    pub prompt: Option<String>,
    /// Current working directory (used to derive `proj:<dir>` soft boost when unset).
    pub cwd: Option<String>,
    /// Transcript file path (`Stop` / `PreCompact`).
    pub transcript_path: Option<String>,
    /// Optional explicit text body.
    pub text: Option<String>,
}

/// Structured result emitted by hook commands.
#[derive(Debug, Clone, Serialize)]
pub struct HookResult {
    /// Hook event name (`session_start`, `user_prompt`, `session_end`).
    pub event: String,
    /// Whether this invocation skipped work (e.g. trivial prompt or abstained).
    pub skipped: bool,
    /// Optional reason for skipping/abstaining.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Rendered context block to inject into the agent prompt (empty when skipped).
    pub context: String,
    /// Number of memory hits or stored items.
    pub count: usize,
}

/// Derives a normalized `proj:<dirname>` Space hint from a working directory path.
#[must_use]
pub fn derive_project_space(cwd: &str) -> Option<String> {
    let p = std::path::Path::new(cwd.trim());
    let name = p.file_name()?.to_str()?;
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            slug.push(c.to_ascii_lowercase());
        } else {
            slug.push('-');
        }
    }
    let clean = slug.trim_matches('-');
    if clean.is_empty() {
        None
    } else {
        Some(format!("proj:{clean}"))
    }
}

/// Executes the `session-start` hook: returns a compact, token-budgeted cross-Space profile +
/// standing lessons block (`<= max_tokens`).
///
/// # Errors
///
/// Returns [`MemoryError`] on storage or policy failure.
pub fn run_session_start(
    engine: &MemoryEngine,
    active_space: Option<&str>,
    max_tokens: usize,
) -> Result<HookResult, MemoryError> {
    if !engine.is_memory_enabled()? {
        return Ok(HookResult {
            event: "session_start".to_owned(),
            skipped: true,
            reason: Some("memory is switched off".to_owned()),
            context: String::new(),
            count: 0,
        });
    }
    let now = now_unix_secs();
    let max_chars = max_tokens.clamp(120, 4000).saturating_mul(4);
    let spaces = engine.list_spaces_at(now)?;

    let mut ordered: Vec<String> = Vec::new();
    if let Some(active) = active_space.map(str::trim).filter(|s| !s.is_empty())
        && spaces.iter().any(|s| s.space == active)
    {
        ordered.push(active.to_owned());
    }
    for sp in &spaces {
        if sp.active_facts == 0 && sp.active_lessons == 0 {
            continue;
        }
        if !ordered.contains(&sp.space) {
            ordered.push(sp.space.clone());
        }
    }
    if ordered.is_empty() {
        return Ok(HookResult {
            event: "session_start".to_owned(),
            skipped: true,
            reason: Some("no active memories or lessons yet".to_owned()),
            context: String::new(),
            count: 0,
        });
    }

    let per_space_tokens = (max_tokens / ordered.len().min(4)).clamp(150, max_tokens);
    let mut out = String::from("<opensecond-memory-context>\n");
    let mut count = 0_usize;

    for sp in ordered.into_iter().take(4) {
        let Ok(profile) = engine.profile_at(Some(&sp), per_space_tokens, true, false, now) else {
            continue;
        };
        let total_items = profile.fact_count + profile.standing_lessons + profile.trial_lessons;
        if total_items == 0 {
            continue;
        }
        count += total_items;
        let remaining = max_chars.saturating_sub(out.len() + 32);
        if remaining < 80 {
            break;
        }
        let snippet: String = profile.markdown.chars().take(remaining).collect();
        let _ = writeln!(out, "{snippet}\n");
    }
    out.push_str("</opensecond-memory-context>");

    if count == 0 {
        return Ok(HookResult {
            event: "session_start".to_owned(),
            skipped: true,
            reason: Some("no active facts or lessons to inject".to_owned()),
            context: String::new(),
            count: 0,
        });
    }

    Ok(HookResult {
        event: "session_start".to_owned(),
        skipped: false,
        reason: None,
        context: out,
        count,
    })
}

/// Executes the `user-prompt` hook with `< 2ms` early exit on trivial utterances and calibrated
/// cross-Space recall on substantive prompts.
///
/// # Errors
///
/// Returns [`MemoryError`] on storage or policy failure.
pub async fn run_user_prompt(
    engine: &mut MemoryEngine,
    prompt: &str,
    active_space: Option<&str>,
    limit: usize,
) -> Result<HookResult, MemoryError> {
    if !engine.is_memory_enabled()? {
        return Ok(HookResult {
            event: "user_prompt".to_owned(),
            skipped: true,
            reason: Some("memory is switched off".to_owned()),
            context: String::new(),
            count: 0,
        });
    }
    let trimmed = prompt.trim();
    if trimmed.chars().count() < 4 {
        return Ok(HookResult {
            event: "user_prompt".to_owned(),
            skipped: true,
            reason: Some("prompt too short".to_owned()),
            context: String::new(),
            count: 0,
        });
    }

    let intent = classify_query_intent(trimmed);
    if intent.primary == QueryIntent::Trivial {
        return Ok(HookResult {
            event: "user_prompt".to_owned(),
            skipped: true,
            reason: Some("trivial prompt skipped by intent gate".to_owned()),
            context: String::new(),
            count: 0,
        });
    }

    let resp = engine
        .recall(RecallRequest {
            space: None,
            spaces: vec!["*".to_owned()],
            active_space: active_space.map(str::to_owned),
            query: trimmed.to_owned(),
            limit: Some(limit.clamp(1, 10)),
            include_superseded: false,
            reinforce: Some(false),
            graph_hops: Some(2),
        })
        .await?;

    if resp.abstained || resp.hits.is_empty() {
        return Ok(HookResult {
            event: "user_prompt".to_owned(),
            skipped: true,
            reason: resp
                .abstained_reason
                .or_else(|| Some("no high-confidence cross-project memories matched".to_owned())),
            context: String::new(),
            count: 0,
        });
    }

    let mut out = String::from("<opensecond-memory-recall>\n");
    for hit in &resp.hits {
        let val: String = hit.fact.value.chars().take(280).collect();
        let _ = writeln!(
            out,
            "- [space:{} | score:{:.2} | {}] {}: {}",
            hit.fact.space, hit.score, hit.fact.category, hit.fact.title, val
        );
    }
    out.push_str("</opensecond-memory-recall>");

    Ok(HookResult {
        event: "user_prompt".to_owned(),
        skipped: false,
        reason: None,
        context: out,
        count: resp.hits.len(),
    })
}

/// Executes the `session-end` / `pre-compact` hook to distill durable facts & traits with
/// write-gate deduplication.
///
/// # Errors
///
/// Returns [`MemoryError`] on read-only violation or storage failure.
pub async fn run_session_end(
    engine: &mut MemoryEngine,
    extractor: Option<&HttpFactExtractor>,
    text: &str,
    space: Option<&str>,
) -> Result<HookResult, MemoryError> {
    if !engine.is_memory_enabled()? {
        return Ok(HookResult {
            event: "session_end".to_owned(),
            skipped: true,
            reason: Some("memory is switched off".to_owned()),
            context: String::new(),
            count: 0,
        });
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(HookResult {
            event: "session_end".to_owned(),
            skipped: true,
            reason: Some("empty session transcript".to_owned()),
            context: String::new(),
            count: 0,
        });
    }
    let receipt = engine
        .ingest_text(
            IngestRequest {
                space: space.map(str::to_owned),
                text: trimmed.to_owned(),
                source: Some("hook:session_end".to_owned()),
                session_date: None,
                category: None,
                authority: None,
                dry_run: false,
            },
            extractor,
        )
        .await?;

    Ok(HookResult {
        event: "session_end".to_owned(),
        skipped: receipt.stored == 0,
        reason: (receipt.stored == 0).then(|| {
            format!(
                "all {} candidate(s) deduplicated as NOOP",
                receipt.extracted
            )
        }),
        context: format!(
            "Captured {} memory fact(s) into '{}' ({} deduplicated).",
            receipt.stored, receipt.space, receipt.skipped_noop
        ),
        count: receipt.stored,
    })
}

/// Formats a [`HookResult`] according to [`HookFormat`].
#[must_use]
pub fn format_hook_output(result: &HookResult, format: HookFormat) -> String {
    match format {
        HookFormat::Text => {
            if result.skipped {
                String::new()
            } else {
                result.context.clone()
            }
        }
        HookFormat::Json => {
            serde_json::to_string_pretty(result).unwrap_or_else(|_| "{}".to_owned())
        }
        HookFormat::Claude => {
            if result.skipped || result.context.is_empty() {
                return String::new();
            }
            let event_name = match result.event.as_str() {
                "session_start" => "SessionStart",
                "user_prompt" => "UserPromptSubmit",
                _ => "Stop",
            };
            serde_json::to_string(&json!({
                "hookSpecificOutput": {
                    "hookEventName": event_name,
                    "additionalContext": result.context
                }
            }))
            .unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::AccessPolicy;

    #[test]
    fn derive_project_space_normalizes_directory_name() {
        assert_eq!(
            derive_project_space("/home/user/code/My Project"),
            Some("proj:my-project".to_owned())
        );
    }

    #[tokio::test]
    async fn user_prompt_hook_skips_trivial_fast() {
        let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
            .expect("open in-memory");
        let res = run_user_prompt(&mut engine, "ok thanks!", None, 5)
            .await
            .expect("hook ok");
        assert!(res.skipped);
        assert_eq!(res.context, "");
    }
}
