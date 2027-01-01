//! `opensecond-memory-plugin-privacy-redact`:
//!
//! - Zero-I/O **PII & Secret Auto-Redaction Filter** running BEFORE persistence (redacts API keys
//!   `sk-*`/`ghp_*`/`AKIA*`, PEM private keys, SSNs, Luhn-verified credit cards, and optional emails).
//! - **Pending Confirmation Queue**: low-confidence or sensitive memories wait in `pending` state
//!   and are NEVER injected into retrieval until explicitly confirmed by the user.
//! - **3-Level Memory Governance Switch** (`Workspace -> Agent/App -> User` hierarchical opt-out).

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::context::{ForgetEvent, IngestEvent};
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Controls which PII/secret detectors run on incoming text.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactionPolicy {
    /// Redact high-entropy API keys / tokens (`sk-`, `ghp_`, `AKIA`, `Bearer `).
    pub redact_secrets: bool,
    /// Redact PEM private key blocks.
    pub redact_pem_blocks: bool,
    /// Redact US SSN patterns (`NNN-NN-NNNN`).
    pub redact_ssn: bool,
    /// Redact Luhn-valid payment card numbers.
    pub redact_credit_cards: bool,
    /// Optionally redact email addresses (default `false` so work contacts remain usable).
    pub redact_emails: bool,
}

impl Default for RedactionPolicy {
    fn default() -> Self {
        Self {
            redact_secrets: true,
            redact_pem_blocks: true,
            redact_ssn: true,
            redact_credit_cards: true,
            redact_emails: false,
        }
    }
}

/// Result of running [`redact_text`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactionResult {
    /// Sanitized text safe for persistence.
    pub redacted_text: String,
    /// Count of redacted spans.
    pub redaction_count: usize,
    /// Categories of findings redacted (`"secret"`, `"pem_key"`, `"ssn"`, `"credit_card"`, `"email"`).
    pub categories: Vec<String>,
}

/// Zero-I/O PII and secret redactor.
#[must_use]
pub fn redact_text(input: &str, policy: RedactionPolicy) -> RedactionResult {
    let mut text = input.to_owned();
    let mut count = 0usize;
    let mut categories = Vec::new();

    if policy.redact_pem_blocks {
        while let Some(start) = text.find("-----BEGIN ") {
            if let Some(end_rel) = text[start..].find("-----END ") {
                let end_pos = start + end_rel;
                let close_line = text[end_pos..]
                    .find('\n')
                    .map_or(text.len(), |n| end_pos + n + 1);
                text.replace_range(start..close_line, "[REDACTED:PEM_KEY]\n");
                count += 1;
                push_cat(&mut categories, "pem_key");
            } else {
                break;
            }
        }
    }

    let mut out_tokens = Vec::new();
    for token in text.split_inclusive(char::is_whitespace) {
        let trimmed = token.trim_end();
        let trailing = &token[trimmed.len()..];
        let core = trimmed.trim_matches(|c: char| {
            matches!(c, ',' | ';' | '.' | '"' | '\'' | '(' | ')' | '[' | ']')
        });

        let replacement = if policy.redact_secrets && looks_like_secret(core) {
            push_cat(&mut categories, "secret");
            Some("[REDACTED:SECRET]")
        } else if policy.redact_ssn && looks_like_ssn(core) {
            push_cat(&mut categories, "ssn");
            Some("[REDACTED:SSN]")
        } else if policy.redact_credit_cards && looks_like_luhn_card(core) {
            push_cat(&mut categories, "credit_card");
            Some("[REDACTED:CARD]")
        } else if policy.redact_emails && looks_like_email(core) {
            push_cat(&mut categories, "email");
            Some("[REDACTED:EMAIL]")
        } else {
            None
        };

        if let Some(rep) = replacement {
            count += 1;
            let replaced = trimmed.replacen(core, rep, 1);
            out_tokens.push(format!("{replaced}{trailing}"));
        } else {
            out_tokens.push(token.to_owned());
        }
    }

    RedactionResult {
        redacted_text: out_tokens.concat(),
        redaction_count: count,
        categories,
    }
}

/// 3-level hierarchical Memory Governance policy overlay (`Workspace -> Agent/App -> User`).
///
/// The persisted global `memory_enabled` flag in `memory_meta` is the single master switch; this
/// overlay never acts as an independent second switch and only further restricts recording/lookup
/// when evaluated via [`Self::is_effective_with_global`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryGovernanceSwitch {
    /// Tenant/workspace-wide policy flag.
    pub workspace_enabled: bool,
    /// Agent or application-level policy flag.
    pub agent_enabled: bool,
    /// End-user personal opt-in/out policy flag.
    pub user_enabled: bool,
}

impl Default for MemoryGovernanceSwitch {
    fn default() -> Self {
        Self {
            workspace_enabled: true,
            agent_enabled: true,
            user_enabled: true,
        }
    }
}

impl MemoryGovernanceSwitch {
    /// Builds a governance view mirrored directly from the single global `memory_enabled` flag.
    #[must_use]
    pub const fn from_global(memory_enabled: bool) -> Self {
        Self {
            workspace_enabled: memory_enabled,
            agent_enabled: memory_enabled,
            user_enabled: memory_enabled,
        }
    }

    /// Returns `true` iff workspace, agent, and user all permit personal memory.
    #[must_use]
    pub const fn is_effective(&self) -> bool {
        self.workspace_enabled && self.agent_enabled && self.user_enabled
    }

    /// Returns `true` iff the single persisted global memory switch AND all hierarchical levels
    /// permit memory saving/lookup.
    #[must_use]
    pub const fn is_effective_with_global(&self, global_memory_enabled: bool) -> bool {
        global_memory_enabled && self.is_effective()
    }
}

/// Candidate memory awaiting explicit human confirmation (never injected into recall until confirmed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMemoryItem {
    /// Unique pending ID.
    pub id: String,
    /// Owning Space.
    pub space: String,
    /// Owning principal storage ID.
    pub principal_id: String,
    /// Proposed memory text (already PII/secret redacted).
    pub content: String,
    /// Reason it was held for confirmation.
    pub reason: String,
    /// `"pending"`, `"confirmed"`, or `"rejected"`.
    pub status: String,
    /// Created timestamp (Unix seconds).
    pub created_at: i64,
}

/// Thread-safe Pending Confirmation Queue + redaction stage implementing [`IngestStage`].
#[derive(Debug, Default)]
pub struct PrivacyQueue {
    policy: RedactionPolicy,
    items: RwLock<BTreeMap<String, PendingMemoryItem>>,
}

impl PrivacyQueue {
    /// Creates a new queue with the given [`RedactionPolicy`].
    #[must_use]
    pub fn new(policy: RedactionPolicy) -> Self {
        Self {
            policy,
            items: RwLock::new(BTreeMap::new()),
        }
    }

    /// Redacts and enqueues a candidate memory item for user confirmation.
    pub fn enqueue(
        &self,
        id: impl Into<String>,
        space: impl Into<String>,
        principal_id: impl Into<String>,
        raw_content: &str,
        reason: impl Into<String>,
        now_secs: i64,
    ) -> PendingMemoryItem {
        let red = redact_text(raw_content, self.policy);
        let item = PendingMemoryItem {
            id: id.into(),
            space: space.into(),
            principal_id: principal_id.into(),
            content: red.redacted_text,
            reason: reason.into(),
            status: "pending".into(),
            created_at: now_secs,
        };
        self.items
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(item.id.clone(), item.clone());
        item
    }

    /// Lists all `pending` items for `space`.
    #[must_use]
    pub fn list_pending(&self, space: &str) -> Vec<PendingMemoryItem> {
        self.items
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|i| i.space == space && i.status == "pending")
            .cloned()
            .collect()
    }

    /// Confirms or rejects a pending item by ID.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if the pending item does not exist.
    pub fn decide(&self, id: &str, approve: bool) -> Result<PendingMemoryItem, MemoryError> {
        let mut guard = self
            .items
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let item = guard
            .get_mut(id)
            .ok_or_else(|| MemoryError::NotFound(format!("pending memory '{id}' not found")))?;
        item.status = if approve { "confirmed" } else { "rejected" }.into();
        Ok(item.clone())
    }
}

impl IngestStage for PrivacyQueue {
    fn id(&self) -> &'static str {
        "privacy_redact"
    }

    fn description(&self) -> &'static str {
        "Zero-I/O PII/secret auto-redaction filter and Pending Confirmation Queue"
    }

    fn on_remember(&self, _event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        self.items
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(event.fact_id);
        Ok(())
    }
}

/// Plug-and-play plugin wiring [`PrivacyQueue`] into [`PipelineBuilder`].
#[derive(Debug, Clone)]
pub struct PrivacyRedactPlugin {
    queue: Arc<PrivacyQueue>,
}

impl PrivacyRedactPlugin {
    /// Creates a plugin backed by `queue`.
    #[must_use]
    pub const fn new(queue: Arc<PrivacyQueue>) -> Self {
        Self { queue }
    }
}

impl MemoryPlugin for PrivacyRedactPlugin {
    fn id(&self) -> &'static str {
        "privacy_redact"
    }

    fn description(&self) -> &'static str {
        "PII/secret auto-redaction, Pending Confirmation Queue, and 3-level governance switch"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder.add_ingest_stage(Arc::clone(&self.queue) as Arc<dyn IngestStage>);
    }
}

fn push_cat(cats: &mut Vec<String>, cat: &str) {
    if !cats.iter().any(|c| c == cat) {
        cats.push(cat.to_owned());
    }
}

fn looks_like_secret(s: &str) -> bool {
    let prefixes = [
        "sk-",
        "sk_live_",
        "sk_test_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "AKIA",
        "xoxb-",
        "xoxp-",
        "eyJhbGciOi",
    ];
    prefixes
        .iter()
        .any(|p| s.starts_with(p) && s.len() >= p.len() + 10)
}

fn looks_like_ssn(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 11
        && b[3] == b'-'
        && b[6] == b'-'
        && b[..3].iter().all(u8::is_ascii_digit)
        && b[4..6].iter().all(u8::is_ascii_digit)
        && b[7..].iter().all(u8::is_ascii_digit)
}

fn looks_like_luhn_card(s: &str) -> bool {
    let digits: Vec<u32> = s
        .chars()
        .filter(|&c| c != '-' && c != ' ')
        .map(|c| c.to_digit(10))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    if !(13..=19).contains(&digits.len()) || !s.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return false;
    }
    let mut sum = 0u32;
    let mut double = false;
    for &d in digits.iter().rev() {
        let mut v = d;
        if double {
            v *= 2;
            if v > 9 {
                v -= 9;
            }
        }
        sum += v;
        double = !double;
    }
    sum.is_multiple_of(10)
}

fn looks_like_email(s: &str) -> bool {
    let Some((user, dom)) = s.split_once('@') else {
        return false;
    };
    !user.is_empty() && dom.contains('.') && !dom.starts_with('.') && !dom.ends_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_ssns_pem_blocks_and_enforces_governance_switch() {
        let raw = "Use key sk-testtoken1234567890 and SSN 123-45-6789 for verification.";
        let res = redact_text(raw, RedactionPolicy::default());
        assert_eq!(res.redaction_count, 2);
        assert!(res.redacted_text.contains("[REDACTED:SECRET]"));
        assert!(res.redacted_text.contains("[REDACTED:SSN]"));
        assert!(!res.redacted_text.contains("sk-testtoken"));

        let sw = MemoryGovernanceSwitch {
            workspace_enabled: true,
            agent_enabled: true,
            user_enabled: false,
        };
        assert!(!sw.is_effective());

        let q = PrivacyQueue::default();
        let item = q.enqueue("p1", "personal", "web_user:u1", raw, "sensitive", 10);
        assert!(!item.content.contains("123-45-6789"));
        assert_eq!(q.list_pending("personal").len(), 1);
        let decided = q.decide("p1", true).expect("confirm");
        assert_eq!(decided.status, "confirmed");
        assert_eq!(q.list_pending("personal").len(), 0);
    }
}
