//! Streamable HTTP transport exposing `/mcp` and `/health` with optional Bearer auth.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Serialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::error::MemoryError;
use crate::mcp::{McpOutcome, McpServer};

const SESSION_HEADER: &str = "mcp-session-id";

/// Static health metadata returned by `GET /health`.
#[derive(Debug, Clone, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct HealthInfo {
    /// Service status (`"ok"`).
    pub status: &'static str,
    /// Service name (`"opensecond-memory"`).
    pub service: &'static str,
    /// Crate version.
    pub version: &'static str,
    /// Whether the server enforces `--readonly`.
    pub readonly: bool,
    /// Allowlisted Spaces (`null` when unrestricted).
    pub allowed_spaces: Option<Vec<String>>,
    /// Default write Space when mutations omit `space`.
    pub write_space: String,
    /// Whether multi-Space cross-project recall is active by default.
    pub multi_space_read: bool,
    /// Whether dense HTTP embeddings are configured.
    pub embeddings_enabled: bool,
    /// Whether a Stage-2 HTTP cross-encoder reranker is configured.
    pub reranker_enabled: bool,
    /// Whether an HTTP write-time fact extractor is configured.
    pub extractor_enabled: bool,
}

impl HealthInfo {
    /// Builds a [`HealthInfo`] snapshot from server policy and pipeline settings.
    pub fn from_server(server: &McpServer) -> Self {
        let engine = server.engine();
        Self {
            status: "ok",
            service: "opensecond-memory",
            version: env!("CARGO_PKG_VERSION"),
            readonly: engine.policy().is_readonly(),
            allowed_spaces: engine.policy().allowed_spaces(),
            write_space: engine.policy().write_space().to_owned(),
            multi_space_read: engine.policy().is_multi_space_read(),
            embeddings_enabled: engine.has_embeddings(),
            reranker_enabled: engine.has_http_reranker(),
            extractor_enabled: engine.has_http_extractor(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct HttpState {
    pub(crate) server: Arc<Mutex<McpServer>>,
    pub(crate) auth_token: Option<Arc<String>>,
    pub(crate) health: HealthInfo,
    pub(crate) session_seq: Arc<AtomicU64>,
}

/// Builds the Axum router serving the standalone Web UI (`/` + `/api/*`), `/health`, and
/// Streamable HTTP `/mcp`.
pub fn build_router(
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
) -> Router {
    let cleaned_token = auth_token
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .map(Arc::new);
    let state = HttpState {
        server,
        auth_token: cleaned_token,
        health,
        session_seq: Arc::new(AtomicU64::new(1)),
    };
    Router::new()
        .route("/health", get(health_handler))
        .route(
            "/mcp",
            post(mcp_post_handler)
                .get(mcp_get_handler)
                .delete(mcp_delete_handler),
        )
        .merge(super::ui::ui_routes())
        .with_state(state)
}

/// Binds `addr` and serves Streamable HTTP MCP until Ctrl-C or SIGTERM.
///
/// # Errors
///
/// Returns [`MemoryError::Io`] if binding or serving fails.
pub async fn serve_http(
    addr: SocketAddr,
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
) -> Result<(), MemoryError> {
    let listener = TcpListener::bind(addr).await?;
    let router = build_router(server, auth_token, health);
    tracing::info!("opensecond-memory Streamable HTTP listening on http://{addr}/mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn health_handler(State(state): State<HttpState>) -> impl IntoResponse {
    (StatusCode::OK, axum::Json(state.health))
}

pub(crate) fn check_auth(headers: &HeaderMap, expected: Option<&Arc<String>>) -> bool {
    let Some(expected_tok) = expected else {
        return true;
    };
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ").map(str::trim) else {
        return false;
    };
    let a = provided.as_bytes();
    let b = expected_tok.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

pub(crate) fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({ "error": "unauthorized: valid Bearer token required" })),
    )
        .into_response()
}

async fn mcp_post_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }

    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            return (
                StatusCode::OK,
                axum::Json(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("invalid JSON: {err}")
                    }
                })),
            )
                .into_response();
        }
    };

    let existing_session = headers
        .get(SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let mut issued_session = existing_session;

    let mut guard = state.server.lock().await;
    if let Value::Array(items) = parsed {
        let mut responses = Vec::new();
        for item in items {
            let is_init = item.get("method").and_then(Value::as_str) == Some("initialize");
            if is_init && issued_session.is_none() {
                let seq = state.session_seq.fetch_add(1, Ordering::Relaxed);
                issued_session = Some(format!("osm-{seq}"));
            }
            match guard.handle_value(item).await {
                McpOutcome::Response(resp) | McpOutcome::Shutdown(Some(resp)) => {
                    responses.push(resp);
                }
                McpOutcome::NoResponse | McpOutcome::Shutdown(None) => {}
            }
        }
        drop(guard);
        if responses.is_empty() {
            return StatusCode::ACCEPTED.into_response();
        }
        let mut resp = (StatusCode::OK, axum::Json(Value::Array(responses))).into_response();
        attach_session(&mut resp, issued_session.as_deref());
        return resp;
    }

    let is_init = parsed.get("method").and_then(Value::as_str) == Some("initialize");
    if is_init && issued_session.is_none() {
        let seq = state.session_seq.fetch_add(1, Ordering::Relaxed);
        issued_session = Some(format!("osm-{seq}"));
    }
    let outcome = guard.handle_value(parsed).await;
    drop(guard);

    match outcome {
        McpOutcome::Response(payload) | McpOutcome::Shutdown(Some(payload)) => {
            let mut resp = (StatusCode::OK, axum::Json(payload)).into_response();
            attach_session(&mut resp, issued_session.as_deref());
            resp
        }
        McpOutcome::NoResponse | McpOutcome::Shutdown(None) => {
            let mut resp = StatusCode::ACCEPTED.into_response();
            attach_session(&mut resp, issued_session.as_deref());
            resp
        }
    }
}

async fn mcp_get_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
    resp.headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("POST, DELETE"));
    resp
}

async fn mcp_delete_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    StatusCode::NO_CONTENT.into_response()
}

fn attach_session(resp: &mut Response, session_id: Option<&str>) {
    if let Some(sid) = session_id
        && let Ok(val) = HeaderValue::from_str(sid)
    {
        resp.headers_mut().insert(SESSION_HEADER, val);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
