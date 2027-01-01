//! Enterprise REST API endpoints for Wave 3 & Wave 4 plugins:
//!
//! - `POST /api/v1/documents/parse-preview` — live `ArchiveGuard` + pure-Rust parser + `AdaptiveChunker` debugger.
//! - `GET/POST /api/v1/faq`, `POST /api/v1/faq/search`, `POST /api/v1/faq/import` — curated FAQ/Q&A.
//! - `GET/POST /api/v1/wiki/pages`, `GET /api/v1/wiki/lint`, `POST /api/v1/wiki/pages/{id}/revert` — Living Wiki.
//! - `POST /api/v1/tables/profile`, `POST /api/v1/tables/query` — safe typed JSON `DataTables` analytics.
//! - `GET /api/v1/connectors/catalog` — enterprise SaaS/file connector catalog.
//! - `GET/POST /api/v1/privacy/pending`, `POST /api/v1/privacy/pending/{id}/decide` — PII-redacted pending queue.
//! - `POST /api/v1/chat/stream` (SSE) & `POST /v1/chat/completions` (`OpenAI` drop-in `model: "space:<name>"`).
//! - `POST /api/v1/embed/{channel}/exchange` — short-lived `ems_` embed session minting.
//! - `GET/POST /api/v1/mcp/endpoints` & `POST /mcp/{endpoint_id}` — multi-endpoint scoped MCP server.

use std::fmt::Write as _;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use opensecond_memory_mcp::{McpEndpointConfig, McpEndpointRegistry};
use opensecond_memory_plugin_connector_bridge::ConnectorProvider;
use opensecond_memory_plugin_data_tables::{DataTable, TableQuery};
use opensecond_memory_plugin_doc_ingest::{
    AdaptiveChunker, ChunkingPolicy, IngestPolicy, LocalRustParser,
};
use opensecond_memory_plugin_eval_runner::{
    EvalQuestion, EvalRunStore, SecurityComplianceProbe, score_evaluation,
};
use opensecond_memory_plugin_faq_qa::{FaqCatalog, FaqEntry};
use opensecond_memory_plugin_personalization::PersonalizationEngine;
use opensecond_memory_plugin_privacy_redact::PrivacyQueue;
use opensecond_memory_plugin_rag_chat::{
    DEFAULT_MMR_LAMBDA, EvidenceCandidate, GroundedAnswer, build_grounded_answer,
    parse_space_model, select_mmr_with_relaxation, to_openai_chat_completion,
};
use opensecond_memory_plugin_wiki::{WikiPage, WikiStore};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::mcp::MEMORY_OFF_TOOL_TEXT;

use super::embed::{DEFAULT_EMBED_TTL_SECS, EmbedChannelConfig, mint_embed_session};
use super::http::{HttpState, check_auth, unauthorized};

/// Shared runtime state for enterprise knowledge plugin endpoints.
#[derive(Debug, Clone, Default)]
pub struct EnterprisePluginState {
    /// Curated FAQ / Q&A catalog.
    pub faq: Arc<FaqCatalog>,
    /// Cognitive Living Wiki store.
    pub wiki: Arc<WikiStore>,
    /// PII/secret redaction & Pending Confirmation Queue.
    pub privacy: Arc<PrivacyQueue>,
    /// Per-principal `DocAffinity` & 3-tier Topic Tracker.
    pub personalization: Arc<PersonalizationEngine>,
    /// Multi-endpoint scoped MCP server registry (`/mcp/:endpoint_id`).
    pub mcp_endpoints: Arc<McpEndpointRegistry>,
    /// Built-in Space quality & security/unlearning evaluation run store.
    pub eval_runs: Arc<EvalRunStore>,
}

/// Returns the Axum sub-router exposing Wave 3 & Wave 4 enterprise knowledge endpoints.
pub(crate) fn enterprise_routes() -> Router<HttpState> {
    Router::new()
        .route(
            "/api/v1/documents/parse-preview",
            post(parse_preview_handler),
        )
        .route(
            "/api/v1/faq",
            get(faq_list_handler).post(faq_upsert_handler),
        )
        .route("/api/v1/faq/search", post(faq_search_handler))
        .route("/api/v1/faq/import", post(faq_import_handler))
        .route(
            "/api/v1/wiki/pages",
            get(wiki_list_handler).post(wiki_upsert_handler),
        )
        .route("/api/v1/wiki/lint", get(wiki_lint_handler))
        .route("/api/v1/wiki/pages/{id}/revert", post(wiki_revert_handler))
        .route("/api/v1/tables/profile", post(table_profile_handler))
        .route("/api/v1/tables/query", post(table_query_handler))
        .route(
            "/api/v1/connectors/catalog",
            get(connectors_catalog_handler),
        )
        .route(
            "/api/v1/privacy/pending",
            get(privacy_list_handler).post(privacy_enqueue_handler),
        )
        .route(
            "/api/v1/privacy/pending/{id}/decide",
            post(privacy_decide_handler),
        )
        .route("/api/v1/chat/stream", post(rag_chat_stream_handler))
        .route(
            "/v1/chat/completions",
            post(openai_chat_completions_handler),
        )
        .route(
            "/api/v1/embed/{channel}/exchange",
            post(embed_exchange_handler),
        )
        .route(
            "/api/v1/mcp/endpoints",
            get(mcp_endpoints_list_handler).post(mcp_endpoints_register_handler),
        )
        .route("/mcp/{endpoint_id}", post(scoped_mcp_post_handler))
        .route(
            "/api/v1/evaluations",
            get(eval_list_handler).post(eval_run_handler),
        )
}

#[derive(Debug, Deserialize)]
struct ParsePreviewRequest {
    filename: String,
    #[serde(default)]
    space: Option<String>,
    text: String,
    #[serde(default)]
    ingest_policy: IngestPolicy,
    #[serde(default)]
    chunking_policy: ChunkingPolicy,
}

async fn parse_preview_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<ParsePreviewRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let parser = LocalRustParser::default();
    let parsed = match parser.parse(&req.filename, req.text.as_bytes(), &req.ingest_policy) {
        Ok(p) => p,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    let space = req.space.unwrap_or_else(|| "personal".into());
    let debug = AdaptiveChunker::chunk_document(
        "preview",
        &space,
        1,
        &parsed.full_text,
        &req.chunking_policy,
        0,
    );
    (
        StatusCode::OK,
        Json(json!({
            "parsed": parsed,
            "chunking": debug,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct SpaceQuery {
    space: String,
}

async fn faq_list_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(q): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let entries = state.enterprise.faq.list_space(&q.space);
    (StatusCode::OK, Json(json!({ "entries": entries }))).into_response()
}

async fn faq_upsert_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(entry): Json<FaqEntry>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    match state.enterprise.faq.upsert(entry.clone()) {
        Ok(()) => (StatusCode::OK, Json(json!({ "entry": entry }))).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct FaqSearchRequest {
    space: String,
    query: String,
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default = "default_min_score")]
    min_score: f64,
}

const fn default_limit() -> usize {
    5
}

const fn default_min_score() -> f64 {
    0.35
}

async fn is_memory_enabled(state: &HttpState) -> bool {
    let guard = state.server.lock().await;
    matches!(guard.engine().is_memory_enabled(), Ok(true))
}

async fn faq_search_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<FaqSearchRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    if !is_memory_enabled(&state).await {
        return (
            StatusCode::OK,
            Json(json!({
                "hits": [],
                "memory_enabled": false,
                "message": MEMORY_OFF_TOOL_TEXT,
            })),
        )
            .into_response();
    }
    let hits = state
        .enterprise
        .faq
        .search(&req.space, &req.query, req.limit, req.min_score);
    (StatusCode::OK, Json(json!({ "hits": hits }))).into_response()
}

#[derive(Debug, Deserialize)]
struct FaqImportRequest {
    space: String,
    csv: String,
    #[serde(default)]
    dry_run: bool,
}

async fn faq_import_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<FaqImportRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let report = state
        .enterprise
        .faq
        .import_csv(&req.space, &req.csv, req.dry_run);
    (StatusCode::OK, Json(report)).into_response()
}

async fn wiki_list_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(q): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let pages = state.enterprise.wiki.list_space(&q.space);
    let backlinks = state.enterprise.wiki.backlinks(&q.space);
    (
        StatusCode::OK,
        Json(json!({ "pages": pages, "backlinks": backlinks })),
    )
        .into_response()
}

async fn wiki_upsert_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(page): Json<WikiPage>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let now = current_unix_secs();
    match state.enterprise.wiki.upsert_page(page, "api", now) {
        Ok(saved) => (StatusCode::OK, Json(json!({ "page": saved }))).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn wiki_lint_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(q): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let issues = state
        .enterprise
        .wiki
        .lint_space(&q.space, current_unix_secs(), 30 * 86_400);
    (StatusCode::OK, Json(json!({ "issues": issues }))).into_response()
}

#[derive(Debug, Deserialize)]
struct WikiRevertRequest {
    target_revision: u64,
}

async fn wiki_revert_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<WikiRevertRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    match state
        .enterprise
        .wiki
        .revert_page(&id, req.target_revision, "api", current_unix_secs())
    {
        Ok(page) => (StatusCode::OK, Json(json!({ "page": page }))).into_response(),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct TableProfileRequest {
    name: String,
    csv: String,
    #[serde(default)]
    delimiter: Option<char>,
}

async fn table_profile_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<TableProfileRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let delim = req.delimiter.unwrap_or(',');
    match DataTable::from_csv(&req.name, &req.csv, delim) {
        Ok(table) => (StatusCode::OK, Json(table.profile())).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct TableQueryRequest {
    name: String,
    csv: String,
    #[serde(default)]
    delimiter: Option<char>,
    query: TableQuery,
}

async fn table_query_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<TableQueryRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let delim = req.delimiter.unwrap_or(',');
    let table = match DataTable::from_csv(&req.name, &req.csv, delim) {
        Ok(t) => t,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    match table.execute(&req.query) {
        Ok(result) => (StatusCode::OK, Json(result)).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn connectors_catalog_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    (
        StatusCode::OK,
        Json(json!({ "connectors": ConnectorProvider::catalog() })),
    )
        .into_response()
}

async fn privacy_list_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(q): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let items = state.enterprise.privacy.list_pending(&q.space);
    (StatusCode::OK, Json(json!({ "items": items }))).into_response()
}

#[derive(Debug, Deserialize)]
struct PrivacyEnqueueRequest {
    id: String,
    space: String,
    #[serde(default = "default_principal")]
    principal_id: String,
    content: String,
    #[serde(default = "default_pending_reason")]
    reason: String,
}

fn default_principal() -> String {
    "web_user:default".into()
}

fn default_pending_reason() -> String {
    "user_confirmation_required".into()
}

async fn privacy_enqueue_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<PrivacyEnqueueRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    if !is_memory_enabled(&state).await {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": MEMORY_OFF_TOOL_TEXT,
                "memory_enabled": false,
            })),
        )
            .into_response();
    }
    let item = state.enterprise.privacy.enqueue(
        req.id,
        req.space,
        req.principal_id,
        &req.content,
        req.reason,
        current_unix_secs(),
    );
    (StatusCode::OK, Json(json!({ "item": item }))).into_response()
}

#[derive(Debug, Deserialize)]
struct PrivacyDecideRequest {
    approve: bool,
}

async fn privacy_decide_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<PrivacyDecideRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    match state.enterprise.privacy.decide(&id, req.approve) {
        Ok(item) => (StatusCode::OK, Json(json!({ "item": item }))).into_response(),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct RagChatRequest {
    space: String,
    query: String,
    #[serde(default = "default_limit")]
    limit: usize,
}

async fn collect_grounded_evidence(
    state: &HttpState,
    space: &str,
    query: &str,
    limit: usize,
) -> Vec<EvidenceCandidate> {
    let mut cands = Vec::new();
    // 1. Curated FAQ exact-match priority
    for faq in state.enterprise.faq.search(space, query, 3, 0.45) {
        cands.push(EvidenceCandidate {
            id: faq.entry.id,
            title: faq.entry.standard_question,
            space: faq.entry.space,
            content: faq.entry.answer,
            score: faq.score,
            content_revision: 1,
            is_image: false,
            locator: None,
        });
    }
    // 2. Core cognitive recall
    let mut guard = state.server.lock().await;
    if let Ok(resp) = guard
        .engine_mut()
        .recall(opensecond_memory_sdk::types::RecallRequest {
            space: Some(space.to_owned()),
            spaces: Vec::new(),
            active_space: Some(space.to_owned()),
            query: query.to_owned(),
            limit: Some(limit.clamp(1, 20)),
            graph_hops: Some(1),
            include_superseded: false,
            reinforce: Some(true),
        })
        .await
    {
        for h in resp.hits {
            let mult = state.enterprise.personalization.affinity_multiplier(
                &h.fact.space,
                &h.fact.id,
                current_unix_secs(),
            );
            cands.push(EvidenceCandidate {
                id: h.fact.id,
                title: h.fact.subject,
                space: h.fact.space,
                content: h.fact.value,
                score: (h.score * mult).clamp(0.0, 1.0),
                content_revision: 1,
                is_image: false,
                locator: None,
            });
        }
    }
    select_mmr_with_relaxation(&cands, limit.clamp(1, 12), 0.25, DEFAULT_MMR_LAMBDA)
}

async fn rag_chat_stream_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<RagChatRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let (evidence_count, grounded) = if is_memory_enabled(&state).await {
        let selected = collect_grounded_evidence(&state, &req.space, &req.query, req.limit).await;
        let count = selected.len();
        let ans = build_grounded_answer(&req.query, &selected, 2_400);
        state.metrics.observe_recall(5);
        (count, ans)
    } else {
        (
            0,
            GroundedAnswer {
                answer: MEMORY_OFF_TOOL_TEXT.to_owned(),
                citations: Vec::new(),
                follow_ups: Vec::new(),
                abstained: true,
            },
        )
    };

    let mut sse = String::new();
    let stage_ev = json!({ "stage": "recall", "evidence_count": evidence_count });
    let citations_ev = json!({ "citations": grounded.citations });
    let delta_ev = json!({ "delta": grounded.answer });
    let follow_ev = json!({ "follow_ups": grounded.follow_ups, "abstained": grounded.abstained });
    let _ = write!(sse, "event: stage\ndata: {stage_ev}\n\n");
    let _ = write!(sse, "event: citations\ndata: {citations_ev}\n\n");
    let _ = write!(sse, "event: delta\ndata: {delta_ev}\n\n");
    let _ = write!(sse, "event: follow_ups\ndata: {follow_ev}\n\n");
    sse.push_str("event: done\ndata: {\"ok\":true}\n\n");

    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream; charset=utf-8"),
        )],
        sse,
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct OpenAiMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiChatRequest {
    model: String,
    messages: Vec<OpenAiMessage>,
}

async fn openai_chat_completions_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<OpenAiChatRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let space = parse_space_model(&req.model).unwrap_or("personal");
    let query = req
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map_or("", |m| m.content.as_str());
    let grounded = if is_memory_enabled(&state).await {
        let selected = collect_grounded_evidence(&state, space, query, 8).await;
        build_grounded_answer(query, &selected, 2_400)
    } else {
        GroundedAnswer {
            answer: MEMORY_OFF_TOOL_TEXT.to_owned(),
            citations: Vec::new(),
            follow_ups: Vec::new(),
            abstained: true,
        }
    };
    let now = current_unix_secs();
    let body =
        to_openai_chat_completion(&format!("chatcmpl-osm-{now}"), &req.model, now, &grounded);
    (StatusCode::OK, Json(body)).into_response()
}

#[derive(Debug, Deserialize)]
struct EmbedExchangeRequest {
    principal_id: String,
    #[serde(default)]
    allowed_spaces: Vec<String>,
    #[serde(default)]
    frame_ancestors: Vec<String>,
}

async fn embed_exchange_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Path(channel): Path<String>,
    Json(req): Json<EmbedExchangeRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let cfg = EmbedChannelConfig {
        channel_id: channel,
        workspace_id: "default".into(),
        allowed_spaces: req.allowed_spaces,
        frame_ancestors: req.frame_ancestors,
        identity_epoch: 1,
        ttl_secs: DEFAULT_EMBED_TTL_SECS,
    };
    let signing_key = state.auth_token.as_deref().map_or_else(
        || b"opensecond-memory-local-embed".as_slice(),
        String::as_bytes,
    );
    let grant = mint_embed_session(&cfg, &req.principal_id, signing_key, current_unix_secs());
    let csp = HeaderValue::from_str(&grant.csp_frame_ancestors)
        .unwrap_or_else(|_| HeaderValue::from_static("frame-ancestors 'self'"));
    (
        StatusCode::OK,
        [(header::CONTENT_SECURITY_POLICY, csp)],
        Json(grant),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct WorkspaceQuery {
    #[serde(default = "default_workspace")]
    workspace_id: String,
}

fn default_workspace() -> String {
    "default".into()
}

async fn mcp_endpoints_list_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(q): Query<WorkspaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let endpoints = state
        .enterprise
        .mcp_endpoints
        .list_workspace(&q.workspace_id);
    (StatusCode::OK, Json(json!({ "endpoints": endpoints }))).into_response()
}

#[derive(Debug, Deserialize)]
struct RegisterMcpEndpointRequest {
    endpoint: McpEndpointConfig,
    bearer_token: String,
}

async fn mcp_endpoints_register_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<RegisterMcpEndpointRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    match state
        .enterprise
        .mcp_endpoints
        .register(req.endpoint, &req.bearer_token)
    {
        Ok(saved) => (StatusCode::OK, Json(json!({ "endpoint": saved }))).into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn scoped_mcp_post_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Path(endpoint_id): Path<String>,
    Json(payload): Json<Value>,
) -> Response {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.strip_prefix("Bearer "))
        .map_or("", str::trim);
    let Ok(endpoint) = state
        .enterprise
        .mcp_endpoints
        .authenticate(&endpoint_id, bearer)
    else {
        return unauthorized();
    };

    // Enforce tool-group scope on `tools/call`!
    if payload.get("method").and_then(Value::as_str) == Some("tools/call")
        && let Some(tool) = payload
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
        && !endpoint.allows_tool(tool)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!("tool '{tool}' is not enabled on MCP endpoint '{endpoint_id}'")
            })),
        )
            .into_response();
    }

    let mut guard = state.server.lock().await;
    match guard.handle_value(payload).await {
        crate::mcp::McpOutcome::Response(resp) | crate::mcp::McpOutcome::Shutdown(Some(resp)) => {
            (StatusCode::OK, Json(resp)).into_response()
        }
        crate::mcp::McpOutcome::NoResponse | crate::mcp::McpOutcome::Shutdown(None) => {
            StatusCode::ACCEPTED.into_response()
        }
    }
}

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[derive(Debug, Deserialize)]
struct OptionalSpaceQuery {
    space: Option<String>,
}

async fn eval_list_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(q): Query<OptionalSpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let runs = state.enterprise.eval_runs.list(q.space.as_deref());
    (StatusCode::OK, Json(json!({ "runs": runs }))).into_response()
}

#[derive(Debug, Deserialize)]
struct RunEvalRequest {
    space: String,
    #[serde(default = "default_suite_name")]
    suite_name: String,
    questions: Vec<EvalQuestion>,
    #[serde(default)]
    security: SecurityComplianceProbe,
    #[serde(default = "default_limit")]
    top_k: usize,
}

fn default_suite_name() -> String {
    "custom".into()
}

async fn eval_run_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<RunEvalRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let now = current_unix_secs();
    let run = score_evaluation(
        format!("eval-{now}"),
        req.space,
        req.suite_name,
        &req.questions,
        &req.security,
        req.top_k,
        now,
    );
    state.enterprise.eval_runs.record(run.clone());
    (StatusCode::OK, Json(json!({ "run": run }))).into_response()
}
