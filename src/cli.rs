//! Command-line interface definitions and execution handlers for `opensecond-memory`.

use std::io::Read as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand, ValueEnum};
use tokio::sync::Mutex;

use crate::embed::EmbedConfig;
use crate::error::MemoryError;
use crate::hooks::{
    HookFormat, HookStdinPayload, derive_project_space, format_hook_output, run_session_end,
    run_session_start, run_user_prompt,
};
use crate::mcp::McpServer;
use crate::pipeline::MemoryPipeline;
use crate::pipeline::abstention::ThresholdAbstentionGate;
use crate::pipeline::extractor::ExtractorConfig;
use crate::pipeline::rerank::RerankConfig;
use crate::schema::default_db_path;
use crate::setup::{HttpAuth, SetupClient, SetupOptions, render_setup};
use crate::space::AccessPolicy;
use crate::store::{MemoryEngine, now_unix_secs};
use crate::transport::http::{HealthInfo, HttpSecurityConfig, serve_http_with_security, serve_ui};
use crate::transport::stdio::serve_stdio;
use crate::types::{
    AuthorityTier, FeedbackOutcome, FeedbackRequest, GraphLinkRequest, IngestRequest,
    LogLessonRequest, PlaybookOutcome, RecallRequest, RememberRequest,
};

/// Selectable `MemoryPipeline` preset for CLI/MCP runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PipelinePreset {
    /// Lightweight default pipeline (FTS5 + optional Vector + `ConceptGraph`).
    Default,
    /// Full Run-10 SOTA multi-subsystem pipeline (`OkapiBM25` + `EntityGraph` + 2-hop Bridge +
    /// Persona + Episodic + calibrated abstention gate).
    Sota,
}

impl PipelinePreset {
    /// Canonical lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Sota => "sota",
        }
    }
}

/// Standalone local-first AI agent memory & MCP server built on `opensecond/cognition`.
#[derive(Debug, Parser)]
#[command(
    name = "opensecond-memory",
    version,
    about = "One memory for all your AI apps. Tell one something once, and the others know it."
)]
pub struct Cli {
    /// Path to the SQLite database (defaults to `~/.opensecond-memory/memory.db`).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_DB")]
    pub db: Option<PathBuf>,

    /// Restrict access to one or more Spaces (repeatable or comma-separated).
    #[arg(
        long = "space",
        global = true,
        env = "OPENSECOND_MEMORY_SPACES",
        value_delimiter = ','
    )]
    pub spaces: Vec<String>,

    /// Cross-project Spaces searched automatically when `space` is omitted (`*` searches all
    /// permitted Spaces).
    #[arg(
        long = "read-spaces",
        global = true,
        env = "OPENSECOND_MEMORY_READ_SPACES",
        value_delimiter = ','
    )]
    pub read_spaces: Vec<String>,

    /// Default Space used for write operations when `space` is omitted.
    #[arg(
        long = "write-space",
        global = true,
        env = "OPENSECOND_MEMORY_WRITE_SPACE"
    )]
    pub write_space: Option<String>,

    /// Enforce read-only mode (refuse all mutations and skip recall reinforcement).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_READONLY")]
    pub readonly: bool,

    /// Optional local HTTP embedding endpoint URL (OpenAI-compatible or Ollama).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_EMBED_URL")]
    pub embed_url: Option<String>,

    /// Embedding model name when `--embed-url` is configured.
    #[arg(
        long,
        global = true,
        env = "OPENSECOND_MEMORY_EMBED_MODEL",
        default_value = "nomic-embed-text"
    )]
    pub embed_model: String,

    /// Optional Stage-2 HTTP cross-encoder reranker URL (`/v1/rerank`, e.g. `bge-reranker-v2-m3`).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_RERANK_URL")]
    pub rerank_url: Option<String>,

    /// Optional reranker model name forwarded to `--rerank-url`.
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_RERANK_MODEL")]
    pub rerank_model: Option<String>,

    /// Optional write-time HTTP fact extractor URL (`/v1/chat/completions`).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_EXTRACT_URL")]
    pub extract_url: Option<String>,

    /// Fact extractor model name when `--extract-url` is configured.
    #[arg(
        long,
        global = true,
        env = "OPENSECOND_MEMORY_EXTRACT_MODEL",
        default_value = "qwen2.5-3b-instruct"
    )]
    pub extract_model: String,

    /// Optional local cognitive memory model server URL (`/v1/chat/completions`, e.g. `opensecond-memory-4b-v1`).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_MODEL_URL")]
    pub memory_model_url: Option<String>,

    /// Local cognitive memory model alias when `--memory-model-url` is configured.
    #[arg(
        long,
        global = true,
        env = "OPENSECOND_MEMORY_MODEL_NAME",
        default_value = "opensecond-memory-4b-v1"
    )]
    pub memory_model: String,

    /// Retrieval pipeline preset (`default` or `sota`; defaults to `sota` when `--rerank-url` or `--memory-model-url` is set).
    #[arg(long, global = true, env = "OPENSECOND_MEMORY_PIPELINE", value_enum)]
    pub pipeline: Option<PipelinePreset>,

    /// Command to execute.
    #[command(subcommand)]
    pub command: Commands,
}

/// Top-level CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Run the MCP server over newline-delimited stdio JSON-RPC 2.0.
    Mcp,

    /// Run the Streamable HTTP MCP server & embedded standalone Web UI (`/`, `/mcp`, `/health`).
    Serve(ServeArgs),

    /// Launch the embedded standalone Web UI (`http://127.0.0.1:8742/`) and open it in a browser.
    Ui(UiArgs),

    /// Switch memory off in every app at once without deleting any memories.
    Off(JsonFlag),

    /// Switch memory back on for all apps.
    On(JsonFlag),

    /// Store a fact with provenance grounding, belief revision, and FSRS-5 scheduling.
    Remember(RememberArgs),

    /// Run hybrid recall (FTS5 BM25 + spreading activation + FSRS-5 + optional embeddings).
    Recall(RecallArgs),

    /// Print the token-budgeted Markdown memory profile for the active Space.
    Profile(ProfileArgs),

    /// List visible Spaces with fact, concept, lesson, conflict, and due-review counts.
    Spaces(JsonFlag),

    /// Inspect or mutate the Space-partitioned concept graph.
    Graph(GraphArgs),

    /// Manage trial and standing lessons/corrections and structured procedural playbooks.
    Lessons(LessonsArgs),

    /// Record closed-loop utility feedback (`helpful`, `unused`, `wrong`, `outdated`) for recalled facts.
    Feedback(FeedbackArgs),

    /// Inspect health stats, pipeline manifest, revision history, conflicts, or record an FSRS-5 review.
    Stats(StatsArgs),

    /// Distill raw conversation/session text into atomic facts & traits with write-gate deduplication.
    Ingest(IngestArgs),

    /// Idempotently import Markdown memory/context files or directories into a Space.
    Import(ImportArgs),

    /// Fast lifecycle hooks (`session-start`, `user-prompt`, `session-end`) for coding agents.
    Hook(HookArgs),

    /// Run hierarchical L0->L1->L2 memory consolidation (Episode Cards & Living Rollups) or inspect persisted rollups.
    Consolidate(ConsolidateArgs),

    /// Print a ready-to-paste MCP configuration snippet for a coding client.
    Setup(SetupArgs),

    /// Generate and store embedding vectors for existing active facts saved before `--embed-url` was connected.
    BackfillEmbeddings(BackfillEmbeddingsArgs),

    /// Run local diagnostics (version, resolved DB path, capabilities, and standard CLI exit codes).
    Doctor,

    /// Print the embedded `OpenAPI` 3.1.0 specification JSON for SDK generation and tooling.
    Schema,
}

/// Arguments for `serve`.
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Address and port to bind (`127.0.0.1:8742` by default).
    #[arg(
        long,
        env = "OPENSECOND_MEMORY_LISTEN",
        default_value = "127.0.0.1:8742"
    )]
    pub listen: SocketAddr,

    /// Optional Bearer authentication secret required on `/mcp`.
    #[arg(long, env = "OPENSECOND_MEMORY_TOKEN")]
    pub token: Option<String>,

    /// Additional browser `Origin` headers allowed to call `/api/*` and `/mcp` (comma-separated).
    #[arg(
        long = "allow-origin",
        env = "OPENSECOND_MEMORY_ALLOW_ORIGINS",
        value_delimiter = ','
    )]
    pub allow_origins: Vec<String>,

    /// Additional HTTP `Host` headers permitted beyond loopback and Tailscale `MagicDNS`.
    #[arg(
        long = "allow-host",
        env = "OPENSECOND_MEMORY_ALLOW_HOSTS",
        value_delimiter = ','
    )]
    pub allow_hosts: Vec<String>,
}

/// Arguments for `ui`.
#[derive(Debug, Args)]
pub struct UiArgs {
    /// Address and port to bind (`127.0.0.1:8742` by default).
    #[arg(
        long,
        env = "OPENSECOND_MEMORY_LISTEN",
        default_value = "127.0.0.1:8742"
    )]
    pub listen: SocketAddr,

    /// Optional Bearer authentication secret required on `/mcp` and `/api/*`.
    #[arg(long, env = "OPENSECOND_MEMORY_TOKEN")]
    pub token: Option<String>,

    /// Additional browser `Origin` headers allowed to call `/api/*` and `/mcp` (comma-separated).
    #[arg(
        long = "allow-origin",
        env = "OPENSECOND_MEMORY_ALLOW_ORIGINS",
        value_delimiter = ','
    )]
    pub allow_origins: Vec<String>,

    /// Additional HTTP `Host` headers permitted beyond loopback and Tailscale `MagicDNS`.
    #[arg(
        long = "allow-host",
        env = "OPENSECOND_MEMORY_ALLOW_HOSTS",
        value_delimiter = ','
    )]
    pub allow_hosts: Vec<String>,

    /// Do not automatically open the system web browser on startup.
    #[arg(long)]
    pub no_open: bool,
}

/// Arguments for `remember`.
#[derive(Debug, Args)]
pub struct RememberArgs {
    /// Memory value/assertion text to store.
    pub value: String,

    /// Subject or entity name.
    #[arg(long)]
    pub subject: Option<String>,

    /// Predicate or attribute name (canonicalized via `opensecond-ground`).
    #[arg(long)]
    pub attribute: Option<String>,

    /// Short display title.
    #[arg(long)]
    pub title: Option<String>,

    /// Grouping category (defaults to `general`).
    #[arg(long)]
    pub category: Option<String>,

    /// Epistemic authority tier (`owner`, `owner_confirmed`, `assistant`, `external`).
    #[arg(long, default_value = "owner")]
    pub authority: AuthorityTier,

    /// Provenance source label.
    #[arg(long, default_value = "cli")]
    pub source: String,

    /// Supporting excerpt or evidence metadata.
    #[arg(long)]
    pub evidence: Option<String>,

    /// Searchable tags (repeatable or comma-separated).
    #[arg(long = "tag", value_delimiter = ',')]
    pub tags: Vec<String>,

    /// Pin this fact into the top of the Space profile.
    #[arg(long)]
    pub pinned: bool,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `recall`.
#[derive(Debug, Args)]
pub struct RecallArgs {
    /// Query text to search for.
    pub query: String,

    /// Explicit list of Spaces to search across (`*` searches all permitted Spaces).
    #[arg(long = "spaces", value_delimiter = ',')]
    pub spaces: Vec<String>,

    /// Optional active project Space given a gentle relevance boost during cross-Space recall.
    #[arg(long)]
    pub active_space: Option<String>,

    /// Maximum hits to return.
    #[arg(long, default_value_t = 10)]
    pub limit: usize,

    /// Include superseded, contested, and retracted records.
    #[arg(long)]
    pub include_superseded: bool,

    /// Skip automatic FSRS-5 recall reinforcement writes.
    #[arg(long)]
    pub no_reinforce: bool,

    /// Concept-graph spreading-activation depth (`0..=3`).
    #[arg(long, default_value_t = 1)]
    pub hops: usize,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `profile`.
#[derive(Debug, Args)]
pub struct ProfileArgs {
    /// Approximate token budget (`chars / 4`).
    #[arg(long, default_value_t = 1500)]
    pub max_tokens: usize,

    /// Omit active standing and trial lessons from the profile.
    #[arg(long)]
    pub no_lessons: bool,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Shared `--json` output flag.
#[derive(Debug, Args)]
pub struct JsonFlag {
    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `graph`.
#[derive(Debug, Args)]
pub struct GraphArgs {
    /// Graph action (defaults to `inspect`).
    #[command(subcommand)]
    pub action: Option<GraphAction>,
}

/// Subcommands under `graph`.
#[derive(Debug, Subcommand)]
pub enum GraphAction {
    /// Inspect the full Space concept graph or one concept's neighborhood.
    Inspect {
        /// Optional center concept ID.
        #[arg(long)]
        concept: Option<String>,
        /// Maximum neighborhood hop radius (`1..=4`).
        #[arg(long, default_value_t = 2)]
        hops: usize,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Create or update a weighted directed edge inside one Space.
    Link {
        /// Origin concept ID.
        from: String,
        /// Target concept ID.
        to: String,
        /// Relationship kind (`requires`, `solves`, `contrasts_with`, `part_of`, `extends`).
        #[arg(long, default_value = "requires")]
        kind: String,
        /// Edge weight in `0.1..=2.0`.
        #[arg(long, default_value_t = 1.0)]
        weight: f64,
        /// Optional rationale.
        #[arg(long)]
        rationale: Option<String>,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Remove a directed edge inside one Space.
    Unlink {
        /// Origin concept ID.
        from: String,
        /// Target concept ID.
        to: String,
        /// Relationship kind.
        #[arg(long, default_value = "requires")]
        kind: String,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
}

/// Arguments for `lessons`.
#[derive(Debug, Args)]
pub struct LessonsArgs {
    /// Lesson action (defaults to `list`).
    #[command(subcommand)]
    pub action: Option<LessonsAction>,
}

/// Subcommands under `lessons`.
#[derive(Debug, Subcommand)]
pub enum LessonsAction {
    /// List lessons in the active Space.
    List {
        /// Status filter (`active`, `trial`, `standing`, `dropped`, `all`).
        #[arg(long, default_value = "active")]
        status: String,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Log a new trial (or standing) correction rule.
    Log {
        /// Actionable rule text.
        rule: String,
        /// Optional quote of what the user said.
        #[arg(long)]
        said: Option<String>,
        /// Optional summary of what went wrong.
        #[arg(long)]
        wrong: Option<String>,
        /// Store immediately as a standing rule.
        #[arg(long)]
        standing: bool,
        /// Optional trigger signature (error message, command, or task pattern).
        #[arg(long)]
        trigger: Option<String>,
        /// Optional environment tags (repeatable, e.g. `--env-tag macos --env-tag rust`).
        #[arg(long = "env-tag")]
        env_tags: Vec<String>,
        /// Optional verified steps (repeatable).
        #[arg(long = "step")]
        steps: Vec<String>,
        /// Optional explicit anti-patterns to avoid (repeatable).
        #[arg(long = "anti-pattern")]
        anti_patterns: Vec<String>,
        /// Optional linked source fact ID for cascading forget.
        #[arg(long)]
        source_fact_id: Option<String>,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Promote a trial lesson to a standing rule.
    Promote {
        /// Numeric lesson ID.
        id: i64,
        /// Optional updated rule text.
        #[arg(long)]
        rule: Option<String>,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Drop an active lesson.
    Drop {
        /// Numeric lesson ID.
        id: i64,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Record execution outcome (`success` or `failure`) on a procedural playbook.
    Feedback {
        /// Numeric lesson/playbook ID.
        id: i64,
        /// Execution outcome (`success` or `failure`).
        #[arg(long)]
        outcome: String,
        /// Optional note when recording a failure.
        #[arg(long)]
        note: Option<String>,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Match active procedural playbooks against a query or error signature.
    Match {
        /// Query or error text to match against playbooks.
        query: String,
        /// Optional environment tags (repeatable).
        #[arg(long = "env-tag")]
        env_tags: Vec<String>,
        /// Maximum playbooks to return.
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Permanently scrub and forget a lesson/playbook (0% stale-lesson leakage).
    Forget {
        /// Numeric lesson/playbook ID.
        id: i64,
        /// Emit JSON output.
        #[arg(long)]
        json: bool,
    },
}

/// Arguments for `feedback`.
#[derive(Debug, Args)]
pub struct FeedbackArgs {
    /// One or more recalled fact IDs (repeatable or comma-separated).
    #[arg(long = "fact-id", value_delimiter = ',', required = true)]
    pub fact_ids: Vec<String>,

    /// Feedback outcome (`helpful`, `unused`, `wrong`, `outdated`).
    #[arg(long)]
    pub outcome: String,

    /// Optional explanation recorded in feedback and revision audit logs.
    #[arg(long)]
    pub reason: Option<String>,

    /// Optional replacement value triggering AGM supersession when outcome is `wrong`/`outdated`
    /// on a single fact.
    #[arg(long)]
    pub replacement: Option<String>,

    /// Optional originating recall query for hit-rate diagnostics.
    #[arg(long)]
    pub query: Option<String>,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `stats`.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct StatsArgs {
    /// Show recent belief-revision history entries.
    #[arg(long)]
    pub history: bool,

    /// Show open belief conflicts awaiting resolution.
    #[arg(long)]
    pub conflicts: bool,

    /// Record an explicit FSRS-5 review for an item ID.
    #[arg(long)]
    pub review: Option<String>,

    /// Review outcome (`boost`, `easy`, `good`, `hard`, `again`).
    #[arg(long, default_value = "good")]
    pub outcome: String,

    /// Show active `MemoryPipeline` stages, rollout modes, and configured endpoints.
    #[arg(long)]
    pub manifest: bool,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `ingest`.
#[derive(Debug, Args)]
pub struct IngestArgs {
    /// Raw text to distill (reads stdin when omitted).
    #[arg(allow_hyphen_values = true)]
    pub text: Option<String>,

    /// Optional provenance source label.
    #[arg(long, default_value = "cli:ingest")]
    pub source: String,

    /// Optional session date anchor (e.g. `2026-12-31`).
    #[arg(long)]
    pub session_date: Option<String>,

    /// Optional category override for deterministic fallback extraction.
    #[arg(long)]
    pub category: Option<String>,

    /// Evaluate extraction and write-gate without writing to SQLite.
    #[arg(long)]
    pub dry_run: bool,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `import`.
#[derive(Debug, Args)]
pub struct ImportArgs {
    /// Markdown file or directory to import idempotently.
    pub path: PathBuf,

    /// Preview extracted sections and write-gate decisions without mutating SQLite.
    #[arg(long)]
    pub dry_run: bool,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `hook`.
#[derive(Debug, Args)]
pub struct HookArgs {
    /// Lifecycle hook event to run.
    #[command(subcommand)]
    pub event: HookEvent,
}

/// Lifecycle hook subcommands.
#[derive(Debug, Subcommand)]
pub enum HookEvent {
    /// Emit a compact token-budgeted cross-Space profile + standing lessons block.
    SessionStart {
        /// Optional active project Space (derived from stdin `cwd` if omitted).
        #[arg(long)]
        active_space: Option<String>,
        /// Approximate token budget (`chars / 4`).
        #[arg(long, default_value_t = 600)]
        max_tokens: usize,
        /// Output format (`text`, `json`, `claude`).
        #[arg(long, value_enum, default_value_t = HookFormat::Text)]
        format: HookFormat,
    },
    /// Fast intent-gated cross-Space recall on user prompts (`< 2ms` skip on trivial inputs).
    UserPrompt {
        /// Prompt text (reads stdin JSON/text when omitted).
        #[arg(long)]
        query: Option<String>,
        /// Optional active project Space (derived from stdin `cwd` if omitted).
        #[arg(long)]
        active_space: Option<String>,
        /// Maximum hits to inject.
        #[arg(long, default_value_t = 5)]
        limit: usize,
        /// Output format (`text`, `json`, `claude`).
        #[arg(long, value_enum, default_value_t = HookFormat::Text)]
        format: HookFormat,
    },
    /// Distill durable decisions, preferences, and traits at session end / pre-compact.
    SessionEnd {
        /// Transcript or summary text (reads stdin JSON/text when omitted).
        #[arg(long)]
        text: Option<String>,
        /// Output format (`text`, `json`, `claude`).
        #[arg(long, value_enum, default_value_t = HookFormat::Text)]
        format: HookFormat,
    },
}

/// Arguments for `consolidate`.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct ConsolidateArgs {
    /// Target Space (defaults to the active write/default Space).
    #[arg(long = "target-space")]
    pub target_space: Option<String>,

    /// Consolidate every visible Space instead of only the active write Space.
    #[arg(long)]
    pub all_spaces: bool,

    /// Preview consolidation results without writing `episode_cards` / `living_rollups` to SQLite.
    #[arg(long)]
    pub dry_run: bool,

    /// Inspect currently persisted L1 episode cards & L2 living rollups without running a new pass.
    #[arg(long)]
    pub list_only: bool,

    /// Include full rendered L2 rollup bodies in the output.
    #[arg(long)]
    pub show_rollups: bool,

    /// Emit machine-readable JSON.
    #[arg(long)]
    pub json: bool,
}

/// Arguments for `setup`.
#[derive(Debug, Args)]
pub struct SetupArgs {
    /// Client target to render configuration for.
    #[arg(value_enum)]
    pub client: SetupClient,

    /// Binary name or absolute path placed in the generated snippet.
    #[arg(long, default_value = "opensecond-memory")]
    pub binary: String,

    /// Emit an `npx -y @opensecond/memory` command instead of a local binary path.
    #[arg(long, conflicts_with = "http")]
    pub npx: bool,

    /// Emit Streamable HTTP config targeting this URL instead of stdio.
    #[arg(long)]
    pub http: Option<String>,

    /// Include lifecycle hooks configuration where supported (e.g. Claude Code).
    #[arg(long)]
    pub hooks: bool,
}

/// Arguments for `backfill-embeddings`.
#[derive(Debug, Args)]
pub struct BackfillEmbeddingsArgs {
    /// Maximum number of unembedded active facts to process in this run.
    #[arg(long, default_value_t = 500)]
    pub limit: usize,

    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

/// What an app needs to open the same memory in the same way as this process.
fn connect_options(cli: &Cli) -> SetupOptions {
    SetupOptions {
        binary: "opensecond-memory".to_owned(),
        // Apps start the program in folders of their own, where a relative path leads elsewhere.
        db: cli.db.as_ref().map(|p| {
            std::path::absolute(p)
                .unwrap_or_else(|_| p.clone())
                .display()
                .to_string()
        }),
        spaces: cli.spaces.clone(),
        read_spaces: cli.read_spaces.clone(),
        write_space: cli.write_space.clone(),
        readonly: cli.readonly,
        embed_url: cli.embed_url.clone(),
        embed_model: Some(cli.embed_model.clone()),
        rerank_url: cli.rerank_url.clone(),
        rerank_model: cli.rerank_model.clone(),
        memory_model_url: cli.memory_model_url.clone(),
        memory_model: Some(cli.memory_model.clone()),
        extract_url: cli.extract_url.clone(),
        extract_model: Some(cli.extract_model.clone()),
        pipeline: cli.pipeline.map(|p| p.as_str().to_owned()),
        ..SetupOptions::default()
    }
}

/// Executes the parsed CLI command.
///
/// # Errors
///
/// Returns [`MemoryError`] on policy violation, invalid inputs, storage failure, or transport error.
#[allow(clippy::too_many_lines)]
pub async fn run_cli(cli: Cli) -> Result<(), MemoryError> {
    let connect = connect_options(&cli);
    if let Commands::Setup(args) = cli.command {
        let out = render_setup(
            args.client,
            &SetupOptions {
                binary: args.binary,
                npx: args.npx,
                http_url: args.http,
                http_auth: HttpAuth::Bearer,
                hooks: args.hooks,
                ..connect
            },
        );
        println!("{}", out.snippet);
        eprintln!("{}", out.hint);
        return Ok(());
    }
    if matches!(cli.command, Commands::Schema) {
        println!("{}", include_str!("../docs/openapi.json"));
        return Ok(());
    }
    if matches!(cli.command, Commands::Doctor) {
        let resolved_db = cli.db.clone().unwrap_or_else(default_db_path);
        let caps = opensecond_memory_sdk::DeploymentCapabilities::lite(env!("CARGO_PKG_VERSION"));
        let report = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "db_path": resolved_db.display().to_string(),
            "db_exists": resolved_db.exists(),
            "capabilities": caps,
            "exit_codes": { "0": "ok", "1": "runtime_or_storage_error", "2": "cli_usage_error" }
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
        return Ok(());
    }

    let db_path = cli.db.unwrap_or_else(default_db_path);
    let policy = AccessPolicy::from_extended_flags(
        &cli.spaces,
        &cli.read_spaces,
        cli.write_space.as_deref(),
        cli.readonly,
    )?;
    let embed_cfg = cli
        .embed_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .map(|url| EmbedConfig {
            url,
            model: cli.embed_model,
            api_key: std::env::var("OPENSECOND_MEMORY_EMBED_API_KEY").ok(),
        });
    let rerank_cfg = cli
        .rerank_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .map(|url| {
            let mut cfg = RerankConfig::new(url, cli.rerank_model);
            cfg.api_key = std::env::var("OPENSECOND_MEMORY_RERANK_API_KEY").ok();
            cfg
        });
    let extract_cfg = cli
        .extract_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .map(|url| {
            let mut cfg = ExtractorConfig::new(url, cli.extract_model);
            cfg.api_key = std::env::var("OPENSECOND_MEMORY_EXTRACT_API_KEY").ok();
            cfg
        });
    let memory_model_cfg = cli
        .memory_model_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .map(|url| {
            let mut cfg = crate::pipeline::MemoryModelConfig::new(url, cli.memory_model);
            cfg.api_key = std::env::var("OPENSECOND_MEMORY_MODEL_API_KEY").ok();
            cfg
        });
    let preset = cli
        .pipeline
        .unwrap_or(if rerank_cfg.is_some() || memory_model_cfg.is_some() {
            PipelinePreset::Sota
        } else {
            PipelinePreset::Default
        });

    let mut engine = MemoryEngine::open(&db_path, policy, embed_cfg)?;
    if preset == PipelinePreset::Sota {
        let pipeline = if rerank_cfg.is_some() {
            MemoryPipeline::multi_subsystem()
                .with_abstention_gate(Arc::new(ThresholdAbstentionGate::for_cross_encoder()))
        } else {
            MemoryPipeline::multi_subsystem_with_abstention()
        };
        engine = engine.with_pipeline(pipeline);
    }
    if let Some(rcfg) = rerank_cfg {
        engine = engine.with_http_reranker(rcfg)?;
    }
    if let Some(ecfg) = extract_cfg {
        engine = engine.with_http_extractor(ecfg)?;
    }
    if let Some(mcfg) = memory_model_cfg {
        engine = engine.with_memory_model(mcfg)?;
    }
    let now = now_unix_secs();

    match cli.command {
        Commands::Setup(_) | Commands::Doctor | Commands::Schema => unreachable!("handled above"),
        Commands::Off(flags) => {
            engine.set_memory_enabled(false)?;
            if flags.json {
                println!("{}", serde_json::json!({ "enabled": false }));
            } else {
                println!(
                    "Memory is off in every app. Nothing is saved or looked up until you run `opensecond-memory on`."
                );
            }
        }
        Commands::On(flags) => {
            engine.set_memory_enabled(true)?;
            if flags.json {
                println!("{}", serde_json::json!({ "enabled": true }));
            } else {
                println!(
                    "Memory is on. Your apps can save and look up again. In chats that are already open, tell your AI."
                );
            }
        }
        Commands::Mcp => {
            let mut server = McpServer::new(engine);
            serve_stdio(&mut server).await?;
        }
        Commands::Serve(args) => {
            let server = McpServer::new(engine);
            let health = HealthInfo::from_server(&server);
            let security = HttpSecurityConfig {
                allow_origins: args.allow_origins,
                allow_hosts: args.allow_hosts,
            };
            let shared = Arc::new(Mutex::new(server));
            if health.embeddings_enabled && !health.readonly {
                spawn_background_embedding_backfill(Arc::clone(&shared));
            }
            serve_http_with_security(args.listen, shared, args.token, health, security).await?;
        }
        Commands::Ui(args) => {
            let url = format!("http://{}/", args.listen);
            println!("OpenSecond Memory Studio -> {url}");
            if !args.no_open {
                open_in_browser(&url);
            }
            let server = McpServer::new(engine);
            let health = HealthInfo::from_server(&server);
            let security = HttpSecurityConfig {
                allow_origins: args.allow_origins,
                allow_hosts: args.allow_hosts,
            };
            let shared = Arc::new(Mutex::new(server));
            if health.embeddings_enabled && !health.readonly {
                spawn_background_embedding_backfill(Arc::clone(&shared));
            }
            let mut connect = connect;
            if cli.spaces.is_empty() && cli.read_spaces.is_empty() && cli.write_space.is_none() {
                // One shared memory for everything, the same line that the README gives.
                connect.spaces = vec!["personal".to_owned()];
            }
            serve_ui(args.listen, shared, args.token, health, security, connect).await?;
        }
        Commands::BackfillEmbeddings(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let report = engine.backfill_embeddings(None, args.limit).await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "Backfilled {} embedding(s) (failed={}, remaining={}).",
                    report.embedded, report.failed, report.remaining
                );
            }
        }
        Commands::Remember(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let receipt = engine
                .remember(RememberRequest {
                    space: None,
                    subject: args.subject,
                    attribute: args.attribute,
                    value: args.value,
                    title: args.title,
                    category: args.category,
                    authority: Some(args.authority),
                    source: Some(args.source),
                    evidence: args.evidence,
                    tags: args.tags,
                    pinned: args.pinned,
                    valid_from: None,
                    valid_until: None,
                    links: Vec::new(),
                })
                .await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            } else {
                println!(
                    "[{}] {} ({}) slot={} superseded={}",
                    receipt.outcome,
                    receipt.fact.id,
                    receipt.fact.space,
                    receipt.slot_key,
                    receipt.superseded_fact_ids.len()
                );
                if engine.has_embeddings()
                    && receipt.fact.status == crate::types::FactStatus::Active
                    && !receipt.embedded
                {
                    eprintln!(
                        "warning: saved without an embedding vector (check that the embedding server is running and configured with -ub >= 2048)"
                    );
                }
            }
        }
        Commands::Recall(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let resp = engine
                .recall(RecallRequest {
                    space: None,
                    spaces: args.spaces,
                    active_space: args.active_space,
                    query: args.query,
                    limit: Some(args.limit),
                    include_superseded: args.include_superseded,
                    reinforce: Some(!args.no_reinforce),
                    graph_hops: Some(args.hops),
                })
                .await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
            } else if resp.abstained {
                println!(
                    "Abstained ({}).",
                    resp.abstained_reason
                        .as_deref()
                        .unwrap_or("insufficient evidence")
                );
            } else if resp.hits.is_empty() {
                println!("No matches in space '{}'.", resp.space);
            } else {
                for hit in &resp.hits {
                    let r_pct = hit
                        .retrievability
                        .map_or_else(|| "-".to_owned(), |r| format!("{:.0}%", r * 100.0));
                    println!(
                        "{:.3}  [{} | {}] (R={r_pct}, graph={:.2}) {} — {}",
                        hit.score,
                        hit.fact.space,
                        hit.fact.id,
                        hit.graph_activation,
                        hit.fact.title,
                        hit.fact.value
                    );
                }
            }
        }
        Commands::Profile(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let view = engine.profile_at(None, args.max_tokens, !args.no_lessons, true, now)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&view)?);
            } else {
                println!("{}", view.markdown);
            }
        }
        Commands::Spaces(flags) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let spaces = engine.list_spaces_at(now)?;
            if flags.json {
                println!("{}", serde_json::to_string_pretty(&spaces)?);
            } else {
                for sp in spaces {
                    println!(
                        "{}  facts={} concepts={} lessons={} conflicts={} due={}",
                        sp.space,
                        sp.active_facts,
                        sp.concepts,
                        sp.active_lessons,
                        sp.open_conflicts,
                        sp.due_items
                    );
                }
            }
        }
        Commands::Graph(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            match args.action.unwrap_or(GraphAction::Inspect {
                concept: None,
                hops: 2,
                json: false,
            }) {
                GraphAction::Inspect {
                    concept,
                    hops,
                    json,
                } => {
                    let view = engine.graph_inspect_at(None, concept.as_deref(), hops, now)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&view)?);
                    } else {
                        println!(
                            "Space '{}' — {} node(s), {} edge(s), cycle={}",
                            view.space,
                            view.nodes.len(),
                            view.edges.len(),
                            view.has_prerequisite_cycle
                        );
                        for edge in &view.edges {
                            println!(
                                "  {} --[{}:{:.2}]--> {}",
                                edge.from_concept_id, edge.kind, edge.weight, edge.to_concept_id
                            );
                        }
                    }
                }
                GraphAction::Link {
                    from,
                    to,
                    kind,
                    weight,
                    rationale,
                    json,
                } => {
                    let edge = engine.graph_link_at(
                        GraphLinkRequest {
                            space: None,
                            from,
                            to,
                            kind,
                            weight: Some(weight),
                            rationale,
                            from_title: None,
                            to_title: None,
                        },
                        now,
                    )?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&edge)?);
                    } else {
                        println!(
                            "Linked {} --[{}:{:.2}]--> {} ({})",
                            edge.from_concept_id,
                            edge.kind,
                            edge.weight,
                            edge.to_concept_id,
                            edge.space
                        );
                    }
                }
                GraphAction::Unlink {
                    from,
                    to,
                    kind,
                    json,
                } => {
                    let removed = engine.graph_unlink(None, &from, &to, &kind)?;
                    if json {
                        println!("{}", serde_json::json!({ "removed": removed }));
                    } else {
                        println!("Removed: {removed}");
                    }
                }
            }
        }
        Commands::Lessons(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            match args.action.unwrap_or(LessonsAction::List {
                status: "active".to_owned(),
                json: false,
            }) {
                LessonsAction::List { status, json } => {
                    let lessons = engine.lesson_list(None, Some(&status))?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&lessons)?);
                    } else if lessons.is_empty() {
                        println!("No lessons matching '{status}'.");
                    } else {
                        for l in lessons {
                            println!("#{} [{}] {}", l.lesson_id, l.status, l.rule);
                        }
                    }
                }
                LessonsAction::Log {
                    rule,
                    said,
                    wrong,
                    standing,
                    trigger,
                    env_tags,
                    steps,
                    anti_patterns,
                    source_fact_id,
                    json,
                } => {
                    let rec = engine.lesson_log_at(
                        LogLessonRequest {
                            space: None,
                            rule,
                            said,
                            wrong,
                            source: Some("cli".to_owned()),
                            standing,
                            trigger_signature: trigger,
                            environment_tags: env_tags,
                            verified_steps: steps,
                            anti_patterns,
                            source_fact_id,
                        },
                        now,
                    )?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&rec)?);
                    } else {
                        println!(
                            "Logged lesson #{} [{} v{}]: {}",
                            rec.lesson_id, rec.status, rec.version, rec.rule
                        );
                    }
                }
                LessonsAction::Promote { id, rule, json } => {
                    let rec = engine.lesson_promote_at(None, id, rule.as_deref(), now)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&rec)?);
                    } else {
                        println!(
                            "Promoted lesson #{} to standing (v{}): {}",
                            rec.lesson_id, rec.version, rec.rule
                        );
                    }
                }
                LessonsAction::Drop { id, json } => {
                    let rec = engine.lesson_drop_at(None, id, now)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&rec)?);
                    } else {
                        println!("Dropped lesson #{}", rec.lesson_id);
                    }
                }
                LessonsAction::Feedback {
                    id,
                    outcome,
                    note,
                    json,
                } => {
                    let parsed: PlaybookOutcome =
                        outcome.parse().map_err(MemoryError::InvalidInput)?;
                    let rec = engine.lesson_feedback_at(None, id, parsed, note.as_deref(), now)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&rec)?);
                    } else {
                        println!(
                            "Recorded {} on playbook #{} [{}] (ok={}, fail={})",
                            parsed, rec.lesson_id, rec.status, rec.success_count, rec.failure_count
                        );
                    }
                }
                LessonsAction::Match {
                    query,
                    env_tags,
                    limit,
                    json,
                } => {
                    let matches = engine.match_playbooks(
                        None,
                        &["*".to_owned()],
                        &query,
                        &env_tags,
                        limit,
                    )?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&matches)?);
                    } else if matches.is_empty() {
                        println!("No matching playbooks.");
                    } else {
                        for m in matches {
                            println!(
                                "#{} [{} | score={:.3} | rel={:.2} | ok={} fail={}] {}",
                                m.lesson.lesson_id,
                                m.lesson.status,
                                m.score,
                                m.reliability,
                                m.lesson.success_count,
                                m.lesson.failure_count,
                                m.lesson.rule
                            );
                        }
                    }
                }
                LessonsAction::Forget { id, json } => {
                    let rec = engine.lesson_forget_at(None, id, now)?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&rec)?);
                    } else {
                        println!("Forgotten and scrubbed lesson #{}", rec.lesson_id);
                    }
                }
            }
        }
        Commands::Feedback(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let outcome: FeedbackOutcome =
                args.outcome.parse().map_err(MemoryError::InvalidInput)?;
            let receipt = engine.record_feedback_at(
                FeedbackRequest {
                    space: None,
                    fact_ids: args.fact_ids,
                    outcome,
                    reason: args.reason,
                    replacement_value: args.replacement,
                    query: args.query,
                },
                now,
            )?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            } else {
                println!(
                    "Recorded {} feedback on {} fact(s) (missing={}; hit_rate={:.1}%, utility={:.1}%)",
                    receipt.outcome,
                    receipt.applied.len(),
                    receipt.missing_fact_ids.len(),
                    receipt.utility.hit_rate * 100.0,
                    receipt.utility.utility_ratio * 100.0,
                );
            }
        }
        Commands::Stats(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            if args.manifest {
                let manifest = engine.pipeline_manifest();
                let utility = engine.utility_stats(None)?;
                if args.json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "default_space": engine.policy().default_space(),
                            "write_space": engine.policy().write_space(),
                            "multi_space_read": engine.policy().is_multi_space_read(),
                            "embeddings_enabled": engine.has_embeddings(),
                            "reranker_enabled": engine.has_http_reranker(),
                            "extractor_enabled": engine.has_http_extractor(),
                            "utility": utility,
                            "manifest": manifest,
                        }))?
                    );
                } else {
                    println!(
                        "MemoryPipeline (write_space={}, multi_space_read={}, embed={}, rerank={}, extract={})",
                        engine.policy().write_space(),
                        engine.policy().is_multi_space_read(),
                        engine.has_embeddings(),
                        engine.has_http_reranker(),
                        engine.has_http_extractor(),
                    );
                    println!(
                        "  ingest: {}",
                        manifest
                            .ingest_stages
                            .iter()
                            .map(|s| format!("{}[{:?}]", s.id, s.mode))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    println!(
                        "  primary: {}",
                        manifest
                            .primary_retrievers
                            .iter()
                            .map(|s| format!("{}[{:?}]", s.id, s.mode))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    println!(
                        "  expansion: {}",
                        manifest
                            .expansion_retrievers
                            .iter()
                            .map(|s| format!("{}[{:?}]", s.id, s.mode))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    println!(
                        "  fusion={}  reranker={}  abstention={}",
                        manifest.fusion.id, manifest.reranker.id, manifest.abstention_gate.id
                    );
                    println!(
                        "  utility: total={} helpful={} unused={} wrong={} outdated={} hit_rate={:.1}% utility_ratio={:.1}%",
                        utility.total_feedback,
                        utility.helpful_count,
                        utility.unused_count,
                        utility.wrong_count,
                        utility.outdated_count,
                        utility.hit_rate * 100.0,
                        utility.utility_ratio * 100.0,
                    );
                }
            } else if let Some(item_id) = args.review {
                let rec = engine.review_item_at(None, &item_id, &args.outcome, None, now)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&rec)?);
                } else {
                    println!(
                        "Reviewed '{}' as {} (stability={:.2}d, next={:.2}d)",
                        rec.item.item_id,
                        rec.outcome,
                        rec.item.stability_days.unwrap_or(0.0),
                        rec.next_interval_days
                    );
                }
            } else if args.history {
                let history = engine.revision_history(None, None, 50)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&history)?);
                } else {
                    for h in history {
                        println!(
                            "{} [{}] {} slot={} {}",
                            h.receipt_id,
                            h.outcome,
                            h.fact_id.as_deref().unwrap_or("-"),
                            h.slot_key,
                            h.reason
                        );
                    }
                }
            } else if args.conflicts {
                let conflicts = engine.open_conflicts(None)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&conflicts)?);
                } else if conflicts.is_empty() {
                    println!("No open conflicts.");
                } else {
                    for c in conflicts {
                        println!(
                            "{} slot={} contenders={}",
                            c.conflict_id,
                            c.slot_key,
                            c.contenders.len()
                        );
                    }
                }
            } else {
                let stats = engine.stats_at(None, now)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&stats)?);
                } else {
                    println!(
                        "Space '{}'\n  facts: active={} superseded={} contested={} retracted={} held={}\n  graph: concepts={} edges={}\n  lessons: standing={} trial={} dropped={} playbooks={}\n  conflicts: open={}\n  fsrs: new={} solid={} fading={} due={}\n  utility: total={} helpful={} unused={} wrong={} outdated={} hit_rate={:.1}% utility_ratio={:.1}%",
                        stats.space,
                        stats.active_facts,
                        stats.superseded_facts,
                        stats.contested_facts,
                        stats.retracted_facts,
                        stats.held_facts,
                        stats.concepts,
                        stats.edges,
                        stats.standing_lessons,
                        stats.trial_lessons,
                        stats.dropped_lessons,
                        stats.active_playbooks,
                        stats.open_conflicts,
                        stats.health_new,
                        stats.health_solid,
                        stats.health_fading,
                        stats.health_due,
                        stats.utility.total_feedback,
                        stats.utility.helpful_count,
                        stats.utility.unused_count,
                        stats.utility.wrong_count,
                        stats.utility.outdated_count,
                        stats.utility.hit_rate * 100.0,
                        stats.utility.utility_ratio * 100.0,
                    );
                }
            }
        }
        Commands::Ingest(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let text = match args.text {
                Some(t) => t,
                None => read_stdin_to_string()?,
            };
            let extractor = engine.http_extractor().cloned();
            let receipt = engine
                .ingest_text(
                    IngestRequest {
                        space: None,
                        text,
                        source: Some(args.source),
                        session_date: args.session_date,
                        category: args.category,
                        authority: None,
                        dry_run: args.dry_run,
                    },
                    extractor.as_ref(),
                )
                .await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            } else {
                println!(
                    "Ingested into '{}' (extractor={}, dry_run={}): extracted={} stored={} skipped_noop={}",
                    receipt.space,
                    receipt.used_extractor,
                    receipt.dry_run,
                    receipt.extracted,
                    receipt.stored,
                    receipt.skipped_noop
                );
            }
        }
        Commands::Import(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            let receipt = engine
                .import_markdown_path(&args.path, None, args.dry_run)
                .await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&receipt)?);
            } else {
                println!(
                    "Imported into '{}' (dry_run={}): files={} skipped_files={} sections={} stored={} skipped_noop={}",
                    receipt.space,
                    receipt.dry_run,
                    receipt.files_scanned,
                    receipt.files_skipped,
                    receipt.sections_found,
                    receipt.stored,
                    receipt.skipped_noop
                );
            }
        }
        Commands::Hook(args) => {
            if !engine.is_memory_enabled()? {
                return Ok(());
            }
            match args.event {
                HookEvent::SessionStart {
                    active_space,
                    max_tokens,
                    format,
                } => {
                    let payload = read_optional_hook_stdin();
                    let active = active_space
                        .or_else(|| payload.cwd.as_deref().and_then(derive_project_space));
                    let res = run_session_start(&engine, active.as_deref(), max_tokens)?;
                    let rendered = format_hook_output(&res, format);
                    if !rendered.is_empty() {
                        println!("{rendered}");
                    }
                }
                HookEvent::UserPrompt {
                    query,
                    active_space,
                    limit,
                    format,
                } => {
                    let payload = if query.is_some() {
                        HookStdinPayload::default()
                    } else {
                        read_optional_hook_stdin()
                    };
                    let prompt = query
                        .or(payload.prompt)
                        .or(payload.text)
                        .unwrap_or_default();
                    let active = active_space
                        .or_else(|| payload.cwd.as_deref().and_then(derive_project_space));
                    let res =
                        run_user_prompt(&mut engine, &prompt, active.as_deref(), limit).await?;
                    let rendered = format_hook_output(&res, format);
                    if !rendered.is_empty() {
                        println!("{rendered}");
                    }
                }
                HookEvent::SessionEnd { text, format } => {
                    let payload = if text.is_some() {
                        HookStdinPayload::default()
                    } else {
                        read_optional_hook_stdin()
                    };
                    let body = text
                        .or(payload.text)
                        .or_else(|| {
                            payload
                                .transcript_path
                                .as_deref()
                                .and_then(|p| std::fs::read_to_string(p).ok())
                        })
                        .unwrap_or_default();
                    let extractor = engine.http_extractor().cloned();
                    let res = run_session_end(&mut engine, extractor.as_ref(), &body, None).await?;
                    let rendered = format_hook_output(&res, format);
                    if !rendered.is_empty() {
                        println!("{rendered}");
                    }
                }
            }
        }
        Commands::Consolidate(args) => {
            if !engine.is_memory_enabled()? {
                return Err(MemoryError::MemoryOff);
            }
            if args.list_only {
                let space_arg = if args.all_spaces {
                    Some("*")
                } else {
                    args.target_space.as_deref()
                };
                let view = engine.list_rollups(space_arg, None)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&view)?);
                } else {
                    println!(
                        "Rollups ({}): {} episode cards, {} living rollups",
                        view.space,
                        view.episode_cards.len(),
                        view.living_rollups.len()
                    );
                    for r in &view.living_rollups {
                        println!(
                            "- [{}] {} ({} items, v{})",
                            r.kind, r.title, r.item_count, r.version
                        );
                        if args.show_rollups {
                            for line in r.body_md.lines() {
                                println!("    {line}");
                            }
                        }
                    }
                }
            } else {
                let target_spaces: Vec<Option<String>> = if args.all_spaces {
                    engine.visible_spaces()?.into_iter().map(Some).collect()
                } else {
                    vec![args.target_space.clone()]
                };
                let mut reports = Vec::with_capacity(target_spaces.len());
                for sp in target_spaces {
                    reports.push(
                        engine
                            .consolidate_space_async(sp.as_deref(), args.dry_run, args.show_rollups)
                            .await?,
                    );
                }
                if args.json {
                    if reports.len() == 1 {
                        println!("{}", serde_json::to_string_pretty(&reports[0])?);
                    } else {
                        println!("{}", serde_json::to_string_pretty(&reports)?);
                    }
                } else {
                    for rep in &reports {
                        let mode = if rep.dry_run { " [dry-run]" } else { "" };
                        println!(
                            "Consolidated space '{}' ({}){mode}: {} facts -> {} episode cards, {} living rollups",
                            rep.space,
                            rep.backend,
                            rep.facts_scanned,
                            rep.episode_cards,
                            rep.living_rollups
                        );
                        for (k, v) in &rep.rollup_counts {
                            println!("  - {k}: {v}");
                        }
                        if args.show_rollups {
                            for r in &rep.rollups {
                                println!("  ### {} ({} items)", r.title, r.item_count);
                                for line in r.body_md.lines() {
                                    println!("    {line}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

fn read_stdin_to_string() -> Result<String, MemoryError> {
    let mut buf = String::new();
    std::io::stdin().read_to_string(&mut buf)?;
    Ok(buf)
}

fn read_optional_hook_stdin() -> HookStdinPayload {
    if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        return HookStdinPayload::default();
    }
    let mut buf = String::new();
    if std::io::stdin().read_to_string(&mut buf).is_err() {
        return HookStdinPayload::default();
    }
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        return HookStdinPayload::default();
    }
    serde_json::from_str::<HookStdinPayload>(trimmed).unwrap_or_else(|_| HookStdinPayload {
        prompt: Some(trimmed.to_owned()),
        text: Some(trimmed.to_owned()),
        ..HookStdinPayload::default()
    })
}

/// Non-blocking startup backfill that embeds up to 500 pre-existing active facts saved before
/// `--embed-url` was connected. Releases the server lock around every HTTP request and aborts
/// cleanly if the embedding endpoint is unreachable.
fn spawn_background_embedding_backfill(server: Arc<Mutex<McpServer>>) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let (client, pending) = {
            let guard = server.lock().await;
            let engine = guard.engine();
            if !matches!(engine.is_memory_enabled(), Ok(true)) {
                return;
            }
            let Some(client) = engine.embed_client().cloned() else {
                return;
            };
            let Ok((items, _)) = engine.list_facts_missing_embeddings(None, 500) else {
                return;
            };
            (client, items)
        };
        if pending.is_empty() {
            return;
        }
        let mut backfilled = 0_usize;
        let mut consecutive_unreachable = 0_usize;
        for item in pending {
            match client.embed(&item.text).await {
                Ok(vec) => {
                    consecutive_unreachable = 0;
                    let guard = server.lock().await;
                    if guard
                        .engine()
                        .save_fact_embedding(
                            &item.fact_id,
                            &item.space,
                            client.model(),
                            &vec,
                            now_unix_secs(),
                        )
                        .is_ok()
                    {
                        backfilled += 1;
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        "background embedding backfill failed for {}: {err}",
                        item.fact_id
                    );
                    if is_embedding_http_rejection(&err) {
                        // Server is reachable and only rejected this input (e.g. oversized text);
                        // skip it so older facts behind it are never blocked.
                        consecutive_unreachable = 0;
                    } else {
                        consecutive_unreachable += 1;
                        if consecutive_unreachable >= 3 {
                            break;
                        }
                    }
                }
            }
        }
        if backfilled > 0 {
            tracing::info!("background embedding backfill completed for {backfilled} fact(s)");
        }
    });
}

fn is_embedding_http_rejection(err: &MemoryError) -> bool {
    err.to_string()
        .contains("embedding endpoint returned HTTP ")
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::{Cli, is_embedding_http_rejection};
    use crate::error::MemoryError;

    #[test]
    fn cli_command_tree_has_no_conflicting_flags() {
        Cli::command().debug_assert();
    }

    #[test]
    fn embedding_http_rejection_distinguishes_per_item_errors_from_unreachable() {
        let http_500 = MemoryError::Embedding(
            "embedding endpoint returned HTTP 500 Internal Server Error".to_owned(),
        );
        let conn_refused =
            MemoryError::Embedding("error sending request: connection refused".to_owned());
        assert!(is_embedding_http_rejection(&http_500));
        assert!(!is_embedding_http_rejection(&conn_refused));
    }
}
