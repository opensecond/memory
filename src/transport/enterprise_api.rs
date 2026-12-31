//! Enterprise REST API endpoints for Wave 3 knowledge plugins:
//!
//! - `POST /api/v1/documents/parse-preview` — live `ArchiveGuard` + pure-Rust parser + `AdaptiveChunker` debugger.
//! - `GET/POST /api/v1/faq`, `POST /api/v1/faq/search`, `POST /api/v1/faq/import` — curated FAQ/Q&A.
//! - `GET/POST /api/v1/wiki/pages`, `GET /api/v1/wiki/lint`, `POST /api/v1/wiki/pages/{id}/revert` — Living Wiki.
//! - `POST /api/v1/tables/profile`, `POST /api/v1/tables/query` — safe typed JSON `DataTables` analytics.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use opensecond_memory_plugin_data_tables::{DataTable, TableQuery};
use opensecond_memory_plugin_doc_ingest::{
    AdaptiveChunker, ChunkingPolicy, IngestPolicy, LocalRustParser,
};
use opensecond_memory_plugin_faq_qa::{FaqCatalog, FaqEntry};
use opensecond_memory_plugin_wiki::{WikiPage, WikiStore};
use serde::Deserialize;
use serde_json::json;

use super::http::{HttpState, check_auth, unauthorized};

/// Shared runtime state for enterprise knowledge plugin endpoints.
#[derive(Debug, Clone, Default)]
pub struct EnterprisePluginState {
    /// Curated FAQ / Q&A catalog.
    pub faq: Arc<FaqCatalog>,
    /// Cognitive Living Wiki store.
    pub wiki: Arc<WikiStore>,
}

/// Returns the Axum sub-router exposing Wave 3 enterprise knowledge endpoints.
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

async fn faq_search_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Json(req): Json<FaqSearchRequest>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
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

fn current_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
