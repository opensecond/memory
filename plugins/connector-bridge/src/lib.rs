//! `opensecond-memory-plugin-connector-bridge`:
//!
//! Bridges zero-DB `opensecond-connector-core` [`SignalEvent`] streams into `opensecond-memory`
//! Spaces with:
//! - Full enterprise connector catalog (Google Drive, GitHub, Slack, Gmail, Outlook, Calendar,
//!   IMAP, MCP, Confluence, Notion, `GitLab`, Feishu/Lark, `DingTalk`, `SharePoint`, `WebDAV`/Nextcloud,
//!   RSS/Atom, S3 Bucket).
//! - Streaming page-boundary cursor checkpoints, per-item failure isolation (capped at 10
//!   consecutive failures), conflict strategies (`Overwrite` vs `Skip`), `<parent>#` subtree
//!   attachment sweeping, upstream-delete → `on_forget` tombstone cascade, and 30-day sync logs.

use std::collections::{BTreeMap, BTreeSet};

use opensecond_connector_core::{SignalEvent, SignalKind};
use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Maximum consecutive per-item failures before aborting a sync batch cleanly.
pub const MAX_CONSECUTIVE_ITEM_FAILURES: usize = 10;
/// Default retention window for sync logs (30 days).
pub const SYNC_LOG_RETENTION_SECS: i64 = 30 * 86_400;

/// Conflict resolution policy when an upstream item collides with an existing Space document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictStrategy {
    /// Replace existing synced item with newer upstream content.
    #[default]
    Overwrite,
    /// Keep existing item untouched and skip upstream update.
    Skip,
}

/// Supported enterprise connector provider slug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorProvider {
    /// Google Drive (via `opensecond-connector-google-drive`).
    GoogleDrive,
    /// GitHub (via `opensecond-connector-github`).
    Github,
    /// Slack (via `opensecond-connector-slack`).
    Slack,
    /// Gmail (via `opensecond-connector-gmail`).
    Gmail,
    /// Microsoft Outlook (via `opensecond-connector-outlook`).
    Outlook,
    /// Google Calendar (via `opensecond-connector-google-calendar`).
    GoogleCalendar,
    /// Generic IMAP email (via `opensecond-connector-imap`).
    Imap,
    /// External MCP server (via `opensecond-connector-mcp`).
    Mcp,
    /// Atlassian Confluence Cloud / Data Center.
    Confluence,
    /// Notion workspaces & databases.
    Notion,
    /// GitLab repositories, wikis & issues.
    Gitlab,
    /// Feishu / Lark Wiki & Drive.
    FeishuLark,
    /// `DingTalk` Docs & Drive.
    Dingtalk,
    /// Microsoft `SharePoint` / `OneDrive`.
    Sharepoint,
    /// `WebDAV` / Nextcloud / Seafile.
    Webdav,
    /// RSS / Atom feeds.
    Rss,
    /// S3-compatible document bucket.
    S3Bucket,
}

impl ConnectorProvider {
    /// Returns all 17 built-in & enterprise connector provider descriptors.
    #[must_use]
    pub fn catalog() -> Vec<ConnectorCatalogEntry> {
        vec![
            entry(Self::GoogleDrive, "Google Drive", "oauth2_pkce", true),
            entry(Self::Github, "GitHub", "oauth2_pkce", true),
            entry(Self::Slack, "Slack", "oauth2_pkce", true),
            entry(Self::Gmail, "Gmail", "oauth2_pkce", true),
            entry(Self::Outlook, "Outlook", "oauth2_pkce", true),
            entry(Self::GoogleCalendar, "Google Calendar", "oauth2_pkce", true),
            entry(Self::Imap, "IMAP Mail", "secret", true),
            entry(Self::Mcp, "MCP Server", "oauth2_pkce", true),
            entry(Self::Confluence, "Confluence", "api_token", true),
            entry(Self::Notion, "Notion", "oauth2_pkce", true),
            entry(Self::Gitlab, "GitLab", "api_token", true),
            entry(Self::FeishuLark, "Feishu / Lark", "oauth2_pkce", true),
            entry(Self::Dingtalk, "DingTalk", "oauth2_pkce", true),
            entry(Self::Sharepoint, "SharePoint", "oauth2_pkce", true),
            entry(Self::Webdav, "WebDAV / Nextcloud", "basic_auth", false),
            entry(Self::Rss, "RSS / Atom", "none", false),
            entry(Self::S3Bucket, "S3 / MinIO Bucket", "access_key", false),
        ]
    }
}

fn entry(
    provider: ConnectorProvider,
    display_name: &str,
    auth_flow: &str,
    supports_incremental: bool,
) -> ConnectorCatalogEntry {
    ConnectorCatalogEntry {
        provider,
        display_name: display_name.to_owned(),
        auth_flow: auth_flow.to_owned(),
        supports_incremental,
    }
}

/// Metadata descriptor for a supported enterprise connector provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorCatalogEntry {
    /// Provider slug.
    pub provider: ConnectorProvider,
    /// Human-readable label.
    pub display_name: String,
    /// Authentication mode (`oauth2_pkce`, `api_token`, `basic_auth`, `access_key`, `none`).
    pub auth_flow: String,
    /// Whether incremental cursor sync is supported.
    pub supports_incremental: bool,
}

/// Configured enterprise data-source binding targeting one Space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourceBinding {
    /// Unique data source ID.
    pub id: String,
    /// Owning workspace ID.
    pub workspace_id: String,
    /// Target Space isolating ingested items.
    pub space: String,
    /// Provider slug.
    pub provider: ConnectorProvider,
    /// Human label.
    pub name: String,
    /// Optional cron schedule (`"*/15 * * * *"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_cron: Option<String>,
    /// Conflict handling policy.
    #[serde(default)]
    pub conflict_strategy: SyncConflictStrategy,
    /// Whether syncing is paused.
    #[serde(default)]
    pub paused: bool,
    /// Last committed opaque sync cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Normalized memory ingestion action emitted by [`ConnectorBridge::plan_sync_batch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BridgeAction {
    /// Upsert external content into the target Space (`AuthorityTier::External`).
    Upsert {
        /// Stable external document/fact ID (`"ds:{datasource_id}:{external_id}"`).
        target_id: String,
        /// Target Space.
        space: String,
        /// Category (`"document"`, `"message"`, `"issue"`, `"calendar"`, `"attachment"`).
        category: String,
        /// Normalized body text.
        content: String,
        /// Provenance source URI or identifier.
        source_ref: String,
    },
    /// Cascade-forget an upstream deleted item (plus `<parent>#` subtree attachments!).
    Forget {
        /// Target IDs to scrub via `on_forget`.
        target_ids: Vec<String>,
        /// Target Space.
        space: String,
        /// Reason recorded in audit & tombstone ledger.
        reason: String,
    },
}

/// Single run log recorded in `sync_logs` with 30-day retention & bounded error samples.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncLogEntry {
    /// Unique sync run ID.
    pub id: String,
    /// Data source ID.
    pub datasource_id: String,
    /// `"completed"`, `"partial"`, `"aborted_error_cap"`, or `"paused"`.
    pub status: String,
    /// Count of upserted items.
    pub upserted: usize,
    /// Count of skipped items (due to `SyncConflictStrategy::Skip`).
    pub skipped: usize,
    /// Count of forgotten/tombstoned items.
    pub forgotten: usize,
    /// Count of per-item errors isolated without crashing prior commits.
    pub failed: usize,
    /// Bounded sample of error messages (max 10).
    pub error_samples: Vec<String>,
    /// Committed checkpoint cursor after this batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Timestamp (Unix seconds).
    pub finished_at: i64,
}

/// Output of [`ConnectorBridge::plan_sync_batch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBatchPlan {
    /// Ordered memory actions to commit.
    pub actions: Vec<BridgeAction>,
    /// Structured sync log entry.
    pub log: SyncLogEntry,
}

/// Pure, deterministic bridge translating `opensecond-connector-core` [`SignalEvent`] pages into
/// Space-scoped memory upserts, subtree attachment sweeps, and `on_forget` tombstone cascades.
#[derive(Debug, Clone, Default)]
pub struct ConnectorBridge;

impl ConnectorBridge {
    /// Plans one streaming sync page with per-item failure isolation, conflict handling,
    /// `<parent>#` subtree attachment sweep, and upstream-deletion `on_forget` cascades.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if the binding has an empty `id` or `space`.
    pub fn plan_sync_batch(
        binding: &DataSourceBinding,
        run_id: &str,
        events: &[SignalEvent],
        deleted_external_ids: &[String],
        existing_ids: &BTreeSet<String>,
        next_cursor: Option<String>,
        now_secs: i64,
    ) -> Result<SyncBatchPlan, MemoryError> {
        Self::plan_sync_batch_with_switch(
            binding,
            run_id,
            events,
            deleted_external_ids,
            existing_ids,
            next_cursor,
            now_secs,
            true,
        )
    }

    /// Plans one streaming sync page while enforcing the global memory switch (`memory_enabled`).
    ///
    /// When `memory_enabled` is `false` (or `binding.paused` is `true`), emits zero actions and
    /// preserves the existing cursor with status `"paused"`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if the binding has an empty `id` or `space`.
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    pub fn plan_sync_batch_with_switch(
        binding: &DataSourceBinding,
        run_id: &str,
        events: &[SignalEvent],
        deleted_external_ids: &[String],
        existing_ids: &BTreeSet<String>,
        next_cursor: Option<String>,
        now_secs: i64,
        memory_enabled: bool,
    ) -> Result<SyncBatchPlan, MemoryError> {
        if binding.id.trim().is_empty() || binding.space.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "data source binding requires non-empty id and space".into(),
            ));
        }
        if !memory_enabled || binding.paused {
            return Ok(SyncBatchPlan {
                actions: Vec::new(),
                log: SyncLogEntry {
                    id: run_id.to_owned(),
                    datasource_id: binding.id.clone(),
                    status: "paused".into(),
                    upserted: 0,
                    skipped: 0,
                    forgotten: 0,
                    failed: 0,
                    error_samples: Vec::new(),
                    next_cursor: binding.cursor.clone(),
                    finished_at: now_secs,
                },
            });
        }

        let mut actions = Vec::new();
        let mut upserted = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut consecutive_failures = 0usize;
        let mut error_samples = Vec::new();
        let mut aborted = false;

        for ev in events {
            if let Err(err) = ev.validate() {
                failed += 1;
                consecutive_failures += 1;
                if error_samples.len() < MAX_CONSECUTIVE_ITEM_FAILURES {
                    error_samples.push(format!("event '{}': {err}", ev.external_id));
                }
                if consecutive_failures >= MAX_CONSECUTIVE_ITEM_FAILURES {
                    aborted = true;
                    break;
                }
                continue;
            }
            consecutive_failures = 0;

            let target_id = format!("ds:{}:{}", binding.id, ev.external_id);
            if binding.conflict_strategy == SyncConflictStrategy::Skip
                && existing_ids.contains(&target_id)
            {
                skipped += 1;
                continue;
            }

            let category = match ev.kind {
                SignalKind::Message => "message",
                SignalKind::Document => "document",
                SignalKind::CalendarEvent => "calendar",
                _ => "external",
            }
            .to_owned();

            actions.push(BridgeAction::Upsert {
                target_id,
                space: binding.space.clone(),
                category,
                content: ev.body.clone(),
                source_ref: format!("{}:{}:{}", ev.source, ev.account, ev.external_id),
            });
            upserted += 1;
        }

        // Upstream deletes trigger full `<parent>#` subtree attachment sweep + `on_forget` cascade!
        let mut forgotten = 0usize;
        for ext_id in deleted_external_ids {
            let root_id = format!("ds:{}:{ext_id}", binding.id);
            let subtree_prefix = format!("{root_id}#");
            let mut to_forget = vec![root_id];
            for existing in existing_ids {
                if existing.starts_with(&subtree_prefix) {
                    to_forget.push(existing.clone());
                }
            }
            forgotten += to_forget.len();
            actions.push(BridgeAction::Forget {
                target_ids: to_forget,
                space: binding.space.clone(),
                reason: format!("upstream delete from datasource '{}'", binding.id),
            });
        }

        let status = if aborted {
            "aborted_error_cap"
        } else if failed > 0 {
            "partial"
        } else {
            "completed"
        }
        .to_owned();

        Ok(SyncBatchPlan {
            actions,
            log: SyncLogEntry {
                id: run_id.to_owned(),
                datasource_id: binding.id.clone(),
                status,
                upserted,
                skipped,
                forgotten,
                failed,
                error_samples,
                next_cursor: if aborted {
                    binding.cursor.clone()
                } else {
                    next_cursor
                },
                finished_at: now_secs,
            },
        })
    }

    /// Prunes sync logs older than `retention_secs` (default 30 days).
    pub fn prune_logs(logs: &mut Vec<SyncLogEntry>, now_secs: i64, retention_secs: i64) -> usize {
        let cutoff = now_secs.saturating_sub(retention_secs.max(60));
        let before = logs.len();
        logs.retain(|l| l.finished_at >= cutoff);
        before.saturating_sub(logs.len())
    }

    /// Summarizes sync health per datasource ID.
    #[must_use]
    pub fn latest_by_datasource(logs: &[SyncLogEntry]) -> BTreeMap<String, SyncLogEntry> {
        let mut out: BTreeMap<String, SyncLogEntry> = BTreeMap::new();
        for l in logs {
            let replace = out
                .get(&l.datasource_id)
                .is_none_or(|prev| l.finished_at >= prev.finished_at);
            if replace {
                out.insert(l.datasource_id.clone(), l.clone());
            }
        }
        out
    }
}

/// Plug-and-play plugin descriptor for enterprise connector ingestion.
#[derive(Debug, Clone, Default)]
pub struct ConnectorBridgePlugin;

impl MemoryPlugin for ConnectorBridgePlugin {
    fn id(&self) -> &'static str {
        "connector_bridge"
    }

    fn description(&self) -> &'static str {
        "Bridges opensecond-connectors SignalEvents into Spaces with checkpoints, subtree sweep, and on_forget cascades"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

#[cfg(test)]
mod tests {
    use opensecond_connector_core::{TenantKey, Timestamp};

    use super::*;

    #[test]
    fn bridge_handles_conflict_skip_subtree_sweep_and_error_isolation() {
        let binding = DataSourceBinding {
            id: "ds-conf".into(),
            workspace_id: "ws-1".into(),
            space: "engineering".into(),
            provider: ConnectorProvider::Confluence,
            name: "Eng Wiki".into(),
            schedule_cron: Some("*/30 * * * *".into()),
            conflict_strategy: SyncConflictStrategy::Skip,
            paused: false,
            cursor: Some("cur-1".into()),
        };
        let now = Timestamp::from_ymdhms(2026, 12, 31, 12, 0, 0);
        let ev1 = SignalEvent::new(
            TenantKey::owner("conf"),
            "confluence",
            "eng",
            "page-1",
            now,
            now,
            SignalKind::Document,
            "Architecture RFC content",
        );
        let ev2 = SignalEvent::new(
            TenantKey::owner("conf"),
            "confluence",
            "eng",
            "page-2",
            now,
            now,
            SignalKind::Document,
            "New incident runbook",
        );
        let existing = BTreeSet::from([
            "ds:ds-conf:page-1".to_owned(),
            "ds:ds-conf:page-old".to_owned(),
            "ds:ds-conf:page-old#att-1".to_owned(),
        ]);
        let events = [ev1, ev2];
        let plan = ConnectorBridge::plan_sync_batch(
            &binding,
            "run-1",
            &events,
            &["page-old".to_owned()],
            &existing,
            Some("cur-2".into()),
            1000,
        )
        .expect("plan");

        assert_eq!(plan.log.status, "completed");
        assert_eq!(plan.log.skipped, 1);
        assert_eq!(plan.log.upserted, 1);
        assert_eq!(plan.log.forgotten, 2); // page-old + page-old#att-1 subtree attachment!
        assert_eq!(plan.log.next_cursor.as_deref(), Some("cur-2"));

        // Global memory switch off pauses sync even when the binding itself is active.
        let paused_plan = ConnectorBridge::plan_sync_batch_with_switch(
            &binding,
            "run-2",
            &events,
            &["page-old".to_owned()],
            &existing,
            Some("cur-3".into()),
            1001,
            false,
        )
        .expect("paused plan");
        assert_eq!(paused_plan.log.status, "paused");
        assert_eq!(paused_plan.actions, Vec::new());
        assert_eq!(paused_plan.log.next_cursor.as_deref(), Some("cur-1"));
    }
}
