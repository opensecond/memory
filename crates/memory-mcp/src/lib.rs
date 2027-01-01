//! `opensecond-memory-mcp`: Multi-Endpoint Scoped MCP Server Registry (`/mcp/:endpoint_id`).
//!
//! Enables enterprises to publish multiple named MCP endpoints with:
//! - Independent Space allowlists (`allowed_spaces`),
//! - Granular tool-group masks (`recall`, `remember`, `wiki`, `documents`, `ask`, `admin`),
//! - Per-endpoint RPM limits,
//! - Constant-time SHA-256 Bearer token verification & zero-downtime token rotation,
//! - Ready-to-copy client JSON snippets for T3 Code, Claude Code, Codex, Cursor, and Zed.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// Granular tool group that can be enabled or disabled on a named MCP endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpToolGroup {
    /// Read-only cognitive recall & graph inspection (`memory_recall`, `memory_graph`, `memory_profile`, `memory_spaces`).
    Recall,
    /// Write & curation tools (`memory_remember`, `memory_lesson`, `memory_forget`, `memory_consolidate`).
    Remember,
    /// Living Wiki tools (`wiki_lookup`, `wiki_lint`).
    Wiki,
    /// Document ingestion & chunk inspection tools.
    Documents,
    /// Grounded RAG Q&A synthesis tools.
    Ask,
    /// Module toggling & enterprise administration tools.
    Admin,
}

impl McpToolGroup {
    /// Maps an MCP tool name to its governing [`McpToolGroup`].
    #[must_use]
    pub fn for_tool(tool_name: &str) -> Self {
        match tool_name {
            "memory_recall" | "memory_graph" | "memory_profile" | "memory_spaces" => Self::Recall,
            "memory_remember" | "memory_lesson" | "memory_forget" | "memory_consolidate"
            | "memory_ingest" | "memory_feedback" => Self::Remember,
            t if t.starts_with("wiki_") => Self::Wiki,
            t if t.starts_with("doc_") || t.starts_with("chunk_") => Self::Documents,
            t if t.starts_with("ask_") || t.starts_with("chat_") => Self::Ask,
            _ => Self::Admin,
        }
    }
}

/// Persisted configuration for one named workspace MCP endpoint (`/mcp/:endpoint_id`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpEndpointConfig {
    /// Stable endpoint ID used in `/mcp/:endpoint_id`.
    pub id: String,
    /// Owning workspace ID.
    pub workspace_id: String,
    /// Human-readable endpoint name.
    pub name: String,
    /// Spaces accessible through this endpoint (empty = deny all unless wildcard `"*"` present).
    pub allowed_spaces: BTreeSet<String>,
    /// Enabled tool groups.
    pub tool_groups: BTreeSet<McpToolGroup>,
    /// Maximum requests per minute allowed on this endpoint.
    pub rpm_limit: u32,
    /// SHA-256 hex digest of the active Bearer token (never store plaintext!).
    #[serde(skip_serializing)]
    pub token_hash: String,
    /// Whether the endpoint is active.
    pub enabled: bool,
}

impl McpEndpointConfig {
    /// Returns `true` if `tool_name` is permitted by this endpoint's `tool_groups`.
    #[must_use]
    pub fn allows_tool(&self, tool_name: &str) -> bool {
        self.enabled
            && self
                .tool_groups
                .contains(&McpToolGroup::for_tool(tool_name))
    }

    /// Returns `true` if `space` is authorized by this endpoint's `allowed_spaces`.
    #[must_use]
    pub fn allows_space(&self, space: &str) -> bool {
        self.enabled && (self.allowed_spaces.contains("*") || self.allowed_spaces.contains(space))
    }

    /// Verifies a plaintext Bearer token in constant time against `self.token_hash`.
    #[must_use]
    pub fn verify_token(&self, bearer: &str) -> bool {
        let provided = hash_token(bearer);
        let a = provided.as_bytes();
        let b = self.token_hash.as_bytes();
        a.len() == b.len() && bool::from(a.ct_eq(b))
    }

    /// Renders a ready-to-paste Streamable HTTP MCP client JSON snippet for this endpoint.
    #[must_use]
    pub fn client_snippet(&self, base_url: &str) -> serde_json::Value {
        let url = format!("{}/mcp/{}", base_url.trim_end_matches('/'), self.id);
        serde_json::json!({
            "mcpServers": {
                format!("opensecond-memory-{}", self.id): {
                    "type": "http",
                    "url": url,
                    "headers": {
                        "Authorization": "Bearer <YOUR_ENDPOINT_TOKEN>"
                    }
                }
            }
        })
    }
}

/// Thread-safe registry of named workspace MCP endpoints.
#[derive(Debug, Default)]
pub struct McpEndpointRegistry {
    endpoints: RwLock<BTreeMap<String, McpEndpointConfig>>,
}

impl McpEndpointRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces an endpoint, hashing `raw_token` with SHA-256.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `id` or `raw_token` is empty.
    pub fn register(
        &self,
        mut cfg: McpEndpointConfig,
        raw_token: &str,
    ) -> Result<McpEndpointConfig, MemoryError> {
        if cfg.id.trim().is_empty() || raw_token.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "MCP endpoint requires non-empty id and bearer token".into(),
            ));
        }
        cfg.token_hash = hash_token(raw_token);
        self.endpoints
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(cfg.id.clone(), cfg.clone());
        Ok(cfg)
    }

    /// Rotates an endpoint's Bearer token in place.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if the endpoint does not exist.
    pub fn rotate_token(&self, endpoint_id: &str, new_raw_token: &str) -> Result<(), MemoryError> {
        if new_raw_token.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "new token must not be empty".into(),
            ));
        }
        let mut guard = self
            .endpoints
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ep = guard.get_mut(endpoint_id).ok_or_else(|| {
            MemoryError::NotFound(format!("MCP endpoint '{endpoint_id}' not found"))
        })?;
        ep.token_hash = hash_token(new_raw_token);
        Ok(())
    }

    /// Authenticates a request to `/mcp/:endpoint_id`, enforcing endpoint enabled state & token.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] or [`MemoryError::PermissionDenied`].
    pub fn authenticate(
        &self,
        endpoint_id: &str,
        raw_token: &str,
    ) -> Result<McpEndpointConfig, MemoryError> {
        let guard = self
            .endpoints
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ep = guard.get(endpoint_id).ok_or_else(|| {
            MemoryError::NotFound(format!("MCP endpoint '{endpoint_id}' not found"))
        })?;
        if !ep.enabled || !ep.verify_token(raw_token) {
            return Err(MemoryError::PermissionDenied(format!(
                "unauthorized MCP endpoint '{endpoint_id}'"
            )));
        }
        Ok(ep.clone())
    }

    /// Lists all endpoints belonging to `workspace_id`.
    #[must_use]
    pub fn list_workspace(&self, workspace_id: &str) -> Vec<McpEndpointConfig> {
        self.endpoints
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|e| e.workspace_id == workspace_id)
            .cloned()
            .collect()
    }
}

fn hash_token(raw: &str) -> String {
    hex::encode(Sha256::digest(raw.trim().as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_endpoint_enforces_spaces_tool_groups_and_token_rotation() {
        let reg = McpEndpointRegistry::new();
        let cfg = McpEndpointConfig {
            id: "docs-ro".into(),
            workspace_id: "ws-1".into(),
            name: "Read-Only Docs".into(),
            allowed_spaces: BTreeSet::from(["engineering".into()]),
            tool_groups: BTreeSet::from([McpToolGroup::Recall, McpToolGroup::Wiki]),
            rpm_limit: 120,
            token_hash: String::new(),
            enabled: true,
        };
        reg.register(cfg, "tok-v1").expect("register");

        let authed = reg.authenticate("docs-ro", "tok-v1").expect("auth");
        assert!(authed.allows_tool("memory_recall"));
        assert!(!authed.allows_tool("memory_remember"));
        assert!(authed.allows_space("engineering"));
        assert!(!authed.allows_space("hr-private"));

        reg.rotate_token("docs-ro", "tok-v2").expect("rotate");
        assert!(reg.authenticate("docs-ro", "tok-v1").is_err());
        assert!(reg.authenticate("docs-ro", "tok-v2").is_ok());

        let snippet = authed.client_snippet("https://memory.example.com");
        assert_eq!(
            snippet["mcpServers"]["opensecond-memory-docs-ro"]["url"],
            "https://memory.example.com/mcp/docs-ro"
        );
    }
}
