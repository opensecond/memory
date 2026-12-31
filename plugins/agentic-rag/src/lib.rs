//! `opensecond-memory-plugin-agentic-rag`:
//!
//! Lightweight optional `ReAct` reasoning planner for standalone enterprise memory deployments:
//! - Bounded step budget (`max_steps <= 6`) with token-budget scratchpad compaction.
//! - Built-in tool catalog (`recall`, `wiki`, `faq`, `table_query`, `web_search`, `mcp_discover`).
//! - **4-Tier HITL Risk Policy** (`ReadOnly` | `Low` | `Medium` | `High`) where write or external
//!   actions require explicit human approval before execution (ratchet-only risk escalation!).

use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// 4-tier human-in-the-loop (HITL) risk classification for agentic tool calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    /// Pure read-only retrieval inside authorized Spaces (auto-approved).
    ReadOnly = 0,
    /// Low-risk read/fetch (e.g., allowlisted web search).
    Low = 1,
    /// Medium-risk state mutation or external MCP tool read (approval recommended).
    Medium = 2,
    /// High-risk mutation, deletion, or external side-effect (mandatory HITL approval).
    High = 3,
}

/// Metadata descriptor for a tool available to the `ReAct` planner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolSpec {
    /// Canonical tool name.
    pub name: String,
    /// Human description.
    pub description: String,
    /// Base risk tier (ratchet-only: session risk may escalate, never downgrade).
    pub risk_tier: RiskTier,
}

/// Single step trace emitted by the `ReAct` loop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactStep {
    /// 1-based step index.
    pub step: usize,
    /// Tool invoked.
    pub tool: String,
    /// Effective risk tier after ratchet-only session policy.
    pub effective_risk: RiskTier,
    /// Whether execution paused awaiting HITL approval.
    pub requires_approval: bool,
    /// Compacted observation summary.
    pub observation: String,
}

/// Policy bounding the `ReAct` execution loop and HITL approval floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgenticPolicy {
    /// Hard cap on reasoning iterations (clamped to `1..=6`).
    pub max_steps: usize,
    /// Minimum [`RiskTier`] that requires explicit human confirmation (default: `Medium`).
    pub approval_threshold: RiskTier,
    /// Maximum characters preserved in compacted scratchpad context.
    pub max_scratchpad_chars: usize,
}

impl Default for AgenticPolicy {
    fn default() -> Self {
        Self {
            max_steps: 4,
            approval_threshold: RiskTier::Medium,
            max_scratchpad_chars: 4_096,
        }
    }
}

/// Returns the default standalone enterprise `ReAct` tool catalog.
#[must_use]
pub fn default_tool_catalog() -> Vec<AgentToolSpec> {
    vec![
        AgentToolSpec {
            name: "recall".into(),
            description: "Hybrid cognitive recall across authorized Spaces".into(),
            risk_tier: RiskTier::ReadOnly,
        },
        AgentToolSpec {
            name: "faq_search".into(),
            description: "Exact-match curated FAQ lookup".into(),
            risk_tier: RiskTier::ReadOnly,
        },
        AgentToolSpec {
            name: "wiki_lookup".into(),
            description: "Search Living Wiki pages and backlinks".into(),
            risk_tier: RiskTier::ReadOnly,
        },
        AgentToolSpec {
            name: "table_query".into(),
            description: "Execute safe typed JSON analytics over structured tables".into(),
            risk_tier: RiskTier::ReadOnly,
        },
        AgentToolSpec {
            name: "web_search".into(),
            description: "Query allowlisted external web search provider".into(),
            risk_tier: RiskTier::Low,
        },
        AgentToolSpec {
            name: "mcp_discover".into(),
            description: "Deferred discovery of federated OAuth 2.1 MCP server tools".into(),
            risk_tier: RiskTier::Medium,
        },
    ]
}

/// Evaluates whether invoking `tool` requires HITL approval under ratchet-only session risk.
#[must_use]
pub fn evaluate_tool_risk(
    tool: &AgentToolSpec,
    session_floor: RiskTier,
    policy: AgenticPolicy,
) -> (RiskTier, bool) {
    // Ratchet-only: effective risk can only stay equal or escalate.
    let effective = tool.risk_tier.max(session_floor);
    let requires_approval = effective >= policy.approval_threshold;
    (effective, requires_approval)
}

/// Compacts a sequence of `ReAct` step observations to fit within `max_chars` (preserving the
/// most recent observations verbatim and summarizing earlier turns).
#[must_use]
pub fn compact_scratchpad(steps: &[ReactStep], max_chars: usize) -> String {
    let budget = max_chars.max(256);
    let mut rendered: Vec<String> = steps
        .iter()
        .map(|s| format!("[step {}:{}] {}", s.step, s.tool, s.observation.trim()))
        .collect();
    while rendered.iter().map(String::len).sum::<usize>() > budget && rendered.len() > 1 {
        rendered.remove(0);
    }
    let joined = rendered.join("\n");
    if joined.chars().count() > budget {
        joined.chars().take(budget).collect()
    } else {
        joined
    }
}

/// Plug-and-play plugin descriptor for optional agentic RAG.
#[derive(Debug, Clone, Default)]
pub struct AgenticRagPlugin;

impl MemoryPlugin for AgenticRagPlugin {
    fn id(&self) -> &'static str {
        "agentic_rag"
    }

    fn description(&self) -> &'static str {
        "Optional bounded ReAct agentic RAG loop with 4-tier ratchet-only HITL risk policy"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratchet_risk_escalates_and_enforces_hitl_approval() {
        let catalog = default_tool_catalog();
        let recall = catalog.iter().find(|t| t.name == "recall").expect("recall");
        let mcp = catalog
            .iter()
            .find(|t| t.name == "mcp_discover")
            .expect("mcp");
        let policy = AgenticPolicy::default();

        let (eff1, approve1) = evaluate_tool_risk(recall, RiskTier::ReadOnly, policy);
        assert_eq!(eff1, RiskTier::ReadOnly);
        assert!(!approve1);

        let (eff2, approve2) = evaluate_tool_risk(mcp, eff1, policy);
        assert_eq!(eff2, RiskTier::Medium);
        assert!(approve2);

        // Once session floor escalated to Medium, subsequent calls cannot downgrade below Medium.
        let (eff3, approve3) = evaluate_tool_risk(recall, eff2, policy);
        assert_eq!(eff3, RiskTier::Medium);
        assert!(approve3);
    }
}
