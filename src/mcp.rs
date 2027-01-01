//! Transport-agnostic JSON-RPC 2.0 Model Context Protocol (MCP) server.
//!
//! Exposes seven tools (`memory_profile`, `memory_remember`, `memory_recall`, `memory_forget`,
//! `memory_graph`, `memory_lesson`, `memory_spaces`) and two resource templates
//! (`memory://profile/{space}`, `memory://lessons/{space}`).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::{MemoryEngine, now_unix_secs};
use crate::types::{
    AuthorityTier, FeedbackOutcome, FeedbackRequest, ForgetRequest, GraphLinkRequest,
    GraphUpsertConceptRequest, IngestRequest, LessonStatus, LogLessonRequest, PlaybookOutcome,
    RecallRequest, RememberLinkInput, RememberRequest,
};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";

/// MCP `initialize` instructions sent when memory is switched on and writable.
pub const MCP_INSTRUCTIONS_ACTIVE: &str = "\
OpenSecond Memory is the user's own long-term memory. All the AI apps they use share it, so what you save here is known in every app and every project.

Save: when the user tells you something that will still matter next time (a decision, a preference, a fact about their work, a correction), call memory_remember in the same turn. Give `subject` and `attribute`, so that a later change replaces it, and `authority: \"owner\"` for what the user said. Mark your own conclusions `authority: \"assistant\"`. If a fact belongs to one project, start the `subject` with that project's name (\"shop-app billing\"), because other projects share this memory.

Look up: before you answer a question about the user, their work, people, projects or past decisions, call memory_recall.

If your app also keeps notes of its own, save here too: those notes don't reach the user's other apps. Never save passwords, keys or tokens.";

/// MCP `initialize` instructions sent when memory is switched on in `--readonly` mode.
pub const MCP_INSTRUCTIONS_READONLY: &str = "\
OpenSecond Memory is the user's own long-term memory. All the AI apps they use share it, so what you save here is known in every app and every project.

Look up: before you answer a question about the user, their work, people, projects or past decisions, call memory_recall.";

/// MCP `initialize` instructions sent when the user has switched their memory off.
pub const MCP_INSTRUCTIONS_OFF: &str = "\
OpenSecond Memory is the user's own long-term memory, and they have switched it off. Until they switch it on again, nothing is saved and nothing is looked up, in any app. Don't bring it up, and don't call its tools on your own. Only when they ask you to remember something, or to look something up in their memory, call the tool: they may have switched it on since, and the answer tells you. They switch it on with `opensecond-memory on`. Only the user does that, never you.";

/// Normal (non-error) answer returned by every MCP tool and resource while memory is switched off.
pub const MEMORY_OFF_TOOL_TEXT: &str = "\
The user has switched their memory off. Nothing was saved and nothing was looked up. Carry on without it, and don't call it again on your own. If they asked you to remember something, say that their memory is off and that they can switch it on with `opensecond-memory on`. Only the user does that, never you. If they ask you again later, call it again: they may have switched it on since.";

const KNOWN_TOOLS: &[&str] = &[
    "memory_profile",
    "memory_remember",
    "memory_recall",
    "memory_forget",
    "memory_graph",
    "memory_lesson",
    "memory_spaces",
    "memory_ingest",
    "memory_modules",
    "memory_consolidate",
    "memory_feedback",
];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Outcome of handling a single JSON-RPC 2.0 message.
#[derive(Debug, Clone, PartialEq)]
pub enum McpOutcome {
    /// Emit this JSON-RPC response and keep serving.
    Response(Value),
    /// Notification or blank message: emit nothing.
    NoResponse,
    /// Graceful `shutdown` received; optionally emit a response and terminate stdio loop.
    Shutdown(Option<Value>),
}

/// Stateful MCP server enforcing [`AccessPolicy`](crate::space::AccessPolicy) on every call.
#[derive(Debug)]
pub struct McpServer {
    engine: MemoryEngine,
}

impl McpServer {
    /// Wraps a [`MemoryEngine`] inside the MCP dispatcher.
    pub const fn new(engine: MemoryEngine) -> Self {
        Self { engine }
    }

    /// Borrows the underlying [`MemoryEngine`].
    pub const fn engine(&self) -> &MemoryEngine {
        &self.engine
    }

    /// Mutably borrows the underlying [`MemoryEngine`].
    pub const fn engine_mut(&mut self) -> &mut MemoryEngine {
        &mut self.engine
    }

    /// Handles one raw JSON-RPC 2.0 line.
    pub async fn handle_line(&mut self, line: &str) -> McpOutcome {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return McpOutcome::NoResponse;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                return McpOutcome::Response(jsonrpc_err(
                    &Value::Null,
                    PARSE_ERROR,
                    &format!("invalid JSON: {err}"),
                ));
            }
        };
        self.handle_value(value).await
    }

    /// Handles one parsed JSON-RPC 2.0 object value.
    pub async fn handle_value(&mut self, req: Value) -> McpOutcome {
        let Some(obj) = req.as_object() else {
            return McpOutcome::Response(jsonrpc_err(
                &Value::Null,
                INVALID_REQUEST,
                "JSON-RPC request must be an object",
            ));
        };

        let id = obj.get("id").cloned();
        let is_notification = id.is_none();

        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            let err_id = id.unwrap_or(Value::Null);
            return McpOutcome::Response(jsonrpc_err(
                &err_id,
                INVALID_REQUEST,
                "missing or unsupported jsonrpc version (expected \"2.0\")",
            ));
        }

        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            let err_id = id.unwrap_or(Value::Null);
            return McpOutcome::Response(jsonrpc_err(
                &err_id,
                INVALID_REQUEST,
                "missing string field 'method'",
            ));
        };

        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        if is_notification {
            if method == "shutdown" {
                return McpOutcome::Shutdown(None);
            }
            return McpOutcome::NoResponse;
        }

        let req_id = id.unwrap_or(Value::Null);
        if method == "shutdown" {
            return McpOutcome::Shutdown(Some(jsonrpc_ok(&req_id, &json!({}))));
        }

        McpOutcome::Response(self.dispatch_request(&req_id, method, params).await)
    }

    async fn dispatch_request(&mut self, id: &Value, method: &str, params: Value) -> Value {
        match method {
            "initialize" => match self.engine.is_memory_enabled() {
                Ok(enabled) => {
                    let instructions = if !enabled {
                        MCP_INSTRUCTIONS_OFF
                    } else if self.engine.policy().is_readonly() {
                        MCP_INSTRUCTIONS_READONLY
                    } else {
                        MCP_INSTRUCTIONS_ACTIVE
                    };
                    jsonrpc_ok(id, &handle_initialize(&params, instructions))
                }
                Err(err) => jsonrpc_err(
                    id,
                    INVALID_REQUEST,
                    &format!("failed to read memory switch: {err}"),
                ),
            },
            "ping" => jsonrpc_ok(id, &json!({})),
            "tools/list" => jsonrpc_ok(id, &handle_tools_list()),
            "tools/call" => self.handle_tools_call(id, params).await,
            "resources/list" => self.handle_resources_list(id),
            "resources/templates/list" => jsonrpc_ok(id, &handle_resource_templates_list()),
            "resources/read" => self.handle_resources_read(id, params),
            _ => jsonrpc_err(id, METHOD_NOT_FOUND, &format!("unknown method '{method}'")),
        }
    }

    async fn handle_tools_call(&mut self, id: &Value, params: Value) -> Value {
        #[derive(Deserialize)]
        struct CallParams {
            name: String,
            #[serde(default)]
            arguments: Value,
        }

        let parsed: CallParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(err) => {
                return jsonrpc_err(
                    id,
                    INVALID_PARAMS,
                    &format!("invalid tools/call params: {err}"),
                );
            }
        };

        if !KNOWN_TOOLS.contains(&parsed.name.as_str()) {
            return jsonrpc_err(
                id,
                INVALID_PARAMS,
                &format!("unknown tool '{}'", parsed.name),
            );
        }

        match self.engine.is_memory_enabled() {
            Ok(true) => {}
            Ok(false) => return jsonrpc_ok(id, &tool_ok_text(MEMORY_OFF_TOOL_TEXT)),
            Err(err) => {
                return jsonrpc_err(
                    id,
                    INVALID_REQUEST,
                    &format!("failed to read memory switch: {err}"),
                );
            }
        }

        let args = if parsed.arguments.is_null() {
            json!({})
        } else {
            parsed.arguments
        };

        let result = match parsed.name.as_str() {
            "memory_profile" => self.tool_profile(args),
            "memory_remember" => self.tool_remember(args).await,
            "memory_recall" => self.tool_recall(args).await,
            "memory_forget" => self.tool_forget(args),
            "memory_graph" => self.tool_graph(args),
            "memory_lesson" => self.tool_lesson(args),
            "memory_spaces" => self.tool_spaces(),
            "memory_ingest" => self.tool_ingest(args).await,
            "memory_modules" => self.tool_modules(),
            "memory_consolidate" => self.tool_consolidate(args).await,
            "memory_feedback" => self.tool_feedback(args),
            other => {
                return jsonrpc_err(id, INVALID_PARAMS, &format!("unknown tool '{other}'"));
            }
        };

        let body = match result {
            Ok(payload) => tool_ok(&payload),
            Err(msg) => tool_err(&msg),
        };
        jsonrpc_ok(id, &body)
    }

    fn handle_resources_list(&self, id: &Value) -> Value {
        match self.engine.is_memory_enabled() {
            Ok(true) => {}
            Ok(false) => return jsonrpc_ok(id, &json!({ "resources": [] })),
            Err(err) => {
                return jsonrpc_err(
                    id,
                    INVALID_REQUEST,
                    &format!("failed to read memory switch: {err}"),
                );
            }
        }
        let now = now_unix_secs();
        let spaces = match self.engine.list_spaces_at(now) {
            Ok(s) => s,
            Err(err) => return jsonrpc_err(id, INVALID_REQUEST, &err.to_string()),
        };
        let mut resources = Vec::with_capacity(spaces.len() * 2);
        for sp in spaces {
            resources.push(json!({
                "uri": format!("memory://profile/{}", sp.space),
                "name": format!("Profile ({})", sp.space),
                "description": format!("Synthesized memory profile and active lessons for space '{}'", sp.space),
                "mimeType": "text/markdown",
            }));
            resources.push(json!({
                "uri": format!("memory://lessons/{}", sp.space),
                "name": format!("Lessons ({})", sp.space),
                "description": format!("Active standing and trial lessons for space '{}'", sp.space),
                "mimeType": "text/markdown",
            }));
        }
        jsonrpc_ok(id, &json!({ "resources": resources }))
    }

    #[allow(clippy::too_many_lines)]
    fn handle_resources_read(&self, id: &Value, params: Value) -> Value {
        #[derive(Deserialize)]
        struct ReadParams {
            uri: String,
        }

        let parsed: ReadParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(err) => {
                return jsonrpc_err(
                    id,
                    INVALID_PARAMS,
                    &format!("invalid resources/read params: {err}"),
                );
            }
        };

        match self.engine.is_memory_enabled() {
            Ok(true) => {}
            Ok(false) => {
                return jsonrpc_ok(
                    id,
                    &json!({
                        "contents": [{
                            "uri": parsed.uri,
                            "mimeType": "text/plain",
                            "text": MEMORY_OFF_TOOL_TEXT,
                        }]
                    }),
                );
            }
            Err(err) => {
                return jsonrpc_err(
                    id,
                    INVALID_REQUEST,
                    &format!("failed to read memory switch: {err}"),
                );
            }
        }

        let now = now_unix_secs();
        if let Some(space) = parsed.uri.strip_prefix("memory://profile/") {
            match self.engine.profile_at(Some(space), 1500, true, true, now) {
                Ok(profile) => jsonrpc_ok(
                    id,
                    &json!({
                        "contents": [{
                            "uri": parsed.uri,
                            "mimeType": "text/markdown",
                            "text": profile.markdown,
                        }]
                    }),
                ),
                Err(err) => jsonrpc_err(id, INVALID_PARAMS, &err.to_string()),
            }
        } else if let Some(space) = parsed.uri.strip_prefix("memory://lessons/") {
            match self.engine.lesson_list(Some(space), Some("active")) {
                Ok(lessons) => {
                    let mut lines = vec![format!("# Lessons — {space}")];
                    if lessons.is_empty() {
                        lines.push(String::new());
                        lines.push("No active lessons recorded.".to_owned());
                    } else {
                        let standing: Vec<_> = lessons
                            .iter()
                            .filter(|l| l.status == LessonStatus::Standing)
                            .collect();
                        let trials: Vec<_> = lessons
                            .iter()
                            .filter(|l| l.status == LessonStatus::Trial)
                            .collect();
                        if !standing.is_empty() {
                            lines.push(String::new());
                            lines.push("## Standing".to_owned());
                            for l in standing {
                                lines.push(format!("- [#{}] {}", l.lesson_id, l.rule));
                            }
                        }
                        if !trials.is_empty() {
                            lines.push(String::new());
                            lines.push("## Trial".to_owned());
                            for l in trials {
                                lines.push(format!("- [#{} trial] {}", l.lesson_id, l.rule));
                            }
                        }
                    }
                    jsonrpc_ok(
                        id,
                        &json!({
                            "contents": [{
                                "uri": parsed.uri,
                                "mimeType": "text/markdown",
                                "text": lines.join("\n"),
                            }]
                        }),
                    )
                }
                Err(err) => jsonrpc_err(id, INVALID_PARAMS, &err.to_string()),
            }
        } else {
            jsonrpc_err(
                id,
                INVALID_PARAMS,
                &format!(
                    "unsupported resource URI '{}'; expected memory://profile/{{space}} or memory://lessons/{{space}}",
                    parsed.uri
                ),
            )
        }
    }

    fn tool_profile(&self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize, Default)]
        struct Args {
            space: Option<String>,
            max_tokens: Option<usize>,
            include_lessons: Option<bool>,
            include_decaying: Option<bool>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let profile = self
            .engine
            .profile_at(
                parsed.space.as_deref(),
                parsed.max_tokens.unwrap_or(1500),
                parsed.include_lessons.unwrap_or(true),
                parsed.include_decaying.unwrap_or(true),
                now_unix_secs(),
            )
            .map_err(|e| e.to_string())?;
        serde_json::to_value(profile).map_err(|e| e.to_string())
    }

    async fn tool_remember(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Args {
            space: Option<String>,
            subject: Option<String>,
            attribute: Option<String>,
            value: String,
            title: Option<String>,
            category: Option<String>,
            authority: Option<AuthorityTier>,
            source: Option<String>,
            evidence: Option<String>,
            #[serde(default)]
            tags: Vec<String>,
            #[serde(default)]
            pinned: bool,
            valid_from: Option<i64>,
            valid_until: Option<i64>,
            #[serde(default)]
            links: Vec<RememberLinkInput>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let receipt = self
            .engine
            .remember(RememberRequest {
                space: parsed.space,
                subject: parsed.subject,
                attribute: parsed.attribute,
                value: parsed.value,
                title: parsed.title,
                category: parsed.category,
                authority: Some(parsed.authority.unwrap_or(AuthorityTier::Assistant)),
                source: parsed.source,
                evidence: parsed.evidence,
                tags: parsed.tags,
                pinned: parsed.pinned,
                valid_from: parsed.valid_from,
                valid_until: parsed.valid_until,
                links: parsed.links,
            })
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(receipt).map_err(|e| e.to_string())
    }

    async fn tool_recall(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Args {
            space: Option<String>,
            #[serde(default)]
            spaces: Vec<String>,
            active_space: Option<String>,
            query: String,
            limit: Option<usize>,
            #[serde(default)]
            include_superseded: bool,
            reinforce: Option<bool>,
            graph_hops: Option<usize>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let resp = self
            .engine
            .recall(RecallRequest {
                space: parsed.space,
                spaces: parsed.spaces,
                active_space: parsed.active_space,
                query: parsed.query,
                limit: parsed.limit,
                include_superseded: parsed.include_superseded,
                reinforce: parsed.reinforce,
                graph_hops: parsed.graph_hops,
            })
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(resp).map_err(|e| e.to_string())
    }

    fn tool_forget(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Args {
            space: Option<String>,
            fact_id: String,
            reason: Option<String>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let receipt = self
            .engine
            .forget_at(
                ForgetRequest {
                    space: parsed.space,
                    fact_id: parsed.fact_id,
                    reason: parsed.reason,
                },
                now_unix_secs(),
            )
            .map_err(|e| e.to_string())?;
        serde_json::to_value(receipt).map_err(|e| e.to_string())
    }

    #[allow(clippy::too_many_lines)]
    fn tool_graph(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize, Default)]
        struct Args {
            action: Option<String>,
            space: Option<String>,
            concept_id: Option<String>,
            hops: Option<usize>,
            from: Option<String>,
            to: Option<String>,
            kind: Option<String>,
            weight: Option<f64>,
            rationale: Option<String>,
            title: Option<String>,
            intuition: Option<String>,
            formal_anchor: Option<String>,
            where_it_breaks: Option<String>,
            #[serde(default)]
            topics: Vec<String>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let action = parsed
            .action
            .as_deref()
            .unwrap_or("inspect")
            .trim()
            .to_ascii_lowercase();
        let now = now_unix_secs();

        match action.as_str() {
            "inspect" => {
                let view = self
                    .engine
                    .graph_inspect_at(
                        parsed.space.as_deref(),
                        parsed.concept_id.as_deref(),
                        parsed.hops.unwrap_or(2),
                        now,
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(view).map_err(|e| e.to_string())
            }
            "link" => {
                let from = parsed
                    .from
                    .ok_or_else(|| "missing field 'from'".to_owned())?;
                let to = parsed.to.ok_or_else(|| "missing field 'to'".to_owned())?;
                let kind = parsed.kind.unwrap_or_else(|| "extends".to_owned());
                let edge = self
                    .engine
                    .graph_link_at(
                        GraphLinkRequest {
                            space: parsed.space,
                            from,
                            to,
                            kind,
                            weight: parsed.weight,
                            rationale: parsed.rationale,
                            from_title: parsed.title,
                            to_title: None,
                        },
                        now,
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(edge).map_err(|e| e.to_string())
            }
            "unlink" => {
                let from = parsed
                    .from
                    .ok_or_else(|| "missing field 'from'".to_owned())?;
                let to = parsed.to.ok_or_else(|| "missing field 'to'".to_owned())?;
                let kind = parsed.kind.unwrap_or_else(|| "extends".to_owned());
                let removed = self
                    .engine
                    .graph_unlink(parsed.space.as_deref(), &from, &to, &kind)
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "removed": removed }))
            }
            "upsert" => {
                let concept_id = parsed
                    .concept_id
                    .ok_or_else(|| "missing field 'concept_id'".to_owned())?;
                let title = parsed
                    .title
                    .ok_or_else(|| "missing field 'title'".to_owned())?;
                let intuition = parsed.intuition.unwrap_or_else(|| title.clone());
                let node = self
                    .engine
                    .graph_upsert_concept_at(
                        GraphUpsertConceptRequest {
                            space: parsed.space,
                            concept_id,
                            title,
                            intuition,
                            formal_anchor: parsed.formal_anchor,
                            where_it_breaks: parsed.where_it_breaks,
                            topics: parsed.topics,
                        },
                        now,
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(node).map_err(|e| e.to_string())
            }
            other => Err(format!(
                "unsupported graph action '{other}'; expected inspect, link, unlink, or upsert"
            )),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn tool_lesson(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize, Default)]
        struct Args {
            action: Option<String>,
            space: Option<String>,
            #[serde(default)]
            spaces: Vec<String>,
            lesson_id: Option<i64>,
            rule: Option<String>,
            said: Option<String>,
            wrong: Option<String>,
            source: Option<String>,
            status: Option<String>,
            #[serde(default)]
            standing: bool,
            trigger_signature: Option<String>,
            #[serde(default)]
            environment_tags: Vec<String>,
            #[serde(default)]
            verified_steps: Vec<String>,
            #[serde(default)]
            anti_patterns: Vec<String>,
            source_fact_id: Option<String>,
            outcome: Option<String>,
            note: Option<String>,
            query: Option<String>,
            limit: Option<usize>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let action = parsed
            .action
            .as_deref()
            .unwrap_or("list")
            .trim()
            .to_ascii_lowercase();
        let now = now_unix_secs();

        match action.as_str() {
            "list" => {
                let lessons = self
                    .engine
                    .lesson_list(parsed.space.as_deref(), parsed.status.as_deref())
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(lessons).map_err(|e| e.to_string())
            }
            "log" => {
                let rule = parsed
                    .rule
                    .ok_or_else(|| "missing field 'rule'".to_owned())?;
                let record = self
                    .engine
                    .lesson_log_at(
                        LogLessonRequest {
                            space: parsed.space,
                            rule,
                            said: parsed.said,
                            wrong: parsed.wrong,
                            source: parsed.source,
                            standing: parsed.standing,
                            trigger_signature: parsed.trigger_signature,
                            environment_tags: parsed.environment_tags,
                            verified_steps: parsed.verified_steps,
                            anti_patterns: parsed.anti_patterns,
                            source_fact_id: parsed.source_fact_id,
                        },
                        now,
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(record).map_err(|e| e.to_string())
            }
            "promote" => {
                let lesson_id = parsed
                    .lesson_id
                    .ok_or_else(|| "missing field 'lesson_id'".to_owned())?;
                let record = self
                    .engine
                    .lesson_promote_at(
                        parsed.space.as_deref(),
                        lesson_id,
                        parsed.rule.as_deref(),
                        now,
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(record).map_err(|e| e.to_string())
            }
            "drop" => {
                let lesson_id = parsed
                    .lesson_id
                    .ok_or_else(|| "missing field 'lesson_id'".to_owned())?;
                let record = self
                    .engine
                    .lesson_drop_at(parsed.space.as_deref(), lesson_id, now)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(record).map_err(|e| e.to_string())
            }
            "forget" => {
                let lesson_id = parsed
                    .lesson_id
                    .ok_or_else(|| "missing field 'lesson_id'".to_owned())?;
                let record = self
                    .engine
                    .lesson_forget_at(parsed.space.as_deref(), lesson_id, now)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(record).map_err(|e| e.to_string())
            }
            "feedback" => {
                let lesson_id = parsed
                    .lesson_id
                    .ok_or_else(|| "missing field 'lesson_id'".to_owned())?;
                let raw_outcome = parsed.outcome.ok_or_else(|| {
                    "missing field 'outcome' (expected success or failure)".to_owned()
                })?;
                let outcome: PlaybookOutcome = raw_outcome.parse()?;
                let record = self
                    .engine
                    .lesson_feedback_at(
                        parsed.space.as_deref(),
                        lesson_id,
                        outcome,
                        parsed.note.as_deref().or(parsed.wrong.as_deref()),
                        now,
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(record).map_err(|e| e.to_string())
            }
            "match" => {
                let query = parsed
                    .query
                    .ok_or_else(|| "missing field 'query'".to_owned())?;
                let matches = self
                    .engine
                    .match_playbooks(
                        parsed.space.as_deref(),
                        &parsed.spaces,
                        &query,
                        &parsed.environment_tags,
                        parsed.limit.unwrap_or(5),
                    )
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(matches).map_err(|e| e.to_string())
            }
            other => Err(format!(
                "unsupported lesson action '{other}'; expected list, log, promote, drop, feedback, match, or forget"
            )),
        }
    }

    fn tool_feedback(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Args {
            space: Option<String>,
            fact_ids: Vec<String>,
            outcome: String,
            reason: Option<String>,
            replacement_value: Option<String>,
            query: Option<String>,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let outcome: FeedbackOutcome = parsed.outcome.parse()?;
        let receipt = self
            .engine
            .record_feedback_at(
                FeedbackRequest {
                    space: parsed.space,
                    fact_ids: parsed.fact_ids,
                    outcome,
                    reason: parsed.reason,
                    replacement_value: parsed.replacement_value,
                    query: parsed.query,
                },
                now_unix_secs(),
            )
            .map_err(|e| e.to_string())?;
        serde_json::to_value(receipt).map_err(|e| e.to_string())
    }

    fn tool_spaces(&self) -> Result<Value, String> {
        let spaces = self
            .engine
            .list_spaces_at(now_unix_secs())
            .map_err(|e| e.to_string())?;
        serde_json::to_value(json!({
            "default_space": self.engine.policy().default_space(),
            "write_space": self.engine.policy().write_space(),
            "multi_space_read": self.engine.policy().is_multi_space_read(),
            "readonly": self.engine.policy().is_readonly(),
            "embeddings_enabled": self.engine.has_embeddings(),
            "reranker_enabled": self.engine.has_http_reranker(),
            "extractor_enabled": self.engine.has_http_extractor(),
            "memory_model_enabled": self.engine.has_memory_model(),
            "memory_model": self.engine.memory_model().map(crate::pipeline::HttpMemoryModel::model_name),
            "spaces": spaces,
        }))
        .map_err(|e| e.to_string())
    }

    async fn tool_ingest(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Args {
            space: Option<String>,
            text: String,
            source: Option<String>,
            session_date: Option<String>,
            category: Option<String>,
            authority: Option<AuthorityTier>,
            #[serde(default)]
            dry_run: bool,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let extractor = self.engine.http_extractor().cloned();
        let receipt = self
            .engine
            .ingest_text(
                IngestRequest {
                    space: parsed.space,
                    text: parsed.text,
                    source: parsed.source,
                    session_date: parsed.session_date,
                    category: parsed.category,
                    authority: parsed.authority,
                    dry_run: parsed.dry_run,
                },
                extractor.as_ref(),
            )
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(receipt).map_err(|e| e.to_string())
    }

    fn tool_modules(&self) -> Result<Value, String> {
        let manifest = self.engine.pipeline_manifest();
        let utility = self.engine.utility_stats(None).unwrap_or_default();
        serde_json::to_value(json!({
            "default_space": self.engine.policy().default_space(),
            "write_space": self.engine.policy().write_space(),
            "multi_space_read": self.engine.policy().is_multi_space_read(),
            "readonly": self.engine.policy().is_readonly(),
            "embeddings_enabled": self.engine.has_embeddings(),
            "reranker_enabled": self.engine.has_http_reranker(),
            "extractor_enabled": self.engine.has_http_extractor(),
            "memory_model_enabled": self.engine.has_memory_model(),
            "memory_model": self.engine.memory_model().map(crate::pipeline::HttpMemoryModel::model_name),
            "utility": utility,
            "manifest": manifest,
        }))
        .map_err(|e| e.to_string())
    }

    async fn tool_consolidate(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Args {
            space: Option<String>,
            #[serde(default)]
            dry_run: bool,
            #[serde(default)]
            include_rollups: bool,
            #[serde(default)]
            list_only: bool,
        }
        let parsed: Args = serde_json::from_value(args).map_err(|e| e.to_string())?;
        if parsed.list_only {
            let view = self
                .engine
                .list_rollups(parsed.space.as_deref(), None)
                .map_err(|e| e.to_string())?;
            return serde_json::to_value(view).map_err(|e| e.to_string());
        }
        let report = self
            .engine
            .consolidate_space_async(
                parsed.space.as_deref(),
                parsed.dry_run,
                parsed.include_rollups,
            )
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_value(report).map_err(|e| e.to_string())
    }
}

fn handle_initialize(params: &Value, instructions: &str) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROTOCOL_VERSION);
    let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        DEFAULT_PROTOCOL_VERSION
    };
    json!({
        "protocolVersion": negotiated,
        "capabilities": {
            "tools": { "listChanged": false },
            "resources": { "subscribe": false, "listChanged": false }
        },
        "serverInfo": {
            "name": "opensecond-memory",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": instructions
    })
}

fn handle_resource_templates_list() -> Value {
    json!({
        "resourceTemplates": [
            {
                "uriTemplate": "memory://profile/{space}",
                "name": "Space Memory Profile",
                "description": "Token-budgeted profile of active facts, lessons, conflicts, and decaying items for a Space.",
                "mimeType": "text/markdown"
            },
            {
                "uriTemplate": "memory://lessons/{space}",
                "name": "Space Lessons",
                "description": "Active standing and trial correction rules for a Space.",
                "mimeType": "text/markdown"
            }
        ]
    })
}

#[allow(clippy::too_many_lines)]
fn handle_tools_list() -> Value {
    let tools = vec![
        json!({
            "name": "memory_profile",
            "description": "Return a token-budgeted Markdown memory profile for a Space, including active facts, standing/trial lessons, open conflicts, and decaying memories.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space": { "type": "string", "description": "Target Space identifier (defaults to server default Space)." },
                    "max_tokens": { "type": "integer", "minimum": 64, "maximum": 16000, "description": "Approximate token budget (chars / 4)." },
                    "include_lessons": { "type": "boolean", "description": "Include active standing and trial lessons." },
                    "include_decaying": { "type": "boolean", "description": "Include decaying memory attention reminders." }
                }
            }
        }),
        json!({
            "name": "memory_remember",
            "description": "Store a fact with grounding provenance (opensecond-ground), AGM belief revision and automatic supersession (opensecond-revision), concept-graph registration, and FSRS-5 scheduling (opensecond-mnemonic). Facts that can change later need both `subject` and `attribute` so a later update on the same slot replaces the old value; omitting `attribute` stores an independent note that will not supersede or be superseded by other facts on the same subject. Defaults to authority=\"assistant\" when omitted so agent observations cannot silently overwrite user-stated facts; pass authority=\"owner\" only for direct user statements, preferences, or explicit decisions.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["value"],
                "properties": {
                    "space": { "type": "string" },
                    "subject": {
                        "type": "string",
                        "description": "Entity, person, project, or topic this fact is about (e.g. \"billing\", \"user\", \"postgres\")."
                    },
                    "attribute": {
                        "type": "string",
                        "description": "Named property of the subject (e.g. \"database\", \"deploy_day\", \"timezone\"). Required for any fact that may change or be corrected later so updates supersede the prior value; if omitted, the fact is stored in an independent content-hashed note slot."
                    },
                    "value": { "type": "string" },
                    "title": { "type": "string" },
                    "category": { "type": "string" },
                    "authority": {
                        "type": "string",
                        "enum": ["owner", "owner_confirmed", "assistant", "external"],
                        "default": "assistant",
                        "description": "Epistemic authority tier. Defaults to \"assistant\" for agent observations/inferences. Use \"owner\" only when directly recording what the user explicitly stated or decided, \"owner_confirmed\" when the user confirmed an external/assistant claim, and \"external\" for third-party documents or webhooks."
                    },
                    "source": { "type": "string" },
                    "evidence": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "pinned": { "type": "boolean" },
                    "valid_from": { "type": "integer" },
                    "valid_until": { "type": "integer" },
                    "links": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "required": ["to"],
                            "properties": {
                                "to": { "type": "string" },
                                "kind": { "type": "string", "enum": ["requires", "solves", "contrasts_with", "part_of", "extends", "relates"] },
                                "weight": { "type": "number", "minimum": 0.1, "maximum": 2.0 },
                                "rationale": { "type": "string" }
                            }
                        }
                    }
                }
            }
        }),
        json!({
            "name": "memory_recall",
            "description": "Hybrid cognitive retrieval combining FTS5 BM25, Okapi BM25, optional dense embeddings, 2-hop bridge-entity & concept-graph spreading activation, optional Stage-2 cross-encoder reranking, calibrated abstention, and FSRS-5 retention weighting. Supports single-Space or cross-project multi-Space recall (pass space=\"*\" or spaces=[\"*\"]) with optional active_space soft boost.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "properties": {
                    "space": { "type": "string", "description": "Single Space identifier or \"*\" for all permitted Spaces (omit to use server default / --read-spaces)." },
                    "spaces": { "type": "array", "items": { "type": "string" }, "description": "Explicit list of Spaces to search across (or [\"*\"] for all permitted Spaces)." },
                    "active_space": { "type": "string", "description": "Optional current project Space given a gentle relevance boost during cross-Space recall." },
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "include_superseded": { "type": "boolean" },
                    "reinforce": { "type": "boolean" },
                    "graph_hops": { "type": "integer", "minimum": 0, "maximum": 3 }
                }
            }
        }),
        json!({
            "name": "memory_forget",
            "description": "Retract a stored fact with an auditable tombstone entry in revision history, removing it from active recall, the concept graph, embeddings, and retention scheduling.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["fact_id"],
                "properties": {
                    "space": { "type": "string" },
                    "fact_id": { "type": "string" },
                    "reason": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "memory_graph",
            "description": "Inspect the Space-partitioned concept graph, or link, unlink, and upsert concepts and weighted edges (refuses cross-Space edges).",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["inspect", "link", "unlink", "upsert"] },
                    "space": { "type": "string" },
                    "concept_id": { "type": "string" },
                    "hops": { "type": "integer", "minimum": 1, "maximum": 4 },
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "kind": { "type": "string", "enum": ["requires", "solves", "contrasts_with", "part_of", "extends", "relates"] },
                    "weight": { "type": "number", "minimum": 0.1, "maximum": 2.0 },
                    "rationale": { "type": "string" },
                    "title": { "type": "string" },
                    "intuition": { "type": "string" },
                    "formal_anchor": { "type": "string" },
                    "where_it_breaks": { "type": "string" },
                    "topics": { "type": "array", "items": { "type": "string" } }
                }
            }
        }),
        json!({
            "name": "memory_lesson",
            "description": "Manage lessons and structured versioned Procedural Playbooks: list, log (with optional trigger_signature, environment_tags, verified_steps, anti_patterns), promote, drop, record execution feedback (success/failure), match against a query/error signature, or permanently forget/scrub a lesson.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "log", "promote", "drop", "feedback", "match", "forget"] },
                    "space": { "type": "string" },
                    "spaces": { "type": "array", "items": { "type": "string" } },
                    "lesson_id": { "type": "integer" },
                    "rule": { "type": "string" },
                    "said": { "type": "string" },
                    "wrong": { "type": "string" },
                    "source": { "type": "string" },
                    "status": { "type": "string", "enum": ["active", "trial", "standing", "dropped", "all"] },
                    "standing": { "type": "boolean" },
                    "trigger_signature": { "type": "string", "description": "Error pattern, command signature, or task trigger that activates this playbook." },
                    "environment_tags": { "type": "array", "items": { "type": "string" }, "description": "Environment tags (e.g. macos, linux, rust, ios, repo name)." },
                    "verified_steps": { "type": "array", "items": { "type": "string" }, "description": "Ordered verified steps to execute when triggered." },
                    "anti_patterns": { "type": "array", "items": { "type": "string" }, "description": "Explicit anti-patterns ('do not do X') surfaced as warnings." },
                    "source_fact_id": { "type": "string", "description": "Optional fact ID linked to this playbook for cascading forget." },
                    "outcome": { "type": "string", "enum": ["success", "failure"], "description": "Execution outcome when action='feedback'." },
                    "note": { "type": "string" },
                    "query": { "type": "string", "description": "Query or error text when action='match'." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
                }
            }
        }),
        json!({
            "name": "memory_feedback",
            "description": "Record closed-loop utility feedback for one or more recalled facts ('helpful', 'unused', 'wrong', or 'outdated'). 'helpful' reinforces FSRS-5 stability; 'unused' logs hit-rate telemetry without decay; 'wrong' and 'outdated' lower confidence, apply negative FSRS-5 feedback, and contest or AGM-supersede (when replacement_value is given) stale facts.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["fact_ids", "outcome"],
                "properties": {
                    "space": { "type": "string", "description": "Optional Space override (omit to resolve each fact's Space inside permitted Spaces)." },
                    "fact_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "One or more recalled fact IDs being rated." },
                    "outcome": { "type": "string", "enum": ["helpful", "unused", "wrong", "outdated"] },
                    "reason": { "type": "string", "description": "Optional explanation recorded in feedback and revision audit logs." },
                    "replacement_value": { "type": "string", "description": "Optional corrected value triggering AGM supersession when outcome is wrong/outdated on a single fact." },
                    "query": { "type": "string", "description": "Optional originating recall query for hit-rate diagnostics." }
                }
            }
        }),
        json!({
            "name": "memory_spaces",
            "description": "List Spaces permitted by the server allowlist with counts of active facts, concepts, active lessons, open conflicts, and due FSRS-5 items.",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "memory_ingest",
            "description": "Distill a raw conversation transcript or note into normalized atomic facts and implicit user traits (using optional HTTP fact extractor or deterministic fallback), guarded by the semantic write-gate (ADD | NOOP | UPDATE | SUPERSEDE) to avoid duplicate bloat.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["text"],
                "properties": {
                    "space": { "type": "string" },
                    "text": { "type": "string" },
                    "source": { "type": "string" },
                    "session_date": { "type": "string" },
                    "category": { "type": "string" },
                    "authority": { "type": "string", "enum": ["owner", "owner_confirmed", "assistant", "external"] },
                    "dry_run": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "memory_modules",
            "description": "Inspect the active plug-and-play MemoryPipeline manifest (ingest stages, primary/expansion retrievers, fusion policy, Stage-2 reranker, abstention gate, Off/Shadow/Active modes, and configured endpoints).",
            "annotations": { "readOnlyHint": true },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "memory_consolidate",
            "description": "Run or inspect hierarchical L0->L1->L2 memory consolidation (Episode Cards, Category Inventories, Chronological Topic Arcs, Entity Timelines, and Contradiction Logs) with mandatory cascading tombstone scrubbing.",
            "annotations": { "readOnlyHint": false },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space": { "type": "string" },
                    "dry_run": { "type": "boolean" },
                    "include_rollups": { "type": "boolean" },
                    "list_only": { "type": "boolean" }
                }
            }
        }),
    ];
    json!({ "tools": tools })
}

fn jsonrpc_ok(id: &Value, result: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_err(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn tool_ok(payload: &Value) -> Value {
    let text = serde_json::to_string_pretty(payload).unwrap_or_else(|_| payload.to_string());
    tool_ok_text(&text)
}

fn tool_ok_text(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn tool_err(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}
