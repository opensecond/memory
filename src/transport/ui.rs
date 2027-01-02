//! Embedded standalone Web UI ("OpenSecond Memory Studio") and JSON API mounted alongside
//! `/mcp` and `/health` on the Streamable HTTP server.
//!
//! The page itself is a set of plain files under `src/transport/ui/`, embedded by `assets`.
//!
//! Every `/api/*` endpoint enforces the exact same Bearer token check (when `--token` is set)
//! and [`crate::space::AccessPolicy`] (`--space`, `--read-spaces`, `--write-space`, `--readonly`)
//! as `/mcp`.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::Instant;

use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::MemoryError;
use crate::pipeline::context::ModuleMode;
use crate::setup::{HttpAuth, SetupClient, SetupOptions, render_setup, stdio_command_line};
use crate::store::{MAX_LISTED_FACTS, MemoryEngine, now_unix_secs};
use crate::transport::http::{HttpState, check_auth, unauthorized};
use crate::transport::models_health::ConfiguredModelsSnapshot;
use crate::types::{
    AuthorityTier, ConceptEdgeView, ConceptNodeView, ConflictView, FactRecord, FeedbackOutcome,
    FeedbackRequest, ForgetRequest, GraphLinkRequest, IngestRequest, LessonRecord,
    LogLessonRequest, PlaybookOutcome, RecallRequest, RememberLinkInput, RememberRequest,
    RetentionItemView, RevisionHistoryEntry,
};

mod assets;
mod map;

/// How far back `GET /api/pulse` looks for memories that other apps just used.
const PULSE_WINDOW_SECS: i64 = 60;

/// Returns the Axum routes serving the standalone Web UI (`GET /`, `/assets/*`) and its JSON API
/// (`/api/*`).
pub(crate) fn ui_routes() -> Router<HttpState> {
    Router::new()
        .route("/", get(assets::index_handler))
        .route("/assets/{*path}", get(assets::asset_handler))
        .route("/api/overview", get(overview_handler))
        .route("/api/pulse", get(pulse_handler))
        .route("/api/map", get(map_handler))
        .route(
            "/api/facts",
            get(list_facts_handler).post(create_fact_handler),
        )
        .route("/api/facts/pin", post(pin_fact_handler))
        .route("/api/facts/revise", post(revise_fact_handler))
        .route("/api/facts/trail", get(fact_trail_handler))
        .route("/api/forget", post(forget_handler))
        .route("/api/recall", post(recall_handler))
        .route("/api/ingest", post(ingest_handler))
        .route("/api/graph", get(graph_handler))
        .route("/api/graph/link", post(graph_link_handler))
        .route("/api/graph/unlink", post(graph_unlink_handler))
        .route(
            "/api/lessons",
            get(list_lessons_handler).post(log_lesson_handler),
        )
        .route("/api/lessons/promote", post(promote_lesson_handler))
        .route("/api/lessons/drop", post(drop_lesson_handler))
        .route("/api/lessons/feedback", post(feedback_lesson_handler))
        .route("/api/lessons/match", post(match_playbooks_handler))
        .route("/api/lessons/forget", post(forget_lesson_handler))
        .route("/api/feedback", post(feedback_handler))
        .route("/api/feedback/stats", get(feedback_stats_handler))
        .route("/api/conflicts", get(conflicts_handler))
        .route("/api/conflicts/resolve", post(resolve_conflict_handler))
        .route("/api/history", get(history_handler))
        .route("/api/review", post(review_handler))
        .route("/api/modules", get(modules_handler))
        .route("/api/modules/mode", post(set_module_mode_handler))
        .route("/api/models/health", get(models_health_handler))
        .route("/api/rollups", get(rollups_handler))
        .route("/api/consolidate", post(consolidate_handler))
        .route("/api/setup", get(setup_handler))
        .route(
            "/api/switch",
            get(get_switch_handler).post(set_switch_handler),
        )
}

fn api_error(err: &MemoryError) -> Response {
    let status = match err {
        MemoryError::ReadOnly
        | MemoryError::SpaceForbidden { .. }
        | MemoryError::CrossSpaceDenied { .. }
        | MemoryError::PermissionDenied(_) => StatusCode::FORBIDDEN,
        MemoryError::MemoryOff => StatusCode::SERVICE_UNAVAILABLE,
        MemoryError::InvalidSpace(_) | MemoryError::InvalidInput(_) => StatusCode::BAD_REQUEST,
        MemoryError::Conflict(_) => StatusCode::CONFLICT,
        MemoryError::NotFound(_) => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, axum::Json(json!({ "error": err.to_string() }))).into_response()
}

fn resolve_query_spaces(
    engine: &MemoryEngine,
    requested: Option<&str>,
) -> Result<Vec<String>, MemoryError> {
    let trimmed = requested.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        None | Some("*") => engine.visible_spaces(),
        Some(sp) => Ok(vec![engine.policy().resolve_space(Some(sp))?]),
    }
}

#[derive(Debug, Deserialize, Default)]
struct SpaceQuery {
    space: Option<String>,
}

async fn overview_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let now = now_unix_secs();

    let spaces = match engine.list_spaces_at(now) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };
    let target_spaces = match resolve_query_spaces(engine, query.space.as_deref()) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };

    let mut total_active_facts = 0_usize;
    let mut total_concepts = 0_usize;
    let mut total_edges = 0_usize;
    let mut total_standing_lessons = 0_usize;
    let mut total_trial_lessons = 0_usize;
    let mut total_conflicts = 0_usize;
    let mut total_due = 0_usize;
    let mut fading_items: Vec<RetentionItemView> = Vec::new();
    let mut conflicts: Vec<ConflictView> = Vec::new();
    let mut trial_lessons: Vec<LessonRecord> = Vec::new();

    for sp in &target_spaces {
        if let Ok(st) = engine.stats_at(Some(sp), now) {
            total_active_facts += st.active_facts;
            total_concepts += st.concepts;
            total_edges += st.edges;
            total_standing_lessons += st.standing_lessons;
            total_trial_lessons += st.trial_lessons;
            total_conflicts += st.open_conflicts;
            total_due += st.health_due;
            for item in st.due_queue {
                if item.health == "due" || item.health == "fading" {
                    fading_items.push(item);
                }
            }
        }
        if let Ok(mut cs) = engine.open_conflicts(Some(sp)) {
            conflicts.append(&mut cs);
        }
        if let Ok(mut ls) = engine.lesson_list(Some(sp), Some("trial")) {
            trial_lessons.append(&mut ls);
        }
    }

    fading_items.sort_by(|a, b| {
        a.retrievability
            .unwrap_or(1.0)
            .total_cmp(&b.retrievability.unwrap_or(1.0))
    });
    fading_items.truncate(20);

    let manifest = engine.pipeline_manifest();
    let utility = engine
        .utility_stats(query.space.as_deref())
        .unwrap_or_default();
    let mut health = state.health.clone();
    let memory_enabled = match engine.is_memory_enabled() {
        Ok(live) => {
            state.memory_enabled_cache.store(live, Ordering::Relaxed);
            live
        }
        Err(err) => return api_error(&err),
    };
    health.memory_enabled = memory_enabled;
    let resp = json!({
        "health": health,
        "auth_required": state.auth_token.is_some(),
        "spaces": spaces,
        "utility": utility,
        "totals": {
            "spaces": target_spaces.len(),
            "active_facts": total_active_facts,
            "concepts": total_concepts,
            "edges": total_edges,
            "standing_lessons": total_standing_lessons,
            "trial_lessons": total_trial_lessons,
            "open_conflicts": total_conflicts,
            "due_items": total_due,
        },
        "attention": {
            "conflicts": conflicts,
            "fading_items": fading_items,
            "trial_lessons": trial_lessons,
        },
        "manifest": manifest,
    });
    (StatusCode::OK, axum::Json(resp)).into_response()
}

/// Lets an open page notice cheaply that something changed, and which memories were just used.
async fn pulse_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let used = engine.recalled_since(now_unix_secs() - PULSE_WINDOW_SECS, 24);
    let enabled = engine.is_memory_enabled();
    match engine
        .change_stamp()
        .and_then(|stamp| Ok((stamp, used?, enabled?)))
    {
        Ok((stamp, used, memory_enabled)) => {
            state
                .memory_enabled_cache
                .store(memory_enabled, Ordering::Relaxed);
            let used: Vec<Value> = used
                .into_iter()
                .map(|(id, at)| json!({ "id": id, "at": at }))
                .collect();
            (
                StatusCode::OK,
                axum::Json(json!({
                    "stamp": stamp,
                    "used": used,
                    "memory_enabled": memory_enabled,
                })),
            )
                .into_response()
        }
        Err(err) => api_error(&err),
    }
}

async fn map_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    match resolve_query_spaces(engine, query.space.as_deref())
        .and_then(|spaces| map::map_view(engine, &spaces, now_unix_secs()))
    {
        Ok(view) => (StatusCode::OK, axum::Json(view)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize, Default)]
struct FactsQuery {
    space: Option<String>,
    status: Option<String>,
    category: Option<String>,
    q: Option<String>,
    limit: Option<usize>,
}

/// A fact together with how well it is currently remembered.
#[derive(Debug, Serialize)]
struct FactCard {
    #[serde(flatten)]
    fact: FactRecord,
    #[serde(flatten)]
    strength: Option<Strength>,
}

#[derive(Debug, Serialize)]
struct Strength {
    retrievability: Option<f64>,
    health: String,
    stability_days: Option<f64>,
    review_count: u32,
    last_review_at: Option<i64>,
    next_due_at: Option<i64>,
}

async fn list_facts_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<FactsQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let target_spaces = match resolve_query_spaces(engine, query.space.as_deref()) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };
    let limit = query.limit.unwrap_or(200).clamp(1, MAX_LISTED_FACTS);
    let mut facts: Vec<FactRecord> = Vec::new();
    for sp in &target_spaces {
        match engine.list_facts(
            Some(sp),
            query.status.as_deref(),
            query.category.as_deref(),
            limit,
        ) {
            Ok(mut rows) => facts.append(&mut rows),
            Err(err) => return api_error(&err),
        }
    }
    if let Some(needle) = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let lower = needle.to_ascii_lowercase();
        facts.retain(|f| {
            f.title.to_ascii_lowercase().contains(&lower)
                || f.value.to_ascii_lowercase().contains(&lower)
                || f.subject.to_ascii_lowercase().contains(&lower)
                || f.category.to_ascii_lowercase().contains(&lower)
                || f.id.to_ascii_lowercase().contains(&lower)
                || f.tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(&lower))
        });
    }
    facts.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    facts.truncate(limit);

    let now = now_unix_secs();
    let mut strengths = BTreeMap::new();
    for sp in &target_spaces {
        match engine.retention_at(Some(sp), now) {
            Ok(items) => strengths.extend(items),
            Err(err) => return api_error(&err),
        }
    }
    let cards: Vec<FactCard> = facts
        .into_iter()
        .map(|fact| FactCard {
            strength: strengths.remove(&fact.id).map(|item| Strength {
                retrievability: item.retrievability,
                health: item.health,
                stability_days: item.stability_days,
                review_count: item.review_count,
                last_review_at: item.last_review_at,
                next_due_at: item.next_due_at,
            }),
            fact,
        })
        .collect();
    (StatusCode::OK, axum::Json(json!({ "facts": cards }))).into_response()
}

#[derive(Debug, Deserialize)]
struct CreateFactBody {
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
    #[serde(default)]
    links: Vec<RememberLinkInput>,
}

async fn create_fact_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<CreateFactBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    let engine = guard.engine_mut();
    match engine
        .remember(RememberRequest {
            space: body.space,
            subject: body.subject,
            attribute: body.attribute,
            value: body.value,
            title: body.title,
            category: body.category,
            authority: body.authority,
            source: body.source.or_else(|| Some("ui".to_owned())),
            evidence: body.evidence,
            tags: body.tags,
            pinned: body.pinned,
            valid_from: None,
            valid_until: None,
            links: body.links,
        })
        .await
    {
        Ok(receipt) => (StatusCode::CREATED, axum::Json(receipt)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct PinFactBody {
    space: Option<String>,
    fact_id: String,
    pinned: bool,
}

async fn pin_fact_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<PinFactBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard
        .engine_mut()
        .set_fact_pinned(body.space.as_deref(), &body.fact_id, body.pinned)
    {
        Ok(fact) => (StatusCode::OK, axum::Json(fact)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct ReviseFactBody {
    space: Option<String>,
    fact_id: String,
    value: String,
}

async fn revise_fact_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<ReviseFactBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard
        .engine_mut()
        .revise(body.space.as_deref(), &body.fact_id, &body.value)
        .await
    {
        Ok(receipt) => (StatusCode::OK, axum::Json(receipt)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct TrailQuery {
    space: Option<String>,
    fact_id: String,
}

async fn fact_trail_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<TrailQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    match guard
        .engine()
        .fact_trail(query.space.as_deref(), &query.fact_id)
    {
        Ok(trail) => (StatusCode::OK, axum::Json(trail)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct ForgetBody {
    space: Option<String>,
    fact_id: String,
    reason: Option<String>,
}

async fn forget_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<ForgetBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().forget_at(
        ForgetRequest {
            space: body.space,
            fact_id: body.fact_id,
            reason: body.reason.or_else(|| Some("forgotten via UI".to_owned())),
        },
        now_unix_secs(),
    ) {
        Ok(receipt) => (StatusCode::OK, axum::Json(receipt)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct RecallBody {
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

async fn recall_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<RecallBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let start = Instant::now();
    let mut guard = state.server.lock().await;
    let res = guard
        .engine_mut()
        .recall(RecallRequest {
            space: body.space,
            spaces: body.spaces,
            active_space: body.active_space,
            query: body.query,
            limit: body.limit,
            include_superseded: body.include_superseded,
            reinforce: body.reinforce.or(Some(false)),
            graph_hops: body.graph_hops,
        })
        .await;
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    match res {
        Ok(resp) => {
            let mut val = serde_json::to_value(resp).unwrap_or_else(|_| json!({}));
            if let Some(obj) = val.as_object_mut() {
                obj.insert("elapsed_ms".to_owned(), json!(elapsed_ms));
            }
            (StatusCode::OK, axum::Json(val)).into_response()
        }
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct IngestBody {
    space: Option<String>,
    text: String,
    source: Option<String>,
    category: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

async fn ingest_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<IngestBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    let engine = guard.engine_mut();
    let extractor = engine.http_extractor().cloned();
    match engine
        .ingest_text(
            IngestRequest {
                space: body.space,
                text: body.text,
                source: body.source.or_else(|| Some("ui:ingest".to_owned())),
                session_date: None,
                category: body.category,
                authority: None,
                dry_run: body.dry_run,
            },
            extractor.as_ref(),
        )
        .await
    {
        Ok(receipt) => (StatusCode::OK, axum::Json(receipt)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize, Default)]
struct GraphQuery {
    space: Option<String>,
    concept: Option<String>,
    hops: Option<usize>,
}

#[derive(Debug, Serialize)]
struct EnrichedGraphNode {
    #[serde(flatten)]
    node: ConceptNodeView,
    category: String,
    pinned: bool,
    value: Option<String>,
    authority: Option<String>,
    source: Option<String>,
    slot_key: Option<String>,
}

async fn graph_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<GraphQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let now = now_unix_secs();
    let target_spaces = match resolve_query_spaces(engine, query.space.as_deref()) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };
    let hops = query.hops.unwrap_or(2).clamp(1, 4);

    let mut nodes: Vec<EnrichedGraphNode> = Vec::new();
    let mut edges: Vec<ConceptEdgeView> = Vec::new();
    let mut has_cycle = false;

    for sp in &target_spaces {
        let Ok(view) = engine.graph_inspect_at(Some(sp), query.concept.as_deref(), hops, now)
        else {
            continue;
        };
        has_cycle |= view.has_prerequisite_cycle;
        let fact_map: BTreeMap<String, FactRecord> = engine
            .list_facts(Some(sp), Some("active"), None, 500)
            .unwrap_or_default()
            .into_iter()
            .map(|f| (f.id.clone(), f))
            .collect();
        for node in view.nodes {
            let fact = node
                .fact_id
                .as_deref()
                .and_then(|fid| fact_map.get(fid))
                .or_else(|| fact_map.get(&node.concept_id));
            nodes.push(EnrichedGraphNode {
                category: fact.map_or_else(|| "concept".to_owned(), |f| f.category.clone()),
                pinned: fact.is_some_and(|f| f.pinned),
                value: fact.map(|f| f.value.clone()),
                authority: fact.map(|f| f.authority.as_str().to_owned()),
                source: fact.map(|f| f.source.clone()),
                slot_key: fact.map(|f| f.slot_key.clone()),
                node,
            });
        }
        edges.extend(view.edges);
    }

    (
        StatusCode::OK,
        axum::Json(json!({
            "spaces": target_spaces,
            "nodes": nodes,
            "edges": edges,
            "has_prerequisite_cycle": has_cycle,
        })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct GraphLinkBody {
    space: Option<String>,
    from: String,
    to: String,
    kind: String,
    weight: Option<f64>,
    rationale: Option<String>,
}

async fn graph_link_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<GraphLinkBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().graph_link_at(
        GraphLinkRequest {
            space: body.space,
            from: body.from,
            to: body.to,
            kind: body.kind,
            weight: body.weight,
            rationale: body.rationale,
            from_title: None,
            to_title: None,
        },
        now_unix_secs(),
    ) {
        Ok(edge) => (StatusCode::CREATED, axum::Json(edge)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct GraphUnlinkBody {
    space: Option<String>,
    from: String,
    to: String,
    kind: String,
}

async fn graph_unlink_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<GraphUnlinkBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard
        .engine_mut()
        .graph_unlink(body.space.as_deref(), &body.from, &body.to, &body.kind)
    {
        Ok(removed) => (StatusCode::OK, axum::Json(json!({ "removed": removed }))).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize, Default)]
struct LessonsQuery {
    space: Option<String>,
    status: Option<String>,
}

async fn list_lessons_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<LessonsQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let target_spaces = match resolve_query_spaces(engine, query.space.as_deref()) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };
    let mut lessons = Vec::new();
    for sp in &target_spaces {
        match engine.lesson_list(Some(sp), query.status.as_deref()) {
            Ok(mut rows) => lessons.append(&mut rows),
            Err(err) => return api_error(&err),
        }
    }
    lessons.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
    (StatusCode::OK, axum::Json(json!({ "lessons": lessons }))).into_response()
}

#[derive(Debug, Deserialize)]
struct LogLessonBody {
    space: Option<String>,
    rule: String,
    said: Option<String>,
    wrong: Option<String>,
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
}

async fn log_lesson_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<LogLessonBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().lesson_log_at(
        LogLessonRequest {
            space: body.space,
            rule: body.rule,
            said: body.said,
            wrong: body.wrong,
            source: Some("ui".to_owned()),
            standing: body.standing,
            trigger_signature: body.trigger_signature,
            environment_tags: body.environment_tags,
            verified_steps: body.verified_steps,
            anti_patterns: body.anti_patterns,
            source_fact_id: body.source_fact_id,
        },
        now_unix_secs(),
    ) {
        Ok(rec) => (StatusCode::CREATED, axum::Json(rec)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct LessonActionBody {
    space: Option<String>,
    lesson_id: i64,
    rule: Option<String>,
}

async fn promote_lesson_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<LessonActionBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().lesson_promote_at(
        body.space.as_deref(),
        body.lesson_id,
        body.rule.as_deref(),
        now_unix_secs(),
    ) {
        Ok(rec) => (StatusCode::OK, axum::Json(rec)).into_response(),
        Err(err) => api_error(&err),
    }
}

async fn drop_lesson_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<LessonActionBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard
        .engine_mut()
        .lesson_drop_at(body.space.as_deref(), body.lesson_id, now_unix_secs())
    {
        Ok(rec) => (StatusCode::OK, axum::Json(rec)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct LessonFeedbackBody {
    space: Option<String>,
    lesson_id: i64,
    outcome: String,
    note: Option<String>,
}

async fn feedback_lesson_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<LessonFeedbackBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let outcome: PlaybookOutcome = match body.outcome.parse() {
        Ok(v) => v,
        Err(err) => return api_error(&MemoryError::InvalidInput(err)),
    };
    let mut guard = state.server.lock().await;
    match guard.engine_mut().lesson_feedback_at(
        body.space.as_deref(),
        body.lesson_id,
        outcome,
        body.note.as_deref(),
        now_unix_secs(),
    ) {
        Ok(rec) => (StatusCode::OK, axum::Json(rec)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct MatchPlaybooksBody {
    space: Option<String>,
    #[serde(default)]
    spaces: Vec<String>,
    query: String,
    #[serde(default)]
    environment_tags: Vec<String>,
    limit: Option<usize>,
}

async fn match_playbooks_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<MatchPlaybooksBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    match guard.engine().match_playbooks(
        body.space.as_deref(),
        &body.spaces,
        &body.query,
        &body.environment_tags,
        body.limit.unwrap_or(5),
    ) {
        Ok(matches) => (StatusCode::OK, axum::Json(json!({ "matches": matches }))).into_response(),
        Err(err) => api_error(&err),
    }
}

async fn forget_lesson_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<LessonActionBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().lesson_forget_at(
        body.space.as_deref(),
        body.lesson_id,
        now_unix_secs(),
    ) {
        Ok(rec) => (StatusCode::OK, axum::Json(rec)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize)]
struct FeedbackBody {
    space: Option<String>,
    fact_ids: Vec<String>,
    outcome: String,
    reason: Option<String>,
    replacement_value: Option<String>,
    query: Option<String>,
}

async fn feedback_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<FeedbackBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let outcome: FeedbackOutcome = match body.outcome.parse() {
        Ok(v) => v,
        Err(err) => return api_error(&MemoryError::InvalidInput(err)),
    };
    let mut guard = state.server.lock().await;
    match guard.engine().is_memory_enabled() {
        Ok(true) => {}
        Ok(false) => return api_error(&MemoryError::MemoryOff),
        Err(err) => return api_error(&err),
    }
    match guard.engine_mut().record_feedback_at(
        FeedbackRequest {
            space: body.space,
            fact_ids: body.fact_ids,
            outcome,
            reason: body.reason,
            replacement_value: body.replacement_value,
            query: body.query,
        },
        now_unix_secs(),
    ) {
        Ok(receipt) => (StatusCode::OK, axum::Json(receipt)).into_response(),
        Err(err) => api_error(&err),
    }
}

async fn feedback_stats_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    match guard.engine().utility_stats(query.space.as_deref()) {
        Ok(utility) => (StatusCode::OK, axum::Json(utility)).into_response(),
        Err(err) => api_error(&err),
    }
}

async fn conflicts_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let target_spaces = match resolve_query_spaces(engine, query.space.as_deref()) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };
    let mut conflicts = Vec::new();
    for sp in &target_spaces {
        if let Ok(mut rows) = engine.open_conflicts(Some(sp)) {
            conflicts.append(&mut rows);
        }
    }
    (
        StatusCode::OK,
        axum::Json(json!({ "conflicts": conflicts })),
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
struct ResolveConflictBody {
    space: Option<String>,
    conflict_id: String,
    claim_id: String,
    note: Option<String>,
}

async fn resolve_conflict_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<ResolveConflictBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().resolve_conflict_at(
        body.space.as_deref(),
        &body.conflict_id,
        &body.claim_id,
        body.note.as_deref(),
        now_unix_secs(),
    ) {
        Ok(entry) => (StatusCode::OK, axum::Json(entry)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize, Default)]
struct HistoryQuery {
    space: Option<String>,
    limit: Option<usize>,
}

/// One revision receipt with the title of the memory it is about.
#[derive(Debug, Serialize)]
struct HistoryRow {
    #[serde(flatten)]
    entry: RevisionHistoryEntry,
    title: Option<String>,
}

async fn history_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<HistoryQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let target_spaces = match resolve_query_spaces(engine, query.space.as_deref()) {
        Ok(s) => s,
        Err(err) => return api_error(&err),
    };
    let limit = query.limit.unwrap_or(100).clamp(1, 300);
    let mut history: Vec<RevisionHistoryEntry> = Vec::new();
    for sp in &target_spaces {
        if let Ok(mut rows) = engine.revision_history(Some(sp), None, limit) {
            history.append(&mut rows);
        }
    }
    history.sort_by_key(|a| std::cmp::Reverse(a.at_secs));
    history.truncate(limit);
    let rows: Vec<HistoryRow> = history
        .into_iter()
        .map(|entry| {
            let title = entry
                .fact_id
                .as_deref()
                .and_then(|id| engine.fact_title(Some(&entry.space), id).ok().flatten());
            HistoryRow { entry, title }
        })
        .collect();
    (StatusCode::OK, axum::Json(json!({ "history": rows }))).into_response()
}

#[derive(Debug, Deserialize)]
struct ReviewBody {
    space: Option<String>,
    item_id: String,
    outcome: String,
}

async fn review_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<ReviewBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard.engine_mut().review_item_at(
        body.space.as_deref(),
        &body.item_id,
        &body.outcome,
        None,
        now_unix_secs(),
    ) {
        Ok(rec) => (StatusCode::OK, axum::Json(rec)).into_response(),
        Err(err) => api_error(&err),
    }
}

async fn modules_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    let engine = guard.engine();
    let utility = engine.utility_stats(None).unwrap_or_default();
    (
        StatusCode::OK,
        axum::Json(json!({
            "health": state.health,
            "utility": utility,
            "manifest": engine.pipeline_manifest(),
        })),
    )
        .into_response()
}

async fn models_health_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let snapshot = {
        let guard = state.server.lock().await;
        ConfiguredModelsSnapshot::from_engine(guard.engine())
    };
    let report = snapshot.probe().await;
    (StatusCode::OK, axum::Json(report)).into_response()
}

#[derive(Debug, Deserialize)]
struct ModuleModeBody {
    module_id: String,
    mode: ModuleMode,
}

async fn set_module_mode_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<ModuleModeBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    if let Err(err) = guard.engine().policy().check_write() {
        return api_error(&err);
    }
    let id = body.module_id.trim();
    if id.is_empty() {
        return api_error(&MemoryError::InvalidInput(
            "module_id cannot be empty".to_owned(),
        ));
    }
    guard.engine_mut().set_module_mode(id, body.mode);
    let manifest = guard.engine().pipeline_manifest();
    (
        StatusCode::OK,
        axum::Json(json!({ "module_id": id, "mode": body.mode, "manifest": manifest })),
    )
        .into_response()
}

async fn rollups_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    Query(query): Query<SpaceQuery>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    match guard.engine().list_rollups(query.space.as_deref(), None) {
        Ok(view) => (StatusCode::OK, axum::Json(view)).into_response(),
        Err(err) => api_error(&err),
    }
}

#[derive(Debug, Deserialize, Default)]
struct ConsolidateBody {
    space: Option<String>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default = "default_true")]
    include_rollups: bool,
}

const fn default_true() -> bool {
    true
}

async fn consolidate_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<ConsolidateBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let mut guard = state.server.lock().await;
    match guard
        .engine_mut()
        .consolidate_space_async(body.space.as_deref(), body.dry_run, body.include_rollups)
        .await
    {
        Ok(report) => (StatusCode::OK, axum::Json(report)).into_response(),
        Err(err) => api_error(&err),
    }
}

async fn setup_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|h| !h.trim().is_empty())
        .unwrap_or("127.0.0.1:8742");
    let http_url = format!("http://{host}/mcp");
    // With `ui` this address is gone as soon as somebody closes it, and every app connected to it
    // would lose its memory. There, each app starts the program itself.
    let own = state.connect.as_deref();
    let opts = own.cloned().unwrap_or_else(|| SetupOptions {
        binary: "opensecond-memory".to_owned(),
        http_url: Some(http_url.clone()),
        http_auth: if state.auth_token.is_some() {
            HttpAuth::Bearer
        } else {
            HttpAuth::Open
        },
        ..SetupOptions::default()
    });
    let clients = [
        ("claude", "Claude Code", SetupClient::Claude),
        ("codex", "Codex", SetupClient::Codex),
        ("cursor", "Cursor", SetupClient::Cursor),
        ("zed", "Zed", SetupClient::Zed),
        ("t3code", "T3 Code", SetupClient::T3code),
        ("agy", "Antigravity", SetupClient::Agy),
    ];
    let snippets: Vec<Value> = clients
        .into_iter()
        .map(|(id, label, client)| {
            let rendered = render_setup(client, &opts);
            json!({
                "id": id,
                "label": label,
                "snippet": rendered.snippet,
                "hint": rendered.hint,
            })
        })
        .collect();
    let mut body = json!({ "mcp_url": http_url, "clients": snippets });
    if let Some(own) = own {
        body["command"] = json!(stdio_command_line(own));
    }
    (StatusCode::OK, axum::Json(body)).into_response()
}

#[derive(Debug, Deserialize)]
struct SwitchBody {
    enabled: bool,
}

async fn get_switch_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    match guard.engine().is_memory_enabled() {
        Ok(enabled) => {
            state.memory_enabled_cache.store(enabled, Ordering::Relaxed);
            (StatusCode::OK, axum::Json(json!({ "enabled": enabled }))).into_response()
        }
        Err(err) => api_error(&err),
    }
}

async fn set_switch_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<SwitchBody>,
) -> Response {
    if !check_auth(&headers, state.auth_token.as_ref()) {
        return unauthorized();
    }
    let guard = state.server.lock().await;
    match guard.engine().set_memory_enabled(body.enabled) {
        Ok(enabled) => {
            state.memory_enabled_cache.store(enabled, Ordering::Relaxed);
            (StatusCode::OK, axum::Json(json!({ "enabled": enabled }))).into_response()
        }
        Err(err) => api_error(&err),
    }
}
