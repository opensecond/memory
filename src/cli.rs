//! Command-line interface definitions and execution handlers for `opensecond-memory`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand};
use tokio::sync::Mutex;

use crate::embed::EmbedConfig;
use crate::error::MemoryError;
use crate::mcp::McpServer;
use crate::schema::default_db_path;
use crate::setup::{SetupClient, SetupOptions, render_setup};
use crate::space::AccessPolicy;
use crate::store::{MemoryEngine, now_unix_secs};
use crate::transport::http::{HealthInfo, serve_http};
use crate::transport::stdio::serve_stdio;
use crate::types::{
    AuthorityTier, GraphLinkRequest, LogLessonRequest, RecallRequest, RememberRequest,
};

/// Standalone local-first AI agent memory & MCP server built on `opensecond/cognition`.
#[derive(Debug, Parser)]
#[command(
    name = "opensecond-memory",
    version,
    about = "Local-first AI agent memory & MCP server with belief revision, concept graphs, FSRS-5 forgetting, and Space isolation."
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

    /// Command to execute.
    #[command(subcommand)]
    pub command: Commands,
}

/// Top-level CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Run the MCP server over newline-delimited stdio JSON-RPC 2.0.
    Mcp,

    /// Run the Streamable HTTP MCP server exposing `/mcp` and `/health`.
    Serve(ServeArgs),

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

    /// Manage trial and standing lessons/corrections.
    Lessons(LessonsArgs),

    /// Inspect health stats, revision history, conflicts, or record an FSRS-5 review.
    Stats(StatsArgs),

    /// Print a ready-to-paste MCP configuration snippet for a coding client.
    Setup(SetupArgs),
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
}

/// Arguments for `stats`.
#[derive(Debug, Args)]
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

    /// Emit JSON output.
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
}

/// Executes the parsed CLI command.
///
/// # Errors
///
/// Returns [`MemoryError`] on policy violation, invalid inputs, storage failure, or transport error.
#[allow(clippy::too_many_lines)]
pub async fn run_cli(cli: Cli) -> Result<(), MemoryError> {
    if let Commands::Setup(args) = cli.command {
        let out = render_setup(
            args.client,
            &SetupOptions {
                binary: args.binary,
                npx: args.npx,
                db: cli.db.map(|p| p.display().to_string()),
                spaces: cli.spaces,
                readonly: cli.readonly,
                embed_url: cli.embed_url,
                http_url: args.http,
            },
        );
        println!("{}", out.snippet);
        eprintln!("{}", out.hint);
        return Ok(());
    }

    let db_path = cli.db.unwrap_or_else(default_db_path);
    let policy = AccessPolicy::from_flags(&cli.spaces, cli.readonly)?;
    let embed_cfg = cli
        .embed_url
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .map(|url| EmbedConfig {
            url,
            model: cli.embed_model,
            api_key: std::env::var("OPENSECOND_MEMORY_EMBED_API_KEY").ok(),
        });

    let mut engine = MemoryEngine::open(&db_path, policy, embed_cfg)?;
    let now = now_unix_secs();

    match cli.command {
        Commands::Setup(_) => unreachable!("handled above"),
        Commands::Mcp => {
            let mut server = McpServer::new(engine);
            serve_stdio(&mut server).await?;
        }
        Commands::Serve(args) => {
            let server = McpServer::new(engine);
            let health = HealthInfo::from_server(&server);
            serve_http(
                args.listen,
                Arc::new(Mutex::new(server)),
                args.token,
                health,
            )
            .await?;
        }
        Commands::Remember(args) => {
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
            }
        }
        Commands::Recall(args) => {
            let resp = engine
                .recall(RecallRequest {
                    space: None,
                    query: args.query,
                    limit: Some(args.limit),
                    include_superseded: args.include_superseded,
                    reinforce: Some(!args.no_reinforce),
                    graph_hops: Some(args.hops),
                })
                .await?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
            } else if resp.hits.is_empty() {
                println!("No matches in space '{}'.", resp.space);
            } else {
                for hit in &resp.hits {
                    let r_pct = hit
                        .retrievability
                        .map_or_else(|| "-".to_owned(), |r| format!("{:.0}%", r * 100.0));
                    println!(
                        "{:.3}  [{}] (R={r_pct}, graph={:.2}) {} — {}",
                        hit.score,
                        hit.fact.id,
                        hit.graph_activation,
                        hit.fact.title,
                        hit.fact.value
                    );
                }
            }
        }
        Commands::Profile(args) => {
            let view = engine.profile_at(None, args.max_tokens, !args.no_lessons, true, now)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&view)?);
            } else {
                println!("{}", view.markdown);
            }
        }
        Commands::Spaces(flags) => {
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
        Commands::Graph(args) => match args.action.unwrap_or(GraphAction::Inspect {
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
        },
        Commands::Lessons(args) => match args.action.unwrap_or(LessonsAction::List {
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
                    },
                    now,
                )?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&rec)?);
                } else {
                    println!(
                        "Logged lesson #{} [{}]: {}",
                        rec.lesson_id, rec.status, rec.rule
                    );
                }
            }
            LessonsAction::Promote { id, rule, json } => {
                let rec = engine.lesson_promote_at(None, id, rule.as_deref(), now)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&rec)?);
                } else {
                    println!(
                        "Promoted lesson #{} to standing: {}",
                        rec.lesson_id, rec.rule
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
        },
        Commands::Stats(args) => {
            if let Some(item_id) = args.review {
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
                        "Space '{}'\n  facts: active={} superseded={} contested={} retracted={} held={}\n  graph: concepts={} edges={}\n  lessons: standing={} trial={} dropped={}\n  conflicts: open={}\n  fsrs: new={} solid={} fading={} due={}",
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
                        stats.open_conflicts,
                        stats.health_new,
                        stats.health_solid,
                        stats.health_fading,
                        stats.health_due,
                    );
                }
            }
        }
    }

    Ok(())
}
