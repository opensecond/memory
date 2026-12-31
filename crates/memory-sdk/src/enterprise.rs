//! Enterprise zero-I/O domain contracts for `opensecond-memory`:
//!
//! - Terminal [`Principal`] isolation across web, API keys, external users, embeds, IM, and MCP.
//! - [`ClassificationTier`] information-flow levels (`Public < Internal < Confidential < Restricted`).
//! - Normalized [`SourceLocator`] spans for clickable PDF/Office/Markdown/Audio citations.
//! - [`DocumentRecord`], [`DocumentChunk`], [`ChunkType`], and [`ChunkRevision`] models.
//! - Unified [`BlobStore`] and [`EnterpriseStorePort`] port traits for swappable storage backends.
//! - Fine-grained [`ApiCapability`] & [`ApiKeyScope`] definitions, [`AuditEvent`] records,
//!   and [`DeploymentCapabilities`] runtime probing (`GET /api/v1/capabilities`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;

/// Terminal caller identity used for strict per-user memory, `ReBAC`, rate-limit, and audit scoping.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Principal {
    /// Authenticated human web/desktop/mobile user within an active workspace.
    WebUser {
        /// Stable user identifier.
        user_id: String,
        /// Active workspace identifier (`None` when in tenantless mode).
        workspace_id: Option<String>,
        /// Whether the user holds platform-wide system administrator privileges.
        #[serde(default)]
        is_system_admin: bool,
    },
    /// Workspace-scoped machine API key acting as the workspace itself.
    ApiTenantKey {
        /// Key identifier.
        key_id: String,
        /// Bound workspace identifier.
        workspace_id: String,
    },
    /// Platform-scoped machine API key (may select target workspace per request).
    ApiPlatformKey {
        /// Key identifier.
        key_id: String,
    },
    /// End-user identity delegated via a workspace API key (direct header or signed HS256 JWT).
    ApiExternalUser {
        /// Host application's stable end-user identifier.
        external_user_id: String,
        /// Bound workspace identifier.
        workspace_id: String,
        /// Delegating API key identifier.
        key_id: String,
    },
    /// Anonymous visitor interacting through an embeddable public channel.
    EmbedVisitor {
        /// Embed channel identifier.
        channel_id: String,
        /// Ephemeral or cookie-bound visitor identifier.
        visitor_id: String,
        /// Workspace owning the channel.
        workspace_id: String,
    },
    /// Verified host-authenticated user exchanged into an embeddable channel session.
    EmbedUser {
        /// Embed channel identifier.
        channel_id: String,
        /// Verified host user identifier.
        user_id: String,
        /// Workspace owning the channel.
        workspace_id: String,
    },
    /// External IM user (Slack, Teams, Telegram, Feishu/Lark, etc.).
    ImUser {
        /// IM platform slug (e.g. `"slack"`, `"feishu"`).
        platform: String,
        /// Platform-scoped user identifier.
        external_id: String,
        /// Workspace owning the IM channel.
        workspace_id: String,
    },
    /// Scoped MCP server endpoint caller (`/mcp/:endpoint_id`).
    McpEndpoint {
        /// Endpoint identifier.
        endpoint_id: String,
        /// Workspace owning the endpoint.
        workspace_id: String,
    },
    /// Internal background worker or system maintenance task.
    System {
        /// Worker or subsystem identifier.
        subsystem: String,
    },
}

impl Principal {
    /// Returns a canonical, collision-free storage key identifying this principal.
    #[must_use]
    pub fn storage_id(&self) -> String {
        match self {
            Self::WebUser { user_id, .. } => format!("web_user:{user_id}"),
            Self::ApiTenantKey {
                key_id,
                workspace_id,
            } => format!("api_tenant:{workspace_id}:{key_id}"),
            Self::ApiPlatformKey { key_id } => format!("api_platform:{key_id}"),
            Self::ApiExternalUser {
                external_user_id,
                workspace_id,
                ..
            } => format!("api_ext:{workspace_id}:{external_user_id}"),
            Self::EmbedVisitor {
                channel_id,
                visitor_id,
                ..
            } => format!("embed_visitor:{channel_id}:{visitor_id}"),
            Self::EmbedUser {
                channel_id,
                user_id,
                ..
            } => format!("embed_user:{channel_id}:{user_id}"),
            Self::ImUser {
                platform,
                external_id,
                workspace_id,
            } => format!("im:{workspace_id}:{platform}:{external_id}"),
            Self::McpEndpoint {
                endpoint_id,
                workspace_id,
            } => format!("mcp:{workspace_id}:{endpoint_id}"),
            Self::System { subsystem } => format!("system:{subsystem}"),
        }
    }

    /// Returns the active workspace identifier associated with this principal, if any.
    #[must_use]
    pub fn workspace_id(&self) -> Option<&str> {
        match self {
            Self::WebUser { workspace_id, .. } => workspace_id.as_deref(),
            Self::ApiTenantKey { workspace_id, .. }
            | Self::ApiExternalUser { workspace_id, .. }
            | Self::EmbedVisitor { workspace_id, .. }
            | Self::EmbedUser { workspace_id, .. }
            | Self::ImUser { workspace_id, .. }
            | Self::McpEndpoint { workspace_id, .. } => Some(workspace_id.as_str()),
            Self::ApiPlatformKey { .. } | Self::System { .. } => None,
        }
    }

    /// Returns `true` if this principal is a platform-wide system administrator.
    #[must_use]
    pub const fn is_system_admin(&self) -> bool {
        matches!(
            self,
            Self::WebUser {
                is_system_admin: true,
                ..
            } | Self::System { .. }
        )
    }
}

/// Ordered information-flow security classification tier (`Public < Internal < Confidential < Restricted`).
///
/// Maps directly onto `opensecond-route`'s DIFC `TrustLattice` so sensitive enterprise facts and
/// chunks cannot silently leak into lower-clearance Spaces, public embeds, or cloud egress sinks.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationTier {
    /// Freely shareable (e.g. public documentation, public embed channels).
    Public = 0,
    /// Standard organization/workspace internal data (default).
    #[default]
    Internal = 1,
    /// Sensitive team/customer data requiring explicit clearance.
    Confidential = 2,
    /// Strictly local/sovereign data; cloud egress is forbidden unless explicitly declassified.
    Restricted = 3,
}

impl ClassificationTier {
    /// Returns the canonical lowercase string label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Restricted => "restricted",
        }
    }

    /// Parses a classification label.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] for unknown values.
    pub fn parse(raw: &str) -> Result<Self, MemoryError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "public" => Ok(Self::Public),
            "internal" => Ok(Self::Internal),
            "confidential" => Ok(Self::Confidential),
            "restricted" => Ok(Self::Restricted),
            other => Err(MemoryError::InvalidInput(format!(
                "invalid classification tier '{other}'"
            ))),
        }
    }

    /// Returns `true` if data at `self` may flow to a sink with `sink_clearance` and `is_cloud_egress`.
    #[must_use]
    pub const fn can_flow_to(self, sink_clearance: Self, is_cloud_egress: bool) -> bool {
        if (self as u8) > (sink_clearance as u8) {
            return false;
        }
        if is_cloud_egress && matches!(self, Self::Restricted) {
            return false;
        }
        true
    }
}

/// Normalized locator pointing back to an exact visual/structural region of an ingested source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceLocator {
    /// PDF page (1-based) and normalized top-left bounding box `[x0, y0, x1, y1]` in `[0.0, 1.0]`.
    Pdf {
        /// 1-based PDF page number.
        page: u32,
        /// Normalized `[x0, y0, x1, y1]` bounding box.
        bbox: [f32; 4],
    },
    /// Word/OOXML document paragraph index.
    Docx {
        /// 0-based paragraph index.
        paragraph: u32,
    },
    /// Spreadsheet sheet name, 1-based row, and optional column label.
    Spreadsheet {
        /// Worksheet name.
        sheet: String,
        /// 1-based row number.
        row: u32,
        /// Optional column identifier (e.g. `"B"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        col: Option<String>,
    },
    /// Markdown heading breadcrumb and 1-based source line.
    Markdown {
        /// Heading path (e.g. `"# Architecture > ## Security"`).
        heading: String,
        /// 1-based line number.
        line: u32,
    },
    /// HTML document CSS selector.
    Html {
        /// CSS selector locating the source block.
        selector: String,
    },
    /// Audio/video transcript segment in milliseconds.
    Audio {
        /// Start offset in milliseconds.
        start_ms: u64,
        /// End offset in milliseconds.
        end_ms: u64,
    },
    /// UTF-8 character/code-point span `[start, end)` within a source text buffer.
    TextSpan {
        /// Inclusive start character offset.
        start: usize,
        /// Exclusive end character offset.
        end: usize,
    },
}

/// Ingestion lifecycle status of an enterprise document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentParseStatus {
    /// Queued for parsing.
    #[default]
    Pending,
    /// Currently being parsed and chunked.
    Processing,
    /// Core chunks are searchable; enrichment subtasks (summary, questions, wiki, graph) remain.
    Finalizing,
    /// All parsing and enrichment steps completed.
    Completed,
    /// Terminal parsing failure.
    Failed,
    /// Canceled by user or replacement attempt.
    Cancelled,
    /// Scheduled for cascading deletion.
    Deleting,
}

impl DocumentParseStatus {
    /// Returns canonical lowercase string representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Processing => "processing",
            Self::Finalizing => "finalizing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Deleting => "deleting",
        }
    }
}

/// Canonical metadata record for an ingested enterprise document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentRecord {
    /// Unique document identifier.
    pub id: String,
    /// Owning workspace identifier (`"default"` in Lite mode).
    pub workspace_id: String,
    /// Space namespace isolating this document.
    pub space: String,
    /// Optional hierarchical folder path (e.g. `"engineering/specs"`).
    #[serde(default)]
    pub folder_path: String,
    /// Human-readable title or filename.
    pub title: String,
    /// Source type (`"file"`, `"url"`, `"manual"`, `"datasource"`, `"faq"`).
    pub source_type: String,
    /// Optional originating connector data source ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datasource_id: Option<String>,
    /// Optional external identifier within the originating data source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    /// Content SHA-256 hash for deduplication.
    #[serde(default)]
    pub file_hash: String,
    /// Optional object storage blob handle (`resource_blobs.id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob_id: Option<String>,
    /// Current ingestion status.
    pub parse_status: DocumentParseStatus,
    /// Monotonic attempt counter fencing atomic in-place reparses.
    pub current_attempt: u64,
    /// Remaining enrichment subtasks before transitioning `finalizing -> completed`.
    pub pending_subtasks: u32,
    /// Security classification tier.
    #[serde(default)]
    pub classification: ClassificationTier,
    /// Structured AI-generated profile JSON (gist, topics, `doc_type`, sample questions).
    #[serde(default)]
    pub profile: serde_json::Value,
    /// User-authored custom metadata KV pairs.
    #[serde(default)]
    pub custom_metadata: BTreeMap<String, serde_json::Value>,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last update timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Role of a chunk within a document hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChunkType {
    /// Standard indexed child text chunk.
    #[default]
    Text,
    /// Unindexed parent context chunk wrapping multiple child chunks.
    ParentText,
    /// OCR text extracted from an embedded image or scanned page.
    ImageOcr,
    /// VLM-generated semantic caption for an image.
    ImageCaption,
    /// Direct multimodal image embedding vector chunk.
    ImageVector,
    /// Document-level executive summary chunk.
    Summary,
    /// Extracted knowledge-graph entity node chunk.
    Entity,
    /// Extracted knowledge-graph relationship chunk.
    Relationship,
    /// Curated FAQ / Q&A pair chunk.
    Faq,
    /// Ephemeral web-search result chunk.
    WebSearch,
    /// Structured data-table executive summary chunk.
    TableSummary,
    /// Structured data-table column schema/sample chunk.
    TableColumn,
    /// LLM-synthesized Living Wiki page chunk.
    WikiPage,
}

impl ChunkType {
    /// Returns canonical `snake_case` string label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::ParentText => "parent_text",
            Self::ImageOcr => "image_ocr",
            Self::ImageCaption => "image_caption",
            Self::ImageVector => "image_vector",
            Self::Summary => "summary",
            Self::Entity => "entity",
            Self::Relationship => "relationship",
            Self::Faq => "faq",
            Self::WebSearch => "web_search",
            Self::TableSummary => "table_summary",
            Self::TableColumn => "table_column",
            Self::WikiPage => "wiki_page",
        }
    }
}

/// A single chunk produced from a document, FAQ, table, image, or wiki page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentChunk {
    /// Unique chunk identifier.
    pub id: String,
    /// Owning document identifier.
    pub document_id: String,
    /// Space namespace.
    pub space: String,
    /// Ingestion attempt that produced this chunk.
    pub attempt: u64,
    /// Chunk classification.
    pub chunk_type: ChunkType,
    /// Optional parent chunk ID for parent-child expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_chunk_id: Option<String>,
    /// Optional previous sibling chunk ID for neighbor window expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_chunk_id: Option<String>,
    /// Optional next sibling chunk ID for neighbor window expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_chunk_id: Option<String>,
    /// Heading breadcrumb context header (kept separate from `content` to preserve exact spans).
    #[serde(default)]
    pub context_header: String,
    /// Current editable chunk text.
    pub content: String,
    /// Immutable original parsed text before inline edits.
    pub source_content: String,
    /// Monotonic optimistic-concurrency revision counter.
    pub content_revision: u64,
    /// Source locators mapping back to pages/bboxes/cells/lines.
    #[serde(default)]
    pub source_locators: Vec<SourceLocator>,
    /// Optional synthetic questions generated for this chunk.
    #[serde(default)]
    pub generated_questions: Vec<String>,
    /// Structured metadata (FAQ pairs, image refs, table schemas, etc.).
    #[serde(default)]
    pub metadata: serde_json::Value,
    /// Indexing status (`"ready"`, `"processing"`, `"failed"`, `"disabled"`).
    pub status: String,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last update timestamp (Unix seconds).
    pub updated_at: i64,
}

impl DocumentChunk {
    /// Returns the text sent to embedding/lexical indexers (prepending `context_header` if present).
    #[must_use]
    pub fn embedding_content(&self) -> String {
        if self.context_header.trim().is_empty() {
            self.content.clone()
        } else {
            format!("{}\n\n{}", self.context_header.trim(), self.content)
        }
    }
}

/// Immutable snapshot of a chunk before an inline edit (powers diff & one-click revert).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkRevision {
    /// Unique revision record ID.
    pub id: String,
    /// Chunk ID.
    pub chunk_id: String,
    /// Revision number captured.
    pub revision: u64,
    /// Chunk content at this revision.
    pub content: String,
    /// Principal who performed the edit.
    pub editor_principal: String,
    /// Timestamp (Unix seconds).
    pub created_at: i64,
}

/// Supported object-storage backend providers.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BlobBackendKind {
    /// Local filesystem directory with strict path-traversal containment.
    #[default]
    Local,
    /// AWS S3 or generic S3-compatible endpoint.
    S3,
    /// `MinIO` S3-compatible object store.
    Minio,
    /// Cloudflare R2.
    R2,
    /// Google Cloud Storage.
    Gcs,
    /// Alibaba Cloud OSS.
    Oss,
    /// Tencent Cloud COS.
    Cos,
    /// Azure Blob Storage.
    Azure,
}

impl BlobBackendKind {
    /// Returns canonical lowercase provider slug.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::S3 => "s3",
            Self::Minio => "minio",
            Self::R2 => "r2",
            Self::Gcs => "gcs",
            Self::Oss => "oss",
            Self::Cos => "cos",
            Self::Azure => "azure",
        }
    }

    /// Parses a backend provider slug.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] for unknown provider slugs.
    pub fn parse(raw: &str) -> Result<Self, MemoryError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Self::Local),
            "s3" => Ok(Self::S3),
            "minio" => Ok(Self::Minio),
            "r2" => Ok(Self::R2),
            "gcs" => Ok(Self::Gcs),
            "oss" => Ok(Self::Oss),
            "cos" => Ok(Self::Cos),
            "azure" => Ok(Self::Azure),
            other => Err(MemoryError::InvalidInput(format!(
                "unsupported blob backend '{other}'"
            ))),
        }
    }
}

/// Reference to a stored binary blob tracked in `resource_blobs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobRef {
    /// Unique blob record ID (`resource://<id>`).
    pub id: String,
    /// Owning workspace ID.
    pub workspace_id: String,
    /// Storage backend ID (`"local"` or configured backend UUID).
    pub backend_id: String,
    /// Provider kind.
    pub backend_kind: BlobBackendKind,
    /// Relative object key inside the backend.
    pub object_key: String,
    /// Hex-encoded SHA-256 content digest.
    pub sha256: String,
    /// MIME content type.
    pub mime: String,
    /// Byte length.
    pub size_bytes: u64,
    /// Reference count across active documents/chunks (blob deleted only when 0).
    pub ref_count: u64,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
}

/// Synchronous zero-I/O port trait for pluggable object storage backends.
pub trait BlobStore: Send + Sync {
    /// Backend identifier (e.g. `"local"` or tenant backend UUID).
    fn backend_id(&self) -> &str;

    /// Backend provider kind.
    fn kind(&self) -> BlobBackendKind;

    /// Persists `bytes` at relative `key` and returns the canonical stored object key.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on path traversal or [`MemoryError::Storage`] on I/O failure.
    fn put(&self, key: &str, bytes: &[u8]) -> Result<String, MemoryError>;

    /// Reads the full byte payload at `key`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if missing or [`MemoryError::Storage`] on I/O failure.
    fn get(&self, key: &str) -> Result<Vec<u8>, MemoryError>;

    /// Deletes the object at `key` (idempotent if already absent).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if deletion fails.
    fn delete(&self, key: &str) -> Result<(), MemoryError>;

    /// Checks whether an object exists at `key`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on backend probe failure.
    fn exists(&self, key: &str) -> Result<bool, MemoryError>;
}

/// Fine-grained API capability scopes (fail-closed across Tenant & Platform API keys).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiCapability {
    // --- Tenant capabilities ---
    /// Search and recall memories & chunks.
    Recall,
    /// Write, revise, and pin memories.
    Remember,
    /// Forget memories and trigger tombstone cascades.
    Forget,
    /// Execute grounded RAG chat and answer synthesis.
    Chat,
    /// Upload, parse, edit, and delete documents & chunks.
    Ingest,
    /// Read and edit FAQ entries.
    ManageFaq,
    /// Read and edit Living Wiki pages.
    ManageWiki,
    /// Manage Space definitions and settings.
    ManageSpaces,
    /// Manage external `DataSource` connectors and sync triggers.
    ManageConnectors,
    /// Manage workspace models and governance budgets.
    ManageModels,
    /// Manage MCP endpoints and external MCP services.
    ManageMcp,
    /// Manage embed channels and outbound webhooks.
    ManageChannels,
    /// Manage external vector and object storage backends.
    ManageStorage,
    /// Manage web search providers.
    ManageWebSearch,
    /// Run Space quality and security evaluations.
    RunEvaluations,
    /// Manage workspace members, roles, and invitations.
    ManageMembers,
    /// Manage cross-workspace Organization sharing.
    ManageOrgs,
    /// Read workspace audit logs.
    ReadAuditLog,
    /// Manage workspace-level settings.
    ManageWorkspaceSettings,
    // --- Platform capabilities (system-wide) ---
    /// Read all workspaces and platform status.
    SystemWorkspacesRead,
    /// Create, suspend, or configure workspaces and quotas.
    SystemWorkspacesManage,
    /// Read global system settings and model catalog.
    SystemSettingsRead,
    /// Update global system settings and model catalog.
    SystemSettingsManage,
    /// Inspect runtime durable job queues and dead letters.
    SystemRuntimeRead,
    /// Retry, cancel, or purge runtime jobs.
    SystemRuntimeManage,
    /// Read cross-workspace platform audit logs.
    SystemAuditRead,
}

impl ApiCapability {
    /// Returns `true` if this capability belongs to platform-wide system administration.
    #[must_use]
    pub const fn is_platform(self) -> bool {
        matches!(
            self,
            Self::SystemWorkspacesRead
                | Self::SystemWorkspacesManage
                | Self::SystemSettingsRead
                | Self::SystemSettingsManage
                | Self::SystemRuntimeRead
                | Self::SystemRuntimeManage
                | Self::SystemAuditRead
        )
    }
}

/// Scope of an issued API key (`Tenant` bound to one workspace vs `Platform` system-wide).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum ApiKeyScope {
    /// Bound strictly to a single workspace (cannot switch workspaces via `X-Workspace-ID`).
    Tenant {
        /// Owning workspace ID.
        workspace_id: String,
        /// Optional allowlist of Spaces this key may access (`None` = all workspace Spaces).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        space_allowlist: Option<Vec<String>>,
    },
    /// Platform-scoped key restricted to explicit platform capabilities.
    Platform,
}

/// Outcome recorded on an append-only audit event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    /// Action succeeded synchronously.
    Success,
    /// Action accepted for asynchronous execution.
    Accepted,
    /// Action denied by `AuthZ`, DLP, capability, or rate-limit guard.
    Denied,
    /// Action failed due to an internal or upstream error.
    Failed,
    /// Batch action completed with partial failures.
    Partial,
    /// Action canceled before completion.
    Canceled,
}

/// Append-only compliance & security audit event record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// Monotonic or UUID event identifier.
    pub id: String,
    /// Workspace ID (`"platform"` for system-wide events).
    pub workspace_id: String,
    /// Canonical storage ID of the acting [`Principal`].
    pub principal_id: String,
    /// Role or key scope label at the moment of execution.
    pub principal_role: String,
    /// Dot-namespaced action identifier (e.g. `"memory.forget"`, `"rebac.member_added"`).
    pub action: String,
    /// Target resource type (e.g. `"space"`, `"fact"`, `"document"`, `"api_key"`).
    pub resource_type: String,
    /// Target resource identifier.
    pub resource_id: String,
    /// Execution outcome.
    pub outcome: AuditOutcome,
    /// Structured non-secret detail payload.
    #[serde(default)]
    pub details: serde_json::Value,
    /// Optional Ed25519 signature over canonical event digest for tamper-evident receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_signature: Option<String>,
    /// Event timestamp (Unix seconds).
    pub created_at: i64,
}

/// Cryptographically signed compliance receipt (e.g. verified GDPR/BEMULA unlearning proof).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAuditReceipt {
    /// Audit event identifier covered by this receipt.
    pub event_id: String,
    /// Action signed (e.g. `"memory.forget"`).
    pub action: String,
    /// Canonical SHA-256 hex digest of the event payload.
    pub payload_sha256: String,
    /// Signing node's self-certifying machine ID.
    pub signer_machine_id: String,
    /// Signer's Ed25519 public key (encoded text).
    pub signer_public_key: String,
    /// Ed25519 signature (encoded text).
    pub signature: String,
    /// Issuance timestamp (Unix seconds).
    pub issued_at: i64,
}

/// Unified storage port trait shared by `stores/sqlite` and `stores/postgres` for enterprise records.
pub trait EnterpriseStorePort: Send + Sync {
    /// Inserts or updates a [`DocumentRecord`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn upsert_document(&self, doc: &DocumentRecord) -> Result<(), MemoryError>;

    /// Fetches a document by ID within a workspace.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn get_document(
        &self,
        workspace_id: &str,
        document_id: &str,
    ) -> Result<Option<DocumentRecord>, MemoryError>;

    /// Lists documents inside a workspace and optional Space.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn list_documents(
        &self,
        workspace_id: &str,
        space: Option<&str>,
        limit: usize,
    ) -> Result<Vec<DocumentRecord>, MemoryError>;

    /// Inserts or updates a [`DocumentChunk`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn upsert_chunk(&self, chunk: &DocumentChunk) -> Result<(), MemoryError>;

    /// Lists chunks belonging to a document.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn list_chunks(&self, document_id: &str) -> Result<Vec<DocumentChunk>, MemoryError>;

    /// Appends an immutable [`AuditEvent`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn append_audit_event(&self, event: &AuditEvent) -> Result<(), MemoryError>;

    /// Queries audit events for a workspace (`None` = platform-wide).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] on database failure.
    fn list_audit_events(
        &self,
        workspace_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<AuditEvent>, MemoryError>;
}

/// Live deployment capability advertisement returned by `GET /api/v1/capabilities`.
///
/// Enables `@opensecond/memory-ui`, `@opensecond/memory-admin`, and SDK clients to gracefully
/// adapt between single-binary Lite mode and full Enterprise deployments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeploymentCapabilities {
    /// Active deployment edition (`"lite"` or `"enterprise"`).
    pub edition: String,
    /// Active primary database dialect (`"sqlite"` or `"postgres"`).
    pub storage_dialect: String,
    /// Server binary semantic version.
    pub version: String,
    /// Feature availability map.
    pub features: DeploymentFeatures,
}

/// Individual feature flags exposed via [`DeploymentCapabilities`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct DeploymentFeatures {
    /// Multi-tenant workspaces & workspace switching.
    pub multi_tenant: bool,
    /// Zanzibar `ReBAC` organization & cross-workspace Space sharing.
    pub rebac_sharing: bool,
    /// OIDC SSO authentication.
    pub oidc_sso: bool,
    /// Multi-format document ingestion & adaptive chunking.
    pub documents_ingest: bool,
    /// External parser sidecar (heavy OCR / `MinerU` / `PaddleOCR` / `LibreOffice`).
    pub parser_sidecar: bool,
    /// Multimodal VLM captioning / Smart OCR / ASR.
    pub multimodal_vlm: bool,
    /// Curated FAQ / Q&A knowledge mode.
    pub faq_mode: bool,
    /// LLM-compiled Cognitive Living Wiki.
    pub living_wiki: bool,
    /// Structured CSV/XLSX tabular querying via typed DSL.
    pub data_tables: bool,
    /// External enterprise `DataSource` connectors.
    pub connectors: bool,
    /// Grounded RAG chat & OpenAI-compatible `/v1/chat/completions`.
    pub grounded_chat: bool,
    /// Optional `ReAct` agentic RAG mode.
    pub agentic_rag: bool,
    /// External web search & Markdown fetch fallback.
    pub web_search: bool,
    /// `FinOps` model governance budgets & circuit breakers.
    pub model_governance: bool,
    /// Public/authenticated embeddable channels & webhooks.
    pub embed_channels: bool,
    /// Built-in quality & security evaluation runner.
    pub evaluations: bool,
    /// External vector/graph store adapters (Qdrant/OpenSearch/Neo4j).
    pub external_vector_stores: bool,
    /// Zero-Redis durable background job queues.
    pub durable_jobs: bool,
    /// Append-only audit log with signed compliance receipts.
    pub audit_log: bool,
}

impl DeploymentCapabilities {
    /// Builds default capabilities for single-binary local Lite mode.
    #[must_use]
    pub fn lite(version: impl Into<String>) -> Self {
        Self {
            edition: "lite".to_owned(),
            storage_dialect: "sqlite".to_owned(),
            version: version.into(),
            features: DeploymentFeatures {
                multi_tenant: false,
                rebac_sharing: false,
                oidc_sso: false,
                documents_ingest: true,
                parser_sidecar: false,
                multimodal_vlm: false,
                faq_mode: true,
                living_wiki: true,
                data_tables: true,
                connectors: true,
                grounded_chat: true,
                agentic_rag: false,
                web_search: false,
                model_governance: true,
                embed_channels: true,
                evaluations: true,
                external_vector_stores: false,
                durable_jobs: true,
                audit_log: true,
            },
        }
    }

    /// Builds default capabilities for full PostgreSQL Enterprise mode.
    #[must_use]
    pub fn enterprise(version: impl Into<String>) -> Self {
        Self {
            edition: "enterprise".to_owned(),
            storage_dialect: "postgres".to_owned(),
            version: version.into(),
            features: DeploymentFeatures {
                multi_tenant: true,
                rebac_sharing: true,
                oidc_sso: true,
                documents_ingest: true,
                parser_sidecar: true,
                multimodal_vlm: true,
                faq_mode: true,
                living_wiki: true,
                data_tables: true,
                connectors: true,
                grounded_chat: true,
                agentic_rag: true,
                web_search: true,
                model_governance: true,
                embed_channels: true,
                evaluations: true,
                external_vector_stores: true,
                durable_jobs: true,
                audit_log: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn principal_storage_ids_are_distinct_and_workspace_scoped() {
        let web = Principal::WebUser {
            user_id: "u1".to_owned(),
            workspace_id: Some("ws1".to_owned()),
            is_system_admin: false,
        };
        let ext = Principal::ApiExternalUser {
            external_user_id: "u1".to_owned(),
            workspace_id: "ws1".to_owned(),
            key_id: "k1".to_owned(),
        };
        assert_ne!(web.storage_id(), ext.storage_id());
        assert_eq!(web.workspace_id(), Some("ws1"));
        assert_eq!(ext.workspace_id(), Some("ws1"));
        assert!(!web.is_system_admin());
    }

    #[test]
    fn classification_tier_enforces_monotonic_flow_and_cloud_egress() {
        assert!(ClassificationTier::Public.can_flow_to(ClassificationTier::Internal, true));
        assert!(!ClassificationTier::Confidential.can_flow_to(ClassificationTier::Internal, false));
        assert!(ClassificationTier::Restricted.can_flow_to(ClassificationTier::Restricted, false));
        assert!(!ClassificationTier::Restricted.can_flow_to(ClassificationTier::Restricted, true));
    }

    #[test]
    fn document_chunk_embedding_content_prepends_context_header() {
        let chunk = DocumentChunk {
            id: "c1".to_owned(),
            document_id: "d1".to_owned(),
            space: "engineering".to_owned(),
            attempt: 1,
            chunk_type: ChunkType::Text,
            parent_chunk_id: None,
            prev_chunk_id: None,
            next_chunk_id: None,
            context_header: "# Security\n## SSRF".to_owned(),
            content: "Pin DNS resolution at dial time.".to_owned(),
            source_content: "Pin DNS resolution at dial time.".to_owned(),
            content_revision: 1,
            source_locators: vec![SourceLocator::Pdf {
                page: 3,
                bbox: [0.1, 0.2, 0.9, 0.4],
            }],
            generated_questions: vec![],
            metadata: serde_json::Value::Null,
            status: "ready".to_owned(),
            created_at: 100,
            updated_at: 100,
        };
        assert_eq!(
            chunk.embedding_content(),
            "# Security\n## SSRF\n\nPin DNS resolution at dial time."
        );
    }
}
