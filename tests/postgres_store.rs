//! Live PostgreSQL + `pgvector` integration tests (`--features postgres`).
//!
//! Set `OPENSECOND_TEST_POSTGRES_URL` to a running PostgreSQL instance with the `vector`
//! extension installed to execute these tests. When unset, tests exit early cleanly.

#![cfg(feature = "postgres")]

use std::time::{SystemTime, UNIX_EPOCH};

use opensecond_memory::{
    MemoryError, PostgresEdgeInput, PostgresMemoryStore, PostgresRememberRequest, types::FactStatus,
};

fn test_database_url() -> Option<String> {
    std::env::var("OPENSECOND_TEST_POSTGRES_URL")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn unique_schema(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u128, |d| d.as_nanos());
    format!("{prefix}_{nanos}")
}

async fn drop_schema(store: &PostgresMemoryStore) {
    let sql = format!("DROP SCHEMA IF EXISTS \"{}\" CASCADE", store.schema());
    let _ = sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(store.pool())
        .await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn space_isolation_and_hybrid_search() {
    let Some(url) = test_database_url() else {
        eprintln!("skipping postgres integration test: OPENSECOND_TEST_POSTGRES_URL unset");
        return;
    };

    let schema = unique_schema("t_iso");
    let store = PostgresMemoryStore::connect_with_schema(&url, &schema)
        .await
        .expect("connect to postgres");
    store.migrate().await.expect("initial migrate");
    // Re-running migration must be idempotent.
    store.migrate().await.expect("idempotent migrate");

    let mem_a1 = store
        .remember(
            PostgresRememberRequest::new("space-a", "Rust async runtime tuning with tokio pools")
                .with_id("mem-a1")
                .with_kind("note")
                .with_confidence(0.95)
                .with_metadata(serde_json::json!({"title": "Tokio tuning", "subject": "runtime"}))
                .with_embedding(vec![1.0, 0.0, 0.0])
                .with_edges(vec![
                    PostgresEdgeInput::new("topic:rust", "about").with_weight(1.5),
                ]),
        )
        .await
        .expect("remember mem_a1");
    assert_eq!(mem_a1.space_id, "space-a");
    assert!(mem_a1.has_embedding);

    let mem_a2 = store
        .remember(
            PostgresRememberRequest::new("space-a", "PostgreSQL indexing strategies for JSONB")
                .with_id("mem-a2")
                .with_embedding(vec![0.7, 0.7, 0.0]),
        )
        .await
        .expect("remember mem_a2");
    assert_eq!(mem_a2.status, FactStatus::Active);

    // Mixed-dimension vector in same space must not break vector queries.
    let _mem_a_mixed = store
        .remember(
            PostgresRememberRequest::new("space-a", "Unrelated high-dim note")
                .with_id("mem-a-mixed")
                .with_embedding(vec![0.1, 0.2, 0.3, 0.4]),
        )
        .await
        .expect("remember mem_a_mixed");

    let _mem_b = store
        .remember(
            PostgresRememberRequest::new("space-b", "Rust async runtime tuning with tokio pools")
                .with_id("mem-b1")
                .with_embedding(vec![1.0, 0.0, 0.0]),
        )
        .await
        .expect("remember mem_b");

    // Strict Space boundary on get, count, list, FTS, vector, and hybrid.
    assert!(store.get("space-b", "mem-a1").await.unwrap().is_none());
    assert!(store.get("space-a", "mem-a1").await.unwrap().is_some());
    assert_eq!(store.count_active("space-a").await.unwrap(), 3);
    assert_eq!(store.count_active("space-b").await.unwrap(), 1);
    assert_eq!(store.list_active("space-a", 2).await.unwrap().len(), 2);

    let fts_b = store
        .search_fts("space-b", "tokio pools", 10)
        .await
        .expect("fts space-b");
    assert_eq!(fts_b.len(), 1);
    assert_eq!(fts_b[0].memory.id, "mem-b1");

    let fts_b_miss = store
        .search_fts("space-b", "JSONB indexing", 10)
        .await
        .expect("fts space-b miss");
    assert_eq!(fts_b_miss, []);

    let vec_a = store
        .search_vector("space-a", &[1.0, 0.0, 0.0], 10)
        .await
        .expect("vector space-a");
    assert_eq!(vec_a.len(), 2);
    assert_eq!(vec_a[0].memory.id, "mem-a1");
    assert_eq!(vec_a[1].memory.id, "mem-a2");
    assert!((vec_a[0].vector_score.unwrap() - 1.0).abs() < 1e-5);
    assert!(vec_a[0].vector_score.unwrap() > vec_a[1].vector_score.unwrap());

    let vec_b = store
        .search_vector("space-b", &[0.0, 1.0, 0.0], 10)
        .await
        .expect("vector space-b");
    assert_eq!(vec_b.len(), 1);
    assert_eq!(vec_b[0].memory.id, "mem-b1");

    let hybrid_a = store
        .search_hybrid("space-a", "tokio pools", Some(&[0.9, 0.1, 0.0]), 5)
        .await
        .expect("hybrid space-a");
    assert_ne!(hybrid_a, []);
    assert_eq!(hybrid_a[0].memory.id, "mem-a1");
    assert!(hybrid_a[0].fts_score.is_some());
    assert!(hybrid_a[0].vector_score.is_some());
    assert!(hybrid_a.iter().all(|h| h.memory.space_id == "space-a"));

    let edges = store.list_edges("space-a", "mem-a1").await.unwrap();
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].to_id, "topic:rust");
    assert_eq!(store.list_edges("space-b", "mem-a1").await.unwrap(), []);

    drop_schema(&store).await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn supersede_and_forget_tombstone_scrubbing() {
    let Some(url) = test_database_url() else {
        eprintln!("skipping postgres integration test: OPENSECOND_TEST_POSTGRES_URL unset");
        return;
    };

    let schema = unique_schema("t_rev");
    let store = PostgresMemoryStore::connect_with_schema(&url, &schema)
        .await
        .expect("connect to postgres");
    store.migrate().await.expect("migrate");

    store
        .remember(
            PostgresRememberRequest::new("space-a", "Preferred database is SQLite local file")
                .with_id("old-fact")
                .with_embedding(vec![0.0, 1.0, 0.0])
                .with_edges(vec![PostgresEdgeInput::new("topic:db", "about")]),
        )
        .await
        .expect("remember old-fact");

    store
        .remember(
            PostgresRememberRequest::new(
                "space-a",
                "Preferred database is PostgreSQL with pgvector",
            )
            .with_id("new-fact")
            .with_embedding(vec![0.0, 1.0, 0.1])
            .with_edges(vec![PostgresEdgeInput::new("old-fact", "replaces")]),
        )
        .await
        .expect("remember new-fact");

    // Cross-space supersede must be rejected.
    let err = store
        .supersede("space-b", "old-fact", "new-fact")
        .await
        .unwrap_err();
    assert!(matches!(err, MemoryError::NotFound(_)));

    // Same-space supersede updates old-fact append-only.
    store
        .supersede("space-a", "old-fact", "new-fact")
        .await
        .expect("supersede");

    let old_record = store
        .get("space-a", "old-fact")
        .await
        .unwrap()
        .expect("old-fact preserved for audit");
    assert_eq!(old_record.status, FactStatus::Superseded);
    assert_eq!(old_record.superseded_by.as_deref(), Some("new-fact"));
    assert!(old_record.ended_at.is_some());

    // Active recall excludes superseded record.
    assert_eq!(store.count_active("space-a").await.unwrap(), 1);
    let active_fts = store.search_fts("space-a", "SQLite", 10).await.unwrap();
    assert_eq!(active_fts, []);
    let active_vec = store
        .search_vector("space-a", &[0.0, 1.0, 0.0], 10)
        .await
        .unwrap();
    assert_eq!(active_vec.len(), 1);
    assert_eq!(active_vec[0].memory.id, "new-fact");

    // Cross-space forget must fail without writing a tombstone.
    let err = store
        .forget("space-b", "old-fact", Some("wrong space"))
        .await
        .unwrap_err();
    assert!(matches!(err, MemoryError::NotFound(_)));
    assert!(
        store
            .get_tombstone("space-b", "old-fact")
            .await
            .unwrap()
            .is_none()
    );

    // Forget old-fact: writes mandatory tombstone and scrubs row + touching edges.
    let tomb = store
        .forget("space-a", "old-fact", Some("user erasure request"))
        .await
        .expect("forget old-fact");
    assert_eq!(tomb.memory_id, "old-fact");
    assert_eq!(tomb.reason.as_deref(), Some("user erasure request"));
    assert!(
        store
            .get_tombstone("space-a", "old-fact")
            .await
            .unwrap()
            .is_some()
    );
    assert!(store.get("space-a", "old-fact").await.unwrap().is_none());
    assert_eq!(store.list_edges("space-a", "old-fact").await.unwrap(), []);
    assert_eq!(store.list_edges("space-a", "new-fact").await.unwrap(), []);

    // Forget new-fact as well and verify zero recall hits across every channel.
    store
        .forget("space-a", "new-fact", Some("full wipe"))
        .await
        .expect("forget new-fact");
    assert_eq!(store.count_active("space-a").await.unwrap(), 0);
    assert!(store.get("space-a", "new-fact").await.unwrap().is_none());
    assert_eq!(
        store
            .search_fts("space-a", "PostgreSQL pgvector", 10)
            .await
            .unwrap(),
        []
    );
    assert_eq!(
        store
            .search_vector("space-a", &[0.0, 1.0, 0.1], 10)
            .await
            .unwrap(),
        []
    );
    assert_eq!(
        store
            .search_hybrid("space-a", "PostgreSQL pgvector", Some(&[0.0, 1.0, 0.1]), 10)
            .await
            .unwrap(),
        []
    );

    drop_schema(&store).await;
}

#[tokio::test]
async fn limit_cap_and_reject_invalid_schema() {
    let Some(url) = test_database_url() else {
        eprintln!("skipping postgres integration test: OPENSECOND_TEST_POSTGRES_URL unset");
        return;
    };

    let err = PostgresMemoryStore::connect_with_schema(&url, "bad-schema;DROP")
        .await
        .unwrap_err();
    assert!(matches!(err, MemoryError::InvalidInput(_)));

    let schema = unique_schema("t_lim");
    let store = PostgresMemoryStore::connect_with_schema(&url, &schema)
        .await
        .expect("connect");
    store.migrate().await.expect("migrate");

    for i in 0..5 {
        store
            .remember(
                PostgresRememberRequest::new("default-space", format!("Memory item {i} alpha"))
                    .with_id(format!("item-{i}"))
                    .with_embedding(vec![1.0, 0.0]),
            )
            .await
            .expect("remember");
    }

    assert_eq!(
        store
            .search_fts("default-space", "alpha", 2)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        store
            .search_vector("default-space", &[1.0, 0.0], 2)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        store
            .search_hybrid("default-space", "alpha", Some(&[1.0, 0.0]), 3)
            .await
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        store.search_fts("default-space", "alpha", 0).await.unwrap(),
        []
    );

    drop_schema(&store).await;
}
