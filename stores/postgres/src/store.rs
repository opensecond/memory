//! Feature-gated PostgreSQL + `pgvector` storage backend (`--features postgres`).
//!
//! Provides strict `Space`-scoped persistence, full-text search (`websearch_to_tsquery` +
//! `ts_rank_cd`), cosine-distance vector recall (`pgvector` `<=>`), Reciprocal Rank Fusion
//! hybrid search, append-only belief superseding, and mandatory tombstone scrubbing on forget.

use std::collections::BTreeMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sqlx::postgres::{PgPoolOptions, PgRow};
use sqlx::types::Json;
use sqlx::{AssertSqlSafe, PgPool, Row};

use crate::schema::{
    DEFAULT_SCHEMA, format_vector_literal, migration_statements, quote_ident, validate_schema_name,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::space::normalize_space;
use opensecond_memory_sdk::types::{FactStatus, FactUtilityStats, FeedbackOutcome};

/// Default Reciprocal Rank Fusion smoothing constant (`k`).
pub const DEFAULT_RRF_K: f64 = 60.0;

/// Hard upper bound applied to SQL `LIMIT` clauses for read/search methods.
pub const MAX_SEARCH_LIMIT: usize = 200;

/// Multiplier controlling per-channel candidate pool size during hybrid RRF fusion.
const RRF_CANDIDATE_MULTIPLIER: usize = 3;

/// Hard cap on per-channel candidate count during hybrid RRF fusion.
const MAX_RRF_CANDIDATES: usize = 300;

/// Process-local monotonic counter for collision-free generated memory IDs.
static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn generate_memory_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |d| d.as_nanos());
    let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("mem_{nanos}_{seq}")
}

fn clamp_limit(limit: usize) -> Option<i64> {
    if limit == 0 {
        return None;
    }
    let clamped = limit.min(MAX_SEARCH_LIMIT);
    Some(i64::try_from(clamped).unwrap_or(i64::MAX))
}

fn candidate_limit(limit: usize) -> usize {
    limit
        .saturating_mul(RRF_CANDIDATE_MULTIPLIER)
        .clamp(limit, MAX_RRF_CANDIDATES)
}

/// Optional directed entity or concept edge inserted alongside a memory record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostgresEdgeInput {
    /// Target entity or memory identifier inside the same `Space`.
    pub to_id: String,
    /// Relationship label (for example `mentions`, `requires`, `about`, `relates`).
    pub kind: String,
    /// Edge weight (`0.0..=10.0`).
    pub weight: f64,
    /// Arbitrary JSON metadata attached to the edge.
    pub metadata: serde_json::Value,
}

impl PostgresEdgeInput {
    /// Constructs a new edge input with unit weight and empty metadata.
    pub fn new(to_id: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            to_id: to_id.into(),
            kind: kind.into(),
            weight: 1.0,
            metadata: serde_json::json!({}),
        }
    }

    /// Sets the edge weight (builder style).
    #[must_use]
    pub const fn with_weight(mut self, weight: f64) -> Self {
        self.weight = weight;
        self
    }

    /// Sets edge metadata JSON (builder style).
    #[must_use]
    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = metadata;
        self
    }
}

/// Request payload for inserting a `Space`-scoped memory into PostgreSQL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostgresRememberRequest {
    /// Optional caller-supplied memory ID; generated automatically when `None`.
    pub id: Option<String>,
    /// Owning `Space` identifier (normalized and validated).
    pub space_id: String,
    /// Memory body text indexed into `tsvector` and returned on recall.
    pub content: String,
    /// Memory kind tag (for example `fact`, `episode`, `preference`).
    pub kind: String,
    /// Confidence score in `0.0..=1.0`.
    pub confidence: f64,
    /// Valid-time start (Unix seconds); defaults to current time when `None`.
    pub valid_from: Option<i64>,
    /// Optional valid-time end (Unix seconds).
    pub ended_at: Option<i64>,
    /// Arbitrary JSONB metadata (optional `title` and `subject` fields are indexed into `ts`).
    pub metadata: serde_json::Value,
    /// Optional FSRS stability value.
    pub fsrs_stability: Option<f64>,
    /// Optional FSRS difficulty value.
    pub fsrs_difficulty: Option<f64>,
    /// Optional dense embedding vector persisted in the `pgvector` column.
    pub embedding: Option<Vec<f32>>,
    /// Optional `Space`-scoped entity or concept links created in the same transaction.
    #[serde(default)]
    pub edges: Vec<PostgresEdgeInput>,
}

impl Default for PostgresRememberRequest {
    fn default() -> Self {
        Self {
            id: None,
            space_id: String::new(),
            content: String::new(),
            kind: "fact".to_owned(),
            confidence: 1.0,
            valid_from: None,
            ended_at: None,
            metadata: serde_json::json!({}),
            fsrs_stability: None,
            fsrs_difficulty: None,
            embedding: None,
            edges: Vec::new(),
        }
    }
}

impl PostgresRememberRequest {
    /// Creates a new memory request with default `kind = "fact"` and `confidence = 1.0`.
    pub fn new(space_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            space_id: space_id.into(),
            content: content.into(),
            ..Self::default()
        }
    }

    /// Sets an explicit memory ID (builder style).
    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Sets the memory kind (builder style).
    #[must_use]
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = kind.into();
        self
    }

    /// Sets the confidence score in `0.0..=1.0` (builder style).
    #[must_use]
    pub const fn with_confidence(mut self, confidence: f64) -> Self {
        self.confidence = confidence;
        self
    }

    /// Sets the JSONB metadata payload (builder style).
    #[must_use]
    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = metadata;
        self
    }

    /// Sets the optional dense embedding vector (builder style).
    #[must_use]
    pub fn with_embedding(mut self, embedding: Vec<f32>) -> Self {
        self.embedding = Some(embedding);
        self
    }

    /// Sets the `Space`-scoped edges to persist alongside this memory (builder style).
    #[must_use]
    pub fn with_edges(mut self, edges: Vec<PostgresEdgeInput>) -> Self {
        self.edges = edges;
        self
    }
}

/// Persisted memory record retrieved from PostgreSQL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostgresMemoryRecord {
    /// Stable memory identifier.
    pub id: String,
    /// Owning `Space` identifier.
    pub space_id: String,
    /// Memory content text.
    pub content: String,
    /// Memory kind label.
    pub kind: String,
    /// Lifecycle status (`active`, `superseded`, `contested`, `retracted`, `held`).
    pub status: FactStatus,
    /// Confidence score in `0.0..=1.0`.
    pub confidence: f64,
    /// Valid-time start (Unix seconds).
    pub valid_from: i64,
    /// Optional valid-time end (Unix seconds).
    pub ended_at: Option<i64>,
    /// Replacement memory ID when superseded.
    pub superseded_by: Option<String>,
    /// JSONB metadata payload.
    pub metadata: serde_json::Value,
    /// Optional FSRS stability value.
    pub fsrs_stability: Option<f64>,
    /// Optional FSRS difficulty value.
    pub fsrs_difficulty: Option<f64>,
    /// `true` when an embedding vector is stored in the `pgvector` column.
    pub has_embedding: bool,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
    /// Last modification timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Ranked recall hit returned by PostgreSQL full-text, vector, or hybrid search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostgresSearchHit {
    /// Matched active memory record.
    pub memory: PostgresMemoryRecord,
    /// Final combined ranking score (higher is better).
    pub score: f64,
    /// Raw PostgreSQL `ts_rank_cd` score when matched lexically.
    pub fts_score: Option<f64>,
    /// Cosine similarity (`1.0 - cosine_distance`) when matched via `pgvector`.
    pub vector_score: Option<f64>,
}

/// Persisted `Space`-scoped directed edge record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PostgresEdgeRecord {
    /// Owning `Space` identifier.
    pub space_id: String,
    /// Source memory identifier.
    pub from_id: String,
    /// Target memory or entity identifier.
    pub to_id: String,
    /// Relationship kind label.
    pub kind: String,
    /// Edge weight.
    pub weight: f64,
    /// JSONB metadata payload.
    pub metadata: serde_json::Value,
    /// Creation timestamp (Unix seconds).
    pub created_at: i64,
}

/// Mandatory tombstone audit record written when a memory is forgotten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostgresTombstoneRecord {
    /// Owning `Space` identifier.
    pub space_id: String,
    /// Forgotten memory identifier.
    pub memory_id: String,
    /// Optional caller-supplied reason for deletion.
    pub reason: Option<String>,
    /// Unix timestamp (seconds) when the tombstone was recorded and data scrubbed.
    pub forgotten_at: i64,
}

/// Async PostgreSQL + `pgvector` memory store with configurable schema isolation.
#[derive(Debug, Clone)]
pub struct PostgresMemoryStore {
    pool: PgPool,
    schema: String,
    quoted_schema: String,
}

impl PostgresMemoryStore {
    /// Wraps an existing `PgPool` targeting the default `"public"` schema.
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            schema: DEFAULT_SCHEMA.to_owned(),
            quoted_schema: format!("\"{DEFAULT_SCHEMA}\""),
        }
    }

    /// Wraps an existing `PgPool` targeting a validated custom schema name.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `schema` does not match `^[a-z_][a-z0-9_]{0,62}$`.
    pub fn with_schema(pool: PgPool, schema: &str) -> Result<Self, MemoryError> {
        let valid = validate_schema_name(schema)?;
        let quoted_schema = quote_ident(&valid)?;
        Ok(Self {
            pool,
            schema: valid,
            quoted_schema,
        })
    }

    /// Connects to `database_url` and returns a store targeting the `"public"` schema.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Storage`] if establishing the PostgreSQL pool fails.
    pub async fn connect(database_url: &str) -> Result<Self, MemoryError> {
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect(database_url)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(Self::new(pool))
    }

    /// Connects to `database_url` and returns a store targeting a validated custom schema.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on invalid schema name or [`MemoryError::Storage`]
    /// if connecting to PostgreSQL fails.
    pub async fn connect_with_schema(
        database_url: &str,
        schema: &str,
    ) -> Result<Self, MemoryError> {
        let valid = validate_schema_name(schema)?;
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .connect(database_url)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Self::with_schema(pool, &valid)
    }

    /// Returns the validated schema name configured on this store.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// Borrows the underlying `sqlx::PgPool`.
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Applies idempotent DDL migrations creating the `vector` extension, optional schema,
    /// `memories`, `memory_tombstones`, and `memory_edges` tables plus indexes.
    ///
    /// Uses a transaction-scoped PostgreSQL advisory lock so concurrent startups racing on
    /// `CREATE EXTENSION IF NOT EXISTS vector` or `CREATE SCHEMA IF NOT EXISTS` cannot hit
    /// catalog unique-constraint errors.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if schema validation fails or
    /// [`MemoryError::Storage`] if any DDL statement fails.
    pub async fn migrate(&self) -> Result<(), MemoryError> {
        /// Fixed advisory lock key serializing concurrent schema/extension bootstrap.
        const MIGRATE_LOCK_KEY: i64 = 0x6f70_656e_5f6d_656d; // "open_mem"

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(MIGRATE_LOCK_KEY)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        for stmt in migration_statements(&self.schema)? {
            // Schema name is validated against ^[a-z_][a-z0-9_]{0,62}$ and double-quoted.
            sqlx::query(AssertSqlSafe(stmt))
                .execute(&mut *tx)
                .await
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
        }
        tx.commit()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }

    /// Inserts a `Space`-scoped memory with optional `pgvector` embedding and edges.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`], [`MemoryError::InvalidInput`], or
    /// [`MemoryError::Storage`].
    #[allow(clippy::too_many_lines)]
    pub async fn remember(
        &self,
        req: PostgresRememberRequest,
    ) -> Result<PostgresMemoryRecord, MemoryError> {
        let space_id = normalize_space(&req.space_id)?;
        let content = req.content.trim().to_owned();
        if content.is_empty() {
            return Err(MemoryError::InvalidInput(
                "memory content cannot be empty".to_owned(),
            ));
        }
        let kind = req.kind.trim().to_owned();
        if kind.is_empty() {
            return Err(MemoryError::InvalidInput(
                "memory kind cannot be empty".to_owned(),
            ));
        }
        if !req.confidence.is_finite() || !(0.0..=1.0).contains(&req.confidence) {
            return Err(MemoryError::InvalidInput(
                "confidence must be finite and within 0.0..=1.0".to_owned(),
            ));
        }
        let id = match req.id {
            Some(explicit) => {
                let trimmed = explicit.trim();
                if trimmed.is_empty() {
                    return Err(MemoryError::InvalidInput(
                        "memory id cannot be empty".to_owned(),
                    ));
                }
                trimmed.to_owned()
            }
            None => generate_memory_id(),
        };

        let embedding_literal = match req.embedding.as_deref() {
            Some(vec) => Some(format_vector_literal(vec)?),
            None => None,
        };

        let mut validated_edges = Vec::with_capacity(req.edges.len());
        for edge in req.edges {
            let to_id = edge.to_id.trim().to_owned();
            if to_id.is_empty() {
                return Err(MemoryError::InvalidInput(
                    "edge target id cannot be empty".to_owned(),
                ));
            }
            let edge_kind = edge.kind.trim().to_owned();
            if edge_kind.is_empty() {
                return Err(MemoryError::InvalidInput(
                    "edge kind cannot be empty".to_owned(),
                ));
            }
            if !edge.weight.is_finite() || !(0.0..=10.0).contains(&edge.weight) {
                return Err(MemoryError::InvalidInput(
                    "edge weight must be finite and within 0.0..=10.0".to_owned(),
                ));
            }
            validated_edges.push((to_id, edge_kind, edge.weight, edge.metadata));
        }

        let now = now_unix_secs();
        let valid_from = req.valid_from.unwrap_or(now);
        let q = &self.quoted_schema;

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let insert_sql = format!(
            "INSERT INTO {q}.memories (
                id, space_id, content, kind, status, confidence,
                valid_from, ended_at, superseded_by, metadata,
                fsrs_stability, fsrs_difficulty, embedding,
                created_at, updated_at
             ) VALUES (
                $1, $2, $3, $4, 'active', $5,
                $6, $7, NULL, $8,
                $9, $10, $11::vector,
                $12, $12
             )
             RETURNING id, space_id, content, kind, status, confidence,
                       valid_from, ended_at, superseded_by, metadata,
                       fsrs_stability, fsrs_difficulty,
                       (embedding IS NOT NULL) AS has_embedding,
                       created_at, updated_at"
        );

        let row = sqlx::query(AssertSqlSafe(insert_sql))
            .bind(&id)
            .bind(&space_id)
            .bind(&content)
            .bind(&kind)
            .bind(req.confidence)
            .bind(valid_from)
            .bind(req.ended_at)
            .bind(Json(req.metadata))
            .bind(req.fsrs_stability)
            .bind(req.fsrs_difficulty)
            .bind(embedding_literal)
            .bind(now)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let edge_sql = format!(
            "INSERT INTO {q}.memory_edges (
                space_id, from_id, to_id, kind, weight, metadata, created_at
             ) VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (space_id, from_id, to_id, kind) DO UPDATE
                SET weight = EXCLUDED.weight,
                    metadata = EXCLUDED.metadata"
        );

        for (to_id, edge_kind, weight, metadata) in validated_edges {
            sqlx::query(AssertSqlSafe(edge_sql.as_str()))
                .bind(&space_id)
                .bind(&id)
                .bind(&to_id)
                .bind(&edge_kind)
                .bind(weight)
                .bind(Json(metadata))
                .bind(now)
                .execute(&mut *tx)
                .await
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
        }

        tx.commit()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        row_to_memory(&row)
    }

    /// Retrieves a single memory strictly scoped to `space`.
    ///
    /// Never returns a record owned by a different `Space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn get(
        &self,
        space: &str,
        id: &str,
    ) -> Result<Option<PostgresMemoryRecord>, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT id, space_id, content, kind, status, confidence,
                    valid_from, ended_at, superseded_by, metadata,
                    fsrs_stability, fsrs_difficulty,
                    (embedding IS NOT NULL) AS has_embedding,
                    created_at, updated_at
             FROM {q}.memories
             WHERE space_id = $1 AND id = $2"
        );
        let row = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        row.as_ref().map(row_to_memory).transpose()
    }

    /// Performs PostgreSQL full-text search using `websearch_to_tsquery` and `ts_rank_cd`
    /// inside `space` with a hard SQL `LIMIT` cap.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn search_fts(
        &self,
        space: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<PostgresSearchHit>, MemoryError> {
        let space_id = normalize_space(space)?;
        let trimmed = query.trim();
        let Some(sql_limit) = clamp_limit(limit) else {
            return Ok(Vec::new());
        };
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT id, space_id, content, kind, status, confidence,
                    valid_from, ended_at, superseded_by, metadata,
                    fsrs_stability, fsrs_difficulty,
                    (embedding IS NOT NULL) AS has_embedding,
                    created_at, updated_at,
                    ts_rank_cd(ts, websearch_to_tsquery('english', $2))::DOUBLE PRECISION AS fts_score
             FROM {q}.memories
             WHERE space_id = $1
               AND status = 'active'
               AND ts @@ websearch_to_tsquery('english', $2)
             ORDER BY fts_score DESC, updated_at DESC, id ASC
             LIMIT $3"
        );

        let rows = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .bind(trimmed)
            .bind(sql_limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let mut hits = Vec::with_capacity(rows.len());
        for row in &rows {
            let memory = row_to_memory(row)?;
            let fts_score: f64 = row
                .try_get("fts_score")
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
            hits.push(PostgresSearchHit {
                memory,
                score: fts_score,
                fts_score: Some(fts_score),
                vector_score: None,
            });
        }
        Ok(hits)
    }

    /// Performs `pgvector` cosine-distance recall (`<=>`) strictly scoped to `space`
    /// with a hard SQL `LIMIT` cap.
    ///
    /// Only rows with matching embedding dimensionality are compared so mixed-dimension
    /// writes cannot fail queries.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`], [`MemoryError::InvalidInput`], or
    /// [`MemoryError::Storage`].
    pub async fn search_vector(
        &self,
        space: &str,
        query_embedding: &[f32],
        limit: usize,
    ) -> Result<Vec<PostgresSearchHit>, MemoryError> {
        let space_id = normalize_space(space)?;
        let Some(sql_limit) = clamp_limit(limit) else {
            return Ok(Vec::new());
        };
        let literal = format_vector_literal(query_embedding)?;
        let dims = i32::try_from(query_embedding.len()).map_err(|_| {
            MemoryError::InvalidInput("embedding dimension exceeds PostgreSQL limit".to_owned())
        })?;

        let q = &self.quoted_schema;
        let sql = format!(
            "WITH matched AS (
                SELECT id, space_id, content, kind, status, confidence,
                       valid_from, ended_at, superseded_by, metadata,
                       fsrs_stability, fsrs_difficulty,
                       (embedding IS NOT NULL) AS has_embedding,
                       created_at, updated_at,
                       embedding
                FROM {q}.memories
                WHERE space_id = $1
                  AND status = 'active'
                  AND embedding IS NOT NULL
                  AND vector_dims(embedding) = $3
             )
             SELECT id, space_id, content, kind, status, confidence,
                    valid_from, ended_at, superseded_by, metadata,
                    fsrs_stability, fsrs_difficulty, has_embedding,
                    created_at, updated_at,
                    (1.0 - (embedding <=> $2::vector))::DOUBLE PRECISION AS vector_score
             FROM matched
             ORDER BY (embedding <=> $2::vector) ASC, updated_at DESC, id ASC
             LIMIT $4"
        );

        let rows = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .bind(&literal)
            .bind(dims)
            .bind(sql_limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let mut hits = Vec::with_capacity(rows.len());
        for row in &rows {
            let memory = row_to_memory(row)?;
            let vector_score: f64 = row
                .try_get("vector_score")
                .map_err(|e| MemoryError::Storage(e.to_string()))?;
            hits.push(PostgresSearchHit {
                memory,
                score: vector_score,
                fts_score: None,
                vector_score: Some(vector_score),
            });
        }
        Ok(hits)
    }

    /// Combines PostgreSQL full-text search and optional `pgvector` cosine recall via
    /// Reciprocal Rank Fusion (RRF) inside `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`], [`MemoryError::InvalidInput`], or
    /// [`MemoryError::Storage`].
    pub async fn search_hybrid(
        &self,
        space: &str,
        query: &str,
        query_embedding: Option<&[f32]>,
        limit: usize,
    ) -> Result<Vec<PostgresSearchHit>, MemoryError> {
        let space_id = normalize_space(space)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let capped_limit = limit.min(MAX_SEARCH_LIMIT);
        let pool_limit = candidate_limit(capped_limit);

        let fts_hits = if query.trim().is_empty() {
            Vec::new()
        } else {
            self.search_fts(&space_id, query, pool_limit).await?
        };

        let vec_hits = match query_embedding {
            Some(vec) => self.search_vector(&space_id, vec, pool_limit).await?,
            None => Vec::new(),
        };

        Ok(fuse_rrf(fts_hits, vec_hits, DEFAULT_RRF_K, capped_limit))
    }

    /// Marks `old_id` as superseded by `new_id` strictly within `space` (append-only revision).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`], [`MemoryError::InvalidInput`],
    /// [`MemoryError::NotFound`] (if either ID is missing or belongs to another `Space`),
    /// or [`MemoryError::Storage`].
    pub async fn supersede(
        &self,
        space: &str,
        old_id: &str,
        new_id: &str,
    ) -> Result<(), MemoryError> {
        let space_id = normalize_space(space)?;
        if old_id == new_id {
            return Err(MemoryError::InvalidInput(
                "cannot supersede a memory with itself".to_owned(),
            ));
        }

        let q = &self.quoted_schema;
        let now = now_unix_secs();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let check_sql = format!("SELECT 1 FROM {q}.memories WHERE space_id = $1 AND id = $2");
        let new_exists = sqlx::query(AssertSqlSafe(check_sql))
            .bind(&space_id)
            .bind(new_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        if new_exists.is_none() {
            return Err(MemoryError::NotFound(format!(
                "replacement memory '{new_id}' not found in space '{space_id}'"
            )));
        }

        let update_sql = format!(
            "UPDATE {q}.memories
             SET status = 'superseded',
                 superseded_by = $3,
                 ended_at = COALESCE(ended_at, $4),
                 updated_at = $4
             WHERE space_id = $1 AND id = $2"
        );
        let result = sqlx::query(AssertSqlSafe(update_sql))
            .bind(&space_id)
            .bind(old_id)
            .bind(new_id)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        if result.rows_affected() == 0 {
            return Err(MemoryError::NotFound(format!(
                "memory '{old_id}' not found in space '{space_id}'"
            )));
        }

        tx.commit()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(())
    }

    /// Writes a mandatory tombstone and physically scrubs the memory row, embedding, and
    /// touching edges inside `space` so forgotten data can never reappear in recall.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`], [`MemoryError::NotFound`] (if the ID is absent
    /// or belongs to a different `Space`), or [`MemoryError::Storage`].
    pub async fn forget(
        &self,
        space: &str,
        id: &str,
        reason: Option<&str>,
    ) -> Result<PostgresTombstoneRecord, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let now = now_unix_secs();
        let clean_reason = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let check_sql = format!("SELECT 1 FROM {q}.memories WHERE space_id = $1 AND id = $2");
        let exists = sqlx::query(AssertSqlSafe(check_sql))
            .bind(&space_id)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        if exists.is_none() {
            return Err(MemoryError::NotFound(format!(
                "memory '{id}' not found in space '{space_id}'"
            )));
        }

        let tombstone_sql = format!(
            "INSERT INTO {q}.memory_tombstones (space_id, memory_id, reason, forgotten_at)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (space_id, memory_id) DO UPDATE
                SET reason = EXCLUDED.reason,
                    forgotten_at = EXCLUDED.forgotten_at"
        );
        sqlx::query(AssertSqlSafe(tombstone_sql))
            .bind(&space_id)
            .bind(id)
            .bind(&clean_reason)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let del_edges_sql = format!(
            "DELETE FROM {q}.memory_edges
             WHERE space_id = $1 AND (from_id = $2 OR to_id = $2)"
        );
        sqlx::query(AssertSqlSafe(del_edges_sql))
            .bind(&space_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let del_mem_sql = format!("DELETE FROM {q}.memories WHERE space_id = $1 AND id = $2");
        sqlx::query(AssertSqlSafe(del_mem_sql))
            .bind(&space_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(PostgresTombstoneRecord {
            space_id,
            memory_id: id.to_owned(),
            reason: clean_reason,
            forgotten_at: now,
        })
    }

    /// Lists up to `limit` active memories in `space`, ordered by most recently updated.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn list_active(
        &self,
        space: &str,
        limit: usize,
    ) -> Result<Vec<PostgresMemoryRecord>, MemoryError> {
        let space_id = normalize_space(space)?;
        let Some(sql_limit) = clamp_limit(limit) else {
            return Ok(Vec::new());
        };
        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT id, space_id, content, kind, status, confidence,
                    valid_from, ended_at, superseded_by, metadata,
                    fsrs_stability, fsrs_difficulty,
                    (embedding IS NOT NULL) AS has_embedding,
                    created_at, updated_at
             FROM {q}.memories
             WHERE space_id = $1 AND status = 'active'
             ORDER BY updated_at DESC, id ASC
             LIMIT $2"
        );
        let rows = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .bind(sql_limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        rows.iter().map(row_to_memory).collect()
    }

    /// Counts all active memories in `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn count_active(&self, space: &str) -> Result<u64, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT COUNT(*)::BIGINT AS cnt
             FROM {q}.memories
             WHERE space_id = $1 AND status = 'active'"
        );
        let count: i64 = sqlx::query_scalar(AssertSqlSafe(sql))
            .bind(&space_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        Ok(u64::try_from(count.max(0)).unwrap_or(0))
    }

    /// Lists outgoing `Space`-scoped edges from `from_id`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn list_edges(
        &self,
        space: &str,
        from_id: &str,
    ) -> Result<Vec<PostgresEdgeRecord>, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT space_id, from_id, to_id, kind, weight, metadata, created_at
             FROM {q}.memory_edges
             WHERE space_id = $1 AND from_id = $2
             ORDER BY kind ASC, to_id ASC"
        );
        let rows = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .bind(from_id)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        rows.iter().map(row_to_edge).collect()
    }

    /// Fetches the tombstone audit record for `(space, memory_id)` if it was forgotten.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn get_tombstone(
        &self,
        space: &str,
        memory_id: &str,
    ) -> Result<Option<PostgresTombstoneRecord>, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT space_id, memory_id, reason, forgotten_at
             FROM {q}.memory_tombstones
             WHERE space_id = $1 AND memory_id = $2"
        );
        let row = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .bind(memory_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        row.as_ref().map(row_to_tombstone).transpose()
    }

    /// Records closed-loop utility feedback on a Postgres memory record, updating per-fact
    /// utility counters, confidence, status (`contested` on `wrong`/`outdated`), and the
    /// `recall_feedback` audit table in a single transaction.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`], [`MemoryError::NotFound`], or [`MemoryError::Storage`].
    pub async fn record_feedback(
        &self,
        space: &str,
        fact_id: &str,
        outcome: FeedbackOutcome,
        reason: Option<&str>,
        query: Option<&str>,
    ) -> Result<FactUtilityStats, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let now = now_unix_secs();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let select_sql = format!(
            "SELECT confidence, status FROM {q}.memories WHERE space_id = $1 AND id = $2 FOR UPDATE"
        );
        let row = sqlx::query(AssertSqlSafe(select_sql))
            .bind(&space_id)
            .bind(fact_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?
            .ok_or_else(|| {
                MemoryError::NotFound(format!(
                    "memory '{fact_id}' not found in space '{space_id}'"
                ))
            })?;

        let current_conf: f64 = row
            .try_get("confidence")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let current_status: String = row
            .try_get("status")
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let confidence_after = match outcome {
            FeedbackOutcome::Helpful => (current_conf + 0.05).min(0.99),
            FeedbackOutcome::Unused => current_conf,
            FeedbackOutcome::Wrong => (current_conf * 0.40).max(0.10),
            FeedbackOutcome::Outdated => (current_conf * 0.50).max(0.15),
        };
        let status_after = match outcome {
            FeedbackOutcome::Wrong | FeedbackOutcome::Outdated => "contested",
            FeedbackOutcome::Helpful | FeedbackOutcome::Unused => current_status.as_str(),
        };
        let counter_col = match outcome {
            FeedbackOutcome::Helpful => "helpful_count",
            FeedbackOutcome::Unused => "unused_count",
            FeedbackOutcome::Wrong => "wrong_count",
            FeedbackOutcome::Outdated => "outdated_count",
        };
        let update_sql = format!(
            "UPDATE {q}.memories
             SET {counter_col} = {counter_col} + 1,
                 confidence = $1,
                 status = $2,
                 last_feedback_at = $3,
                 updated_at = $3
             WHERE space_id = $4 AND id = $5"
        );
        sqlx::query(AssertSqlSafe(update_sql))
            .bind(confidence_after)
            .bind(status_after)
            .bind(now)
            .bind(&space_id)
            .bind(fact_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        let feedback_id = format!("fb_{now}_{}", ID_COUNTER.fetch_add(1, Ordering::Relaxed));
        let insert_sql = format!(
            "INSERT INTO {q}.recall_feedback (
                feedback_id, space_id, fact_id, outcome, reason, query,
                confidence_after, status_after, recorded_at
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"
        );
        sqlx::query(AssertSqlSafe(insert_sql))
            .bind(&feedback_id)
            .bind(&space_id)
            .bind(fact_id)
            .bind(outcome.as_str())
            .bind(reason)
            .bind(query)
            .bind(confidence_after)
            .bind(status_after)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;

        self.utility_stats(&space_id).await
    }

    /// Aggregates closed-loop recall utility telemetry for `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidSpace`] or [`MemoryError::Storage`].
    pub async fn utility_stats(&self, space: &str) -> Result<FactUtilityStats, MemoryError> {
        let space_id = normalize_space(space)?;
        let q = &self.quoted_schema;
        let sql = format!(
            "SELECT COALESCE(SUM(helpful_count), 0)::BIGINT AS helpful,
                    COALESCE(SUM(unused_count), 0)::BIGINT AS unused,
                    COALESCE(SUM(wrong_count), 0)::BIGINT AS wrong,
                    COALESCE(SUM(outdated_count), 0)::BIGINT AS outdated,
                    MAX(last_feedback_at) AS last_feedback_at
             FROM {q}.memories
             WHERE space_id = $1"
        );
        let row = sqlx::query(AssertSqlSafe(sql))
            .bind(&space_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| MemoryError::Storage(e.to_string()))?;
        let helpful =
            u64::try_from(row.try_get::<i64, _>("helpful").unwrap_or(0).max(0)).unwrap_or(0);
        let unused =
            u64::try_from(row.try_get::<i64, _>("unused").unwrap_or(0).max(0)).unwrap_or(0);
        let wrong = u64::try_from(row.try_get::<i64, _>("wrong").unwrap_or(0).max(0)).unwrap_or(0);
        let outdated =
            u64::try_from(row.try_get::<i64, _>("outdated").unwrap_or(0).max(0)).unwrap_or(0);
        let last_feedback_at: Option<i64> = row.try_get("last_feedback_at").ok().flatten();
        let total = helpful
            .saturating_add(unused)
            .saturating_add(wrong)
            .saturating_add(outdated);
        let decisive = helpful.saturating_add(wrong).saturating_add(outdated);
        #[allow(clippy::cast_precision_loss)]
        let hit_rate = if total == 0 {
            0.0
        } else {
            ((helpful as f64) / (total as f64) * 10_000.0).round() / 10_000.0
        };
        #[allow(clippy::cast_precision_loss)]
        let utility_ratio = if decisive == 0 {
            0.0
        } else {
            ((helpful as f64) / (decisive as f64) * 10_000.0).round() / 10_000.0
        };
        Ok(FactUtilityStats {
            helpful_count: helpful,
            unused_count: unused,
            wrong_count: wrong,
            outdated_count: outdated,
            total_feedback: total,
            hit_rate,
            utility_ratio,
            last_feedback_at,
        })
    }
}

/// Pure Reciprocal Rank Fusion (`sum_i 1.0 / (k + rank_i + 1)`) over ranked FTS and vector hits.
pub fn fuse_rrf(
    fts_hits: Vec<PostgresSearchHit>,
    vec_hits: Vec<PostgresSearchHit>,
    k: f64,
    limit: usize,
) -> Vec<PostgresSearchHit> {
    if limit == 0 {
        return Vec::new();
    }
    let effective_k = if k.is_finite() && k > 0.0 {
        k
    } else {
        DEFAULT_RRF_K
    };

    let mut merged: BTreeMap<String, PostgresSearchHit> = BTreeMap::new();

    for (rank, hit) in fts_hits.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let contrib = 1.0 / (effective_k + (rank as f64) + 1.0);
        let id = hit.memory.id.clone();
        merged
            .entry(id)
            .and_modify(|existing| {
                existing.score += contrib;
                existing.fts_score = hit.fts_score;
            })
            .or_insert_with(|| PostgresSearchHit {
                memory: hit.memory,
                score: contrib,
                fts_score: hit.fts_score,
                vector_score: None,
            });
    }

    for (rank, hit) in vec_hits.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let contrib = 1.0 / (effective_k + (rank as f64) + 1.0);
        let id = hit.memory.id.clone();
        merged
            .entry(id)
            .and_modify(|existing| {
                existing.score += contrib;
                existing.vector_score = hit.vector_score;
            })
            .or_insert_with(|| PostgresSearchHit {
                memory: hit.memory,
                score: contrib,
                fts_score: None,
                vector_score: hit.vector_score,
            });
    }

    let mut out: Vec<PostgresSearchHit> = merged.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| b.memory.updated_at.cmp(&a.memory.updated_at))
            .then_with(|| a.memory.id.cmp(&b.memory.id))
    });
    out.truncate(limit);
    out
}

fn row_to_memory(row: &PgRow) -> Result<PostgresMemoryRecord, MemoryError> {
    let status_raw: String = row
        .try_get("status")
        .map_err(|e| MemoryError::Storage(e.to_string()))?;
    let status = FactStatus::from_str(&status_raw)
        .map_err(|err| MemoryError::Storage(format!("invalid status in database: {err}")))?;
    let metadata: Json<serde_json::Value> = row
        .try_get("metadata")
        .map_err(|e| MemoryError::Storage(e.to_string()))?;

    Ok(PostgresMemoryRecord {
        id: row
            .try_get("id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        space_id: row
            .try_get("space_id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        content: row
            .try_get("content")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        kind: row
            .try_get("kind")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        status,
        confidence: row
            .try_get("confidence")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        valid_from: row
            .try_get("valid_from")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        ended_at: row
            .try_get("ended_at")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        superseded_by: row
            .try_get("superseded_by")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        metadata: metadata.0,
        fsrs_stability: row
            .try_get("fsrs_stability")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        fsrs_difficulty: row
            .try_get("fsrs_difficulty")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        has_embedding: row
            .try_get("has_embedding")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        created_at: row
            .try_get("created_at")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        updated_at: row
            .try_get("updated_at")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
    })
}

fn row_to_edge(row: &PgRow) -> Result<PostgresEdgeRecord, MemoryError> {
    let metadata: Json<serde_json::Value> = row
        .try_get("metadata")
        .map_err(|e| MemoryError::Storage(e.to_string()))?;
    Ok(PostgresEdgeRecord {
        space_id: row
            .try_get("space_id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        from_id: row
            .try_get("from_id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        to_id: row
            .try_get("to_id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        kind: row
            .try_get("kind")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        weight: row
            .try_get("weight")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        metadata: metadata.0,
        created_at: row
            .try_get("created_at")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
    })
}

fn row_to_tombstone(row: &PgRow) -> Result<PostgresTombstoneRecord, MemoryError> {
    Ok(PostgresTombstoneRecord {
        space_id: row
            .try_get("space_id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        memory_id: row
            .try_get("memory_id")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        reason: row
            .try_get("reason")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
        forgotten_at: row
            .try_get("forgotten_at")
            .map_err(|e| MemoryError::Storage(e.to_string()))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_hit(id: &str, fts: Option<f64>, vec: Option<f64>) -> PostgresSearchHit {
        PostgresSearchHit {
            memory: PostgresMemoryRecord {
                id: id.to_owned(),
                space_id: "space-a".to_owned(),
                content: format!("content {id}"),
                kind: "fact".to_owned(),
                status: FactStatus::Active,
                confidence: 1.0,
                valid_from: 100,
                ended_at: None,
                superseded_by: None,
                metadata: serde_json::json!({}),
                fsrs_stability: None,
                fsrs_difficulty: None,
                has_embedding: vec.is_some(),
                created_at: 100,
                updated_at: 100,
            },
            score: fts.or(vec).unwrap_or(0.0),
            fts_score: fts,
            vector_score: vec,
        }
    }

    #[test]
    fn fuse_rrf_boosts_consensus_hits_and_truncates() {
        let fts = vec![
            sample_hit("a", Some(0.9), None),
            sample_hit("b", Some(0.5), None),
        ];
        let vec = vec![
            sample_hit("c", None, Some(0.95)),
            sample_hit("b", None, Some(0.85)),
        ];

        let fused = fuse_rrf(fts, vec, 60.0, 2);
        assert_eq!(fused.len(), 2);
        // "b" appears in both channels (rank 1 in FTS + rank 1 in vector) so it outranks single-channel rank 0 hits.
        assert_eq!(fused[0].memory.id, "b");
        assert!((fused[0].score - (2.0 / 62.0)).abs() < 1e-12);
        assert_eq!(fused[0].fts_score, Some(0.5));
        assert_eq!(fused[0].vector_score, Some(0.85));
        // Tie between "a" and "c" breaks lexicographically by ID.
        assert_eq!(fused[1].memory.id, "a");
        assert!((fused[1].score - (1.0 / 61.0)).abs() < 1e-12);
    }

    #[test]
    fn fuse_rrf_handles_zero_limit_and_invalid_k() {
        let fts = vec![sample_hit("a", Some(0.9), None)];
        assert_eq!(
            fuse_rrf(fts.clone(), Vec::new(), 60.0, 0),
            Vec::<PostgresSearchHit>::new()
        );

        let fused = fuse_rrf(fts, Vec::new(), 0.0, 5);
        assert_eq!(fused.len(), 1);
        assert!((fused[0].score - (1.0 / (DEFAULT_RRF_K + 1.0))).abs() < 1e-12);
    }

    #[test]
    fn clamp_limit_caps_sql_limit() {
        assert_eq!(clamp_limit(0), None);
        assert_eq!(clamp_limit(10), Some(10));
        assert_eq!(
            clamp_limit(usize::MAX),
            Some(i64::try_from(MAX_SEARCH_LIMIT).unwrap())
        );
    }
}
