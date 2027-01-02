//! Streamable HTTP transport exposing `/mcp` and `/health` with optional Bearer auth.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Serialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::error::MemoryError;
use crate::mcp::{McpOutcome, McpServer};
use crate::setup::SetupOptions;
use crate::transport::models_health::sanitize_endpoint;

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
    /// Whether the global memory switch is currently on (`true`) or switched off (`false`).
    pub memory_enabled: bool,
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
    /// Whether a local cognitive memory model (e.g. `opensecond-memory-4b-v1`) is configured.
    pub memory_model_enabled: bool,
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
            memory_enabled: engine.is_memory_enabled().unwrap_or(true),
            allowed_spaces: engine.policy().allowed_spaces(),
            write_space: engine.policy().write_space().to_owned(),
            multi_space_read: engine.policy().is_multi_space_read(),
            embeddings_enabled: engine.has_embeddings(),
            reranker_enabled: engine.has_http_reranker(),
            extractor_enabled: engine.has_http_extractor(),
            memory_model_enabled: engine.has_memory_model(),
        }
    }
}

/// Origin, Host, and CORS security policy for the HTTP server.
#[derive(Debug, Clone, Default)]
pub struct HttpSecurityConfig {
    /// Additional allowed browser `Origin` headers (e.g. `https://app.example.com`,
    /// `http://localhost:5173`, or `*`). Same-origin requests are always permitted.
    pub allow_origins: Vec<String>,
    /// Additional allowed HTTP `Host` headers (without port, or `*`). Loopback hosts
    /// (`localhost`, `127.0.0.1`, `::1`) and Tailscale `MagicDNS` (`*.ts.net`) are always allowed.
    pub allow_hosts: Vec<String>,
}

impl HttpSecurityConfig {
    fn normalized_origins(&self) -> Vec<String> {
        self.allow_origins
            .iter()
            .map(|o| o.trim().trim_end_matches('/').to_ascii_lowercase())
            .filter(|o| !o.is_empty())
            .collect()
    }

    fn normalized_hosts(&self) -> Vec<String> {
        self.allow_hosts
            .iter()
            .map(|h| extract_host_only(h.trim()).to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect()
    }
}

#[derive(Clone)]
pub(crate) struct HttpState {
    pub(crate) server: Arc<Mutex<McpServer>>,
    pub(crate) auth_token: Option<Arc<String>>,
    pub(crate) health: HealthInfo,
    pub(crate) memory_enabled_cache: Arc<AtomicBool>,
    pub(crate) session_seq: Arc<AtomicU64>,
    pub(crate) security: Arc<HttpSecurityConfig>,
    pub(crate) metrics: Arc<opensecond_memory_telemetry::MetricsRegistry>,
    pub(crate) enterprise: super::enterprise_api::EnterprisePluginState,
    /// Set while the server only lasts as long as somebody has its UI open.
    pub(crate) connect: Option<Arc<SetupOptions>>,
}

/// Builds the Axum router serving the standalone Web UI (`/` + `/api/*`), `/health`, and
/// Streamable HTTP `/mcp` with default loopback security.
pub fn build_router(
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
) -> Router {
    build_router_with_security(server, auth_token, health, HttpSecurityConfig::default())
}

/// Builds the Axum router with an explicit [`HttpSecurityConfig`] for cross-origin UI embedding
/// and custom host allow-lists.
pub fn build_router_with_security(
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
    security: HttpSecurityConfig,
) -> Router {
    build(server, auth_token, health, security, None)
}

/// Builds the Axum router for a server that only lasts as long as somebody has its UI open.
///
/// Its address ends with it, so the UI doesn't hand it out to other apps. `connect` says how they
/// start the program themselves and open the same memory.
pub fn build_ui_router(
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
    security: HttpSecurityConfig,
    connect: SetupOptions,
) -> Router {
    build(server, auth_token, health, security, Some(connect))
}

/// The UI shows these options, so a password or key inside a model's address stays out of them.
fn without_credentials(mut connect: SetupOptions) -> SetupOptions {
    for url in [
        &mut connect.embed_url,
        &mut connect.rerank_url,
        &mut connect.memory_model_url,
        &mut connect.extract_url,
    ] {
        *url = url.take().map(|raw| sanitize_endpoint(&raw));
    }
    connect
}

fn build(
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
    security: HttpSecurityConfig,
    connect: Option<SetupOptions>,
) -> Router {
    let cleaned_token = auth_token
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .map(Arc::new);
    let memory_enabled_cache = Arc::new(AtomicBool::new(health.memory_enabled));
    let state = HttpState {
        server,
        auth_token: cleaned_token,
        health,
        memory_enabled_cache,
        session_seq: Arc::new(AtomicU64::new(1)),
        security: Arc::new(security),
        metrics: Arc::new(opensecond_memory_telemetry::MetricsRegistry::new()),
        enterprise: super::enterprise_api::EnterprisePluginState::default(),
        connect: connect.map(|own| Arc::new(without_credentials(own))),
    };
    Router::new()
        .route("/health", get(health_handler))
        .route("/metrics", get(metrics_handler))
        .route("/api/v1/capabilities", get(capabilities_handler))
        .route(
            "/mcp",
            post(mcp_post_handler)
                .get(mcp_get_handler)
                .delete(mcp_delete_handler),
        )
        .merge(super::enterprise_api::enterprise_routes())
        .merge(super::ui::ui_routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            origin_host_cors_middleware,
        ))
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
    serve_http_with_security(
        addr,
        server,
        auth_token,
        health,
        HttpSecurityConfig::default(),
    )
    .await
}

/// Binds `addr` and serves Streamable HTTP MCP & Web UI with explicit [`HttpSecurityConfig`].
///
/// # Errors
///
/// Returns [`MemoryError::Io`] if binding or serving fails.
pub async fn serve_http_with_security(
    addr: SocketAddr,
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
    security: HttpSecurityConfig,
) -> Result<(), MemoryError> {
    serve(addr, server, auth_token, health, security, None).await
}

/// Like [`serve_http_with_security`], for a server that only lasts as long as somebody has its UI
/// open. `connect` is what the UI hands out to other apps, see [`build_ui_router`].
///
/// # Errors
///
/// Returns [`MemoryError::Io`] if binding or serving fails.
pub async fn serve_ui(
    addr: SocketAddr,
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
    security: HttpSecurityConfig,
    connect: SetupOptions,
) -> Result<(), MemoryError> {
    serve(addr, server, auth_token, health, security, Some(connect)).await
}

async fn serve(
    addr: SocketAddr,
    server: Arc<Mutex<McpServer>>,
    auth_token: Option<String>,
    health: HealthInfo,
    mut security: HttpSecurityConfig,
    connect: Option<SetupOptions>,
) -> Result<(), MemoryError> {
    let ip_str = addr.ip().to_string();
    if !security.allow_hosts.iter().any(|h| h == &ip_str) {
        security.allow_hosts.push(ip_str);
    }
    let listener = TcpListener::bind(addr).await?;
    let router = build(server, auth_token, health, security, connect);
    tracing::info!("opensecond-memory Streamable HTTP listening on http://{addr}/mcp");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

fn extract_host_only(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &rest[..end];
        }
        return rest;
    }
    trimmed.split(':').next().unwrap_or(trimmed)
}

fn is_host_allowed(host_header: &str, extra_hosts: &[String]) -> bool {
    let host = extract_host_only(host_header).to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host == "127.0.0.1"
        || host == "::1"
        || host.ends_with(".localhost")
        || host.ends_with(".ts.net")
    {
        return true;
    }
    extra_hosts.iter().any(|h| h == "*" || h == &host)
}

fn origin_matches_host(origin: &str, host_header: Option<&str>) -> bool {
    let Some(host) = host_header else {
        return false;
    };
    let authority = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
        .map(|s| s.trim_end_matches('/'));
    let Some(authority) = authority else {
        return false;
    };
    if authority.eq_ignore_ascii_case(host.trim()) {
        return true;
    }
    // Same host with default port omitted (e.g. `https://memory.example.com` vs `memory.example.com:443`).
    let a_host = extract_host_only(authority);
    let h_host = extract_host_only(host);
    a_host.eq_ignore_ascii_case(h_host)
        && ((origin.starts_with("http://") && host.ends_with(":80"))
            || (origin.starts_with("https://") && host.ends_with(":443")))
}

async fn origin_host_cors_middleware(
    State(state): State<HttpState>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let headers = req.headers();

    // 1. Validate `Host` header against DNS rebinding.
    let host_str = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if let Some(host) = host_str {
        let extra_hosts = state.security.normalized_hosts();
        if !is_host_allowed(host, &extra_hosts) {
            return (
                StatusCode::FORBIDDEN,
                axum::Json(json!({ "error": "forbidden: host not allowed" })),
            )
                .into_response();
        }
    }

    // 2. Validate browser `Origin` header and serve CORS headers for allow-listed origins.
    let origin_raw = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut cors_allow_origin: Option<String> = None;
    if let Some(ref origin) = origin_raw {
        let origin_norm = origin.trim_end_matches('/').to_ascii_lowercase();
        let allowed_origins = state.security.normalized_origins();
        let explicit_allow = allowed_origins
            .iter()
            .any(|o| o == "*" || o == &origin_norm);
        let same_origin = origin_matches_host(origin, host_str);

        if !explicit_allow && !same_origin {
            return (
                StatusCode::FORBIDDEN,
                axum::Json(json!({ "error": "forbidden: origin not allowed" })),
            )
                .into_response();
        }
        if explicit_allow {
            cors_allow_origin = Some(origin.clone());
        }

        // Handle CORS preflight cleanly.
        if method == Method::OPTIONS {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            attach_cors_headers(&mut resp, cors_allow_origin.as_deref().or(Some(origin)));
            return resp;
        }

        // Reject browser simple-CORS non-JSON POST payloads on `/mcp` and `/api/*`.
        if method == Method::POST && (path == "/mcp" || path.starts_with("/api/")) {
            let is_json = headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("application/json"));
            if !is_json {
                return (
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    axum::Json(json!({ "error": "content-type must be application/json" })),
                )
                    .into_response();
            }
        }
    }

    let mut resp = next.run(req).await;
    if let Some(origin) = cors_allow_origin {
        attach_cors_headers(&mut resp, Some(&origin));
    }
    resp
}

fn attach_cors_headers(resp: &mut Response, origin: Option<&str>) {
    let headers = resp.headers_mut();
    if let Some(orig) = origin
        && let Ok(val) = HeaderValue::from_str(orig)
    {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Authorization, Content-Type, Mcp-Session-Id"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("Mcp-Session-Id"),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
}

async fn health_handler(State(state): State<HttpState>) -> impl IntoResponse {
    let mut health = state.health.clone();
    let enabled = if let Ok(guard) = state.server.try_lock() {
        if let Ok(live) = guard.engine().is_memory_enabled() {
            state.memory_enabled_cache.store(live, Ordering::Relaxed);
            live
        } else {
            state.memory_enabled_cache.load(Ordering::Relaxed)
        }
    } else {
        state.memory_enabled_cache.load(Ordering::Relaxed)
    };
    health.memory_enabled = enabled;
    (StatusCode::OK, axum::Json(health))
}

async fn metrics_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    (
        StatusCode::OK,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
        )],
        state.metrics.render_prometheus(),
    )
        .into_response()
}

async fn capabilities_handler() -> impl IntoResponse {
    let caps = opensecond_memory_sdk::DeploymentCapabilities::lite(env!("CARGO_PKG_VERSION"));
    (StatusCode::OK, axum::Json(caps))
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
