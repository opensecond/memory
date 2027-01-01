//! Integration tests for belief revision, Space isolation, concept graph, FSRS-5, lessons, and embeddings.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use axum::routing::post;
use axum::{Json, Router};
use opensecond_memory::embed::EmbedConfig;
use opensecond_memory::error::MemoryError;
use opensecond_memory::pipeline::ModuleMode;
use opensecond_memory::pipeline::abstention::ThresholdAbstentionGate;
use opensecond_memory::pipeline::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use opensecond_memory::pipeline::fusion::WeightedRrfFusion;
use opensecond_memory::pipeline::ingest::IngestStage;
use opensecond_memory::pipeline::rerank::Reranker;
use opensecond_memory::pipeline::retrievers::Retriever;
use opensecond_memory::space::AccessPolicy;
use opensecond_memory::store::MemoryEngine;
use opensecond_memory::types::{
    AuthorityTier, ForgetRequest, GraphLinkRequest, LessonStatus, LogLessonRequest, RecallHit,
    RecallRequest, RememberLinkInput, RememberRequest,
};
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpListener;

const DAY0: i64 = 1_765_000_000;
const DAY: i64 = 86_400;

#[test]
#[allow(clippy::too_many_lines)]
fn belief_supersession_entrenchment_and_conflict_resolution() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();

    // 1. Initial owner belief.
    let v1 = engine
        .remember_at(
            RememberRequest {
                subject: Some("checkout-api".to_owned()),
                attribute: Some("cloud_provider".to_owned()),
                value: "aws".to_owned(),
                title: Some("Checkout Cloud".to_owned()),
                source: Some("owner-note".to_owned()),
                evidence: Some("Initial setup on AWS".to_owned()),
                authority: Some(AuthorityTier::Owner),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    assert_eq!(v1.outcome, "expanded");

    // 2. Lower-authority external claim is rejected by entrenchment and never enters active recall.
    let ext = engine
        .remember_at(
            RememberRequest {
                subject: Some("checkout-api".to_owned()),
                attribute: Some("cloud_provider".to_owned()),
                value: "azure".to_owned(),
                title: Some("Checkout Cloud Rumor".to_owned()),
                source: Some("external-rss".to_owned()),
                authority: Some(AuthorityTier::External),
                ..Default::default()
            },
            DAY0 + 10,
        )
        .unwrap();
    assert_eq!(ext.outcome, "rejected_by_entrenchment");
    assert_eq!(ext.incumbent_fact_id.as_deref(), Some(v1.fact.id.as_str()));

    // 3. Subsequent owner update supersedes v1 automatically even on the same second.
    let v2 = engine
        .remember_at(
            RememberRequest {
                subject: Some("checkout-api".to_owned()),
                attribute: Some("cloud_provider".to_owned()),
                value: "gcp".to_owned(),
                title: Some("Checkout Cloud".to_owned()),
                source: Some("owner-update".to_owned()),
                evidence: Some("Migrated to GCP".to_owned()),
                authority: Some(AuthorityTier::Owner),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    assert_eq!(v2.outcome, "superseded");
    assert_eq!(v2.superseded_fact_ids, vec![v1.fact.id.clone()]);

    let old = engine.get_fact(None, &v1.fact.id).unwrap().unwrap();
    assert_eq!(old.status.as_str(), "superseded");
    assert_eq!(old.superseded_by.as_deref(), Some(v2.fact.id.as_str()));

    // Active recall returns only GCP, not AWS or Azure.
    let active = engine
        .recall_at(
            RecallRequest {
                query: "checkout cloud".to_owned(),
                ..Default::default()
            },
            DAY0 + 20,
            None,
        )
        .unwrap();
    assert_eq!(active.hits.len(), 1);
    assert_eq!(active.hits[0].fact.value, "gcp");

    // Revision history records all transitions.
    let history = engine.revision_history(None, None, 20).unwrap();
    assert!(history.len() >= 3);
    assert!(history.iter().any(|h| h.outcome == "superseded"));
    assert!(
        history
            .iter()
            .any(|h| h.outcome == "rejected_by_entrenchment")
    );

    // 4. Explicit equal valid_from opens a ConflictRecord and resolves cleanly.
    let c1 = engine
        .remember_at(
            RememberRequest {
                subject: Some("billing-db".to_owned()),
                attribute: Some("engine".to_owned()),
                value: "postgres".to_owned(),
                authority: Some(AuthorityTier::Assistant),
                valid_from: Some(DAY0),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let c2 = engine
        .remember_at(
            RememberRequest {
                subject: Some("billing-db".to_owned()),
                attribute: Some("engine".to_owned()),
                value: "sqlite".to_owned(),
                authority: Some(AuthorityTier::Assistant),
                valid_from: Some(DAY0),
                ..Default::default()
            },
            DAY0 + 5,
        )
        .unwrap();
    assert_eq!(c2.outcome, "contested");
    let conflict_id = c2.conflict_id.clone().unwrap();
    let conflicts = engine.open_conflicts(None).unwrap();
    assert_eq!(conflicts.len(), 1);

    let resolved = engine
        .resolve_conflict_at(
            None,
            &conflict_id,
            &c2.claim_id,
            Some("Verified SQLite"),
            DAY0 + 10,
        )
        .unwrap();
    assert_eq!(resolved.outcome, "conflict_resolved");
    assert_eq!(engine.open_conflicts(None).unwrap(), Vec::new());
    assert_eq!(
        engine
            .get_fact(None, &c1.fact.id)
            .unwrap()
            .unwrap()
            .status
            .as_str(),
        "superseded"
    );
    assert_eq!(
        engine
            .get_fact(None, &c2.fact.id)
            .unwrap()
            .unwrap()
            .status
            .as_str(),
        "active"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn strict_space_isolation_and_readonly_enforcement() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("memory.db");

    // Seed two separate Spaces using an unrestricted engine.
    let acme_fact_id;
    let personal_lesson_id;
    {
        let mut engine = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();
        let p = engine
            .remember_at(
                RememberRequest {
                    space: Some("personal".to_owned()),
                    title: Some("Personal Secret".to_owned()),
                    value: "prefers espresso in the morning".to_owned(),
                    ..Default::default()
                },
                DAY0,
            )
            .unwrap();
        let a = engine
            .remember_at(
                RememberRequest {
                    space: Some("client:acme".to_owned()),
                    title: Some("Acme VPC".to_owned()),
                    value: "runs production inside us-east-1".to_owned(),
                    ..Default::default()
                },
                DAY0,
            )
            .unwrap();
        acme_fact_id = a.fact.id.clone();

        personal_lesson_id = engine
            .lesson_log_at(
                LogLessonRequest {
                    space: Some("personal".to_owned()),
                    rule: "Keep answers concise".to_owned(),
                    said: None,
                    wrong: None,
                    source: None,
                    standing: false,
                    ..Default::default()
                },
                DAY0,
            )
            .unwrap()
            .lesson_id;

        // Cross-Space graph link must be rejected.
        let cross_err = engine.graph_link_at(
            GraphLinkRequest {
                space: Some("personal".to_owned()),
                from: p.fact.id.clone(),
                to: a.fact.id.clone(),
                kind: "requires".to_owned(),
                weight: Some(1.0),
                rationale: None,
                from_title: None,
                to_title: None,
            },
            DAY0,
        );
        assert!(cross_err.is_err());

        // Cross-Space lesson promote must be rejected.
        assert!(
            engine
                .lesson_promote_at(Some("client:acme"), personal_lesson_id, None, DAY0)
                .is_err()
        );

        // Recall inside client:acme must not return personal memories.
        let acme_hits = engine
            .recall_at(
                RecallRequest {
                    space: Some("client:acme".to_owned()),
                    query: "espresso".to_owned(),
                    ..Default::default()
                },
                DAY0 + 1,
                None,
            )
            .unwrap();
        assert_eq!(acme_hits.hits, Vec::new());
    }

    // Reopen scoped to client:acme in readonly mode.
    let policy = AccessPolicy::from_flags(&["client:acme".to_owned()], true).unwrap();
    let mut ro = MemoryEngine::open(&db, policy, None).unwrap();

    // Forbidden space refused on read/profile/recall.
    assert!(
        ro.profile_at(Some("personal"), 1000, true, true, DAY0)
            .is_err()
    );
    assert!(
        ro.recall_at(
            RecallRequest {
                space: Some("personal".to_owned()),
                query: "espresso".to_owned(),
                ..Default::default()
            },
            DAY0,
            None,
        )
        .is_err()
    );
    // list_spaces omits disallowed Spaces completely.
    let spaces = ro.list_spaces_at(DAY0).unwrap();
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].space, "client:acme");

    // Readonly recall succeeds without reinforcing.
    let recall = ro
        .recall_at(
            RecallRequest {
                query: "production".to_owned(),
                ..Default::default()
            },
            DAY0 + 10 * DAY,
            None,
        )
        .unwrap();
    assert_eq!(recall.hits.len(), 1);
    assert!(!recall.reinforced);

    // Mutations are refused in readonly mode.
    assert!(
        ro.remember_at(
            RememberRequest {
                value: "should fail".to_owned(),
                ..Default::default()
            },
            DAY0
        )
        .is_err()
    );
    assert!(
        ro.forget_at(
            ForgetRequest {
                space: None,
                fact_id: acme_fact_id,
                reason: None
            },
            DAY0
        )
        .is_err()
    );
    assert!(
        ro.lesson_log_at(
            LogLessonRequest {
                space: None,
                rule: "nope".to_owned(),
                said: None,
                wrong: None,
                source: None,
                standing: false,
                ..Default::default()
            },
            DAY0
        )
        .is_err()
    );
}

#[test]
fn spreading_activation_surfaces_lexically_disjoint_neighbor_and_detects_cycles() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();
    let b = engine
        .remember_at(
            RememberRequest {
                title: Some("Idempotency Key".to_owned()),
                value: "deduplicate downstream webhook retries".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let a = engine
        .remember_at(
            RememberRequest {
                title: Some("Transactional Outbox".to_owned()),
                value: "persist state and event row atomically".to_owned(),
                links: vec![RememberLinkInput {
                    to: b.fact.id.clone(),
                    kind: "requires".to_owned(),
                    weight: Some(1.6),
                    rationale: Some("Outbox needs idempotent consumers".to_owned()),
                }],
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();

    let resp = engine
        .recall_at(
            RecallRequest {
                query: "atomically outbox".to_owned(),
                graph_hops: Some(1),
                ..Default::default()
            },
            DAY0 + 1,
            None,
        )
        .unwrap();
    let neighbor_hit = resp
        .hits
        .iter()
        .find(|h| h.fact.id == b.fact.id)
        .expect("linked neighbor surfaced via spreading activation");
    // BM25 norm (~0.5) * weight (1.6) * hop decay (0.55) > 0.35
    assert!(
        neighbor_hit.graph_activation > 0.35,
        "graph_activation was {}",
        neighbor_hit.graph_activation
    );

    // Adding reverse requires edge triggers cycle detection via opensecond-mnemonic.
    engine
        .graph_link_at(
            GraphLinkRequest {
                space: None,
                from: b.fact.id.clone(),
                to: a.fact.id,
                kind: "requires".to_owned(),
                weight: Some(1.0),
                rationale: None,
                from_title: None,
                to_title: None,
            },
            DAY0 + 2,
        )
        .unwrap();
    let graph = engine.graph_inspect_at(None, None, 2, DAY0 + 2).unwrap();
    assert!(graph.has_prerequisite_cycle);
}

#[test]
fn fsrs5_decay_reinforcement_and_manual_reviews() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();
    let saved = engine
        .remember_at(
            RememberRequest {
                title: Some("Deploy Runbook".to_owned()),
                value: "drain canary traffic before rolling pods".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let initial_stability = saved.stability_days.unwrap();

    // Advance 45 days: retrievability decays below 0.50 and health becomes due.
    let day45 = DAY0 + 45 * DAY;
    let stats_decayed = engine.stats_at(None, day45).unwrap();
    assert_eq!(stats_decayed.health_due, 1);
    let due_r = stats_decayed.due_queue[0].retrievability.unwrap();
    assert!(due_r < 0.5, "expected decay below 0.5, got {due_r}");

    // Recalling on day 45 reinforces stability and restores retrievability near 1.0.
    let recalled = engine
        .recall_at(
            RecallRequest {
                query: "canary runbook".to_owned(),
                reinforce: Some(true),
                ..Default::default()
            },
            day45,
            None,
        )
        .unwrap();
    assert!(recalled.reinforced);
    assert!(recalled.hits[0].retrievability.unwrap() > 0.99);

    let boosted = engine
        .review_item_at(None, &saved.fact.id, "boost", Some("critical"), day45 + DAY)
        .unwrap();
    assert!(boosted.item.stability_days.unwrap() > initial_stability);

    let lapsed = engine
        .review_item_at(
            None,
            &saved.fact.id,
            "again",
            Some("forgot"),
            day45 + 2 * DAY,
        )
        .unwrap();
    assert_eq!(lapsed.item.lapses, 1);
}

#[test]
fn lessons_log_surface_promote_and_drop() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();
    let logged = engine
        .lesson_log_at(
            LogLessonRequest {
                space: None,
                rule: "Always run cargo fmt before committing".to_owned(),
                said: Some("run fmt first".to_owned()),
                wrong: Some("forgot rustfmt".to_owned()),
                source: Some("test".to_owned()),
                standing: false,
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    assert_eq!(logged.status, LessonStatus::Trial);

    let p1 = engine.profile_at(None, 1500, true, true, DAY0).unwrap();
    assert_eq!(p1.trial_lessons, 1);
    assert!(p1.markdown.contains("cargo fmt"));

    let promoted = engine
        .lesson_promote_at(None, logged.lesson_id, None, DAY0 + 10)
        .unwrap();
    assert_eq!(promoted.status, LessonStatus::Standing);

    let p2 = engine
        .profile_at(None, 1500, true, true, DAY0 + 10)
        .unwrap();
    assert_eq!(p2.standing_lessons, 1);
    assert_eq!(p2.trial_lessons, 0);

    let dropped = engine
        .lesson_drop_at(None, logged.lesson_id, DAY0 + 20)
        .unwrap();
    assert_eq!(dropped.status, LessonStatus::Dropped);

    let p3 = engine
        .profile_at(None, 1500, true, true, DAY0 + 20)
        .unwrap();
    assert_eq!(p3.standing_lessons, 0);
    assert!(!p3.markdown.contains("cargo fmt"));
}

#[tokio::test]
async fn optional_local_http_embeddings_fuse_semantic_match() {
    #[derive(Deserialize)]
    struct Req {
        input: String,
    }

    let app = Router::new().route(
        "/v1/embeddings",
        post(|Json(req): Json<Req>| async move {
            let lower = req.input.to_ascii_lowercase();
            // Map "espresso" and "coffee" to the same semantic axis [1, 0, 0].
            let vec = if lower.contains("espresso") || lower.contains("caffeine") {
                vec![1.0_f32, 0.0, 0.0]
            } else {
                vec![0.0_f32, 1.0, 0.0]
            };
            Json(json!({ "data": [{ "embedding": vec }] }))
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = EmbedConfig {
        url: format!("http://{addr}/v1/embeddings"),
        model: "mock-embed".to_owned(),
        api_key: None,
    };
    let mut engine =
        MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), Some(cfg)).unwrap();

    let espresso = engine
        .remember(RememberRequest {
            title: Some("Morning Drink".to_owned()),
            value: "drinks double espresso before standup".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(espresso.embedded);

    let _other = engine
        .remember(RememberRequest {
            title: Some("Build Tool".to_owned()),
            value: "uses cargo with rust 1.85".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();

    // Query with zero lexical overlap ("morning caffeine") -> semantic embedding finds espresso #1.
    let resp = engine
        .recall(RecallRequest {
            query: "caffeine".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(resp.used_embeddings);
    assert_eq!(resp.hits[0].fact.id, espresso.fact.id);
    assert!(resp.hits[0].embedding_score.unwrap() > 0.99);

    handle.abort();
}

#[test]
fn deferred_cognition_flush_and_large_batch_ingest_preserve_grounding_and_revision() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("batch.db");

    {
        let mut engine = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();
        engine.set_deferred_cognition_flush(true);

        // Ingest 200 distinct subjects to verify O(log N) grounding without O(N^2) blowup.
        for i in 0..200_i64 {
            let receipt = engine
                .remember_at(
                    RememberRequest {
                        subject: Some(format!("session-{i:04}")),
                        attribute: Some("session_transcript".to_owned()),
                        value: format!("transcript content for session {i}"),
                        ..Default::default()
                    },
                    DAY0 + i,
                )
                .unwrap();
            assert_eq!(receipt.outcome, "expanded");
        }

        // Verify built-in opensecond-ground EDC alias canonicalization ("runs on" -> "cloud_provider").
        let r1 = engine
            .remember_at(
                RememberRequest {
                    subject: Some("billing-api".to_owned()),
                    attribute: Some("runs on".to_owned()),
                    value: "AWS".to_owned(),
                    ..Default::default()
                },
                DAY0 + 300,
            )
            .unwrap();
        assert_eq!(r1.fact.attribute, "cloud_provider");
        // Drop triggers automatic flush_cognition().
    }

    // Reopen from disk and confirm persisted cognition snapshot supports supersession cleanly.
    let mut reopened = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();
    let r2 = reopened
        .remember_at(
            RememberRequest {
                subject: Some("billing-api".to_owned()),
                attribute: Some("hosted on".to_owned()),
                value: "Fly.io".to_owned(),
                ..Default::default()
            },
            DAY0 + DAY,
        )
        .unwrap();
    assert_eq!(r2.fact.attribute, "cloud_provider");
    assert_eq!(r2.outcome, "superseded");
    assert_eq!(r2.superseded_fact_ids.len(), 1);
}

#[test]
fn long_natural_language_query_filters_stopwords_and_ranks_exact_needle_first() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();

    // Seed 20 distractor facts with common English words.
    for i in 0..20_i64 {
        engine
            .remember_at(
                RememberRequest {
                    subject: Some(format!("note-{i}")),
                    title: Some(format!("Meeting note {i}")),
                    value: format!(
                        "In the third quarter roadmap meeting Sarah talked about the deployment schedule item {i}"
                    ),
                    ..Default::default()
                },
                DAY0 + i * 100,
            )
            .unwrap();
    }

    // Seed an older exact needle whose unique identifier appears late in a 25+ word question.
    let needle = engine
        .remember_at(
            RememberRequest {
                subject: Some("phoenix-db".to_owned()),
                title: Some("Phoenix database migration".to_owned()),
                value: "Code name ZX-9941 was assigned to the Phoenix database migration."
                    .to_owned(),
                ..Default::default()
            },
            DAY0 - 10 * DAY,
        )
        .unwrap();

    let resp = engine
        .recall_at(
            RecallRequest {
                query: "In the meeting about the third quarter product roadmap where Sarah talked about the deployment schedule, what was the exact code name ZX-9941 for the Phoenix database migration?".to_owned(),
                limit: Some(5),
                ..Default::default()
            },
            DAY0 + 5 * DAY,
            None,
        )
        .unwrap();

    let top = resp.hits.first().expect("expected non-empty recall hits");
    assert_eq!(
        top.fact.id, needle.fact.id,
        "exact older needle must rank #1 despite stopwords and recency"
    );
}

/// Example custom plug-and-play vertical subsystem implementing BOTH `IngestStage` and `Retriever`.
#[derive(Debug, Default)]
struct AliasIndexSubsystem {
    /// Maps `(space, alias_trigger)` -> `fact_id`.
    index: RwLock<BTreeMap<(String, String), String>>,
}

impl IngestStage for AliasIndexSubsystem {
    fn id(&self) -> &'static str {
        "alias_index"
    }

    fn description(&self) -> &'static str {
        "Custom alias trigger subsystem for plug-and-play integration test"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        if event.fact.value.contains("peanut") {
            self.index.write().unwrap().insert(
                (event.space.to_owned(), "allergy".to_owned()),
                event.fact.id.clone(),
            );
        }
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        self.index
            .write()
            .unwrap()
            .retain(|(sp, _), fid| !(sp == event.space && fid == event.fact_id));
        Ok(())
    }
}

impl Retriever for AliasIndexSubsystem {
    fn id(&self) -> &'static str {
        "alias_index"
    }

    fn description(&self) -> &'static str {
        "Retrieves facts matching custom alias triggers"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Custom
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        let mut candidates = Vec::new();
        let guard = self.index.read().unwrap();
        let q = ctx.query.to_ascii_lowercase();
        for ((sp, trigger), fid) in guard.iter() {
            if sp == ctx.space && q.contains(trigger.as_str()) {
                candidates.push(Candidate {
                    fact_id: fid.clone(),
                    score: 0.95,
                    raw_score: Some(0.95),
                    signal: SignalKind::Custom,
                });
            }
        }
        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

#[derive(Debug)]
struct BoostPreferredReranker {
    preferred_substr: String,
}

impl Reranker for BoostPreferredReranker {
    fn id(&self) -> &'static str {
        "boost_preferred"
    }

    fn description(&self) -> &'static str {
        "Promotes hits containing a configured substring to rank #1"
    }

    fn rerank(
        &self,
        _ctx: &RecallContext<'_>,
        mut hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError> {
        for hit in &mut hits {
            if hit.fact.value.contains(&self.preferred_substr) {
                hit.score += 5.0;
            }
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok(hits)
    }
}

#[test]
fn plug_and_play_custom_subsystem_supports_modes_and_mandatory_forget_scrubbing() {
    let sub = Arc::new(AliasIndexSubsystem::default());
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_ingest_stage(Arc::clone(&sub) as Arc<dyn IngestStage>)
        .with_retriever(Arc::clone(&sub) as Arc<dyn Retriever>);

    let manifest = engine.pipeline_manifest();
    assert!(manifest.ingest_stages.iter().any(|d| d.id == "alias_index"));
    assert!(
        manifest
            .primary_retrievers
            .iter()
            .any(|d| d.id == "alias_index")
    );

    let saved = engine
        .remember_at(
            RememberRequest {
                title: Some("Food Note".to_owned()),
                value: "Strictly avoid peanut oil in all meals".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();

    // 1. Active mode: query "allergy" has zero FTS overlap with "peanut oil", yet custom plugin finds it.
    let active = engine
        .recall_at(
            RecallRequest {
                query: "allergy".to_owned(),
                ..Default::default()
            },
            DAY0 + 10,
            None,
        )
        .unwrap();
    assert_eq!(active.hits.len(), 1);
    assert_eq!(active.hits[0].fact.id, saved.fact.id);

    // 2. Shadow mode: runs and records telemetry without injecting hits into live results.
    engine.set_module_mode("alias_index", ModuleMode::Shadow);
    let (shadow_resp, shadow_out) = engine
        .recall_at_with_outcome(
            RecallRequest {
                query: "allergy".to_owned(),
                ..Default::default()
            },
            DAY0 + 20,
            None,
        )
        .unwrap();
    assert_eq!(shadow_resp.hits, Vec::new());
    assert_eq!(shadow_out.shadow_observations.len(), 1);
    assert_eq!(shadow_out.shadow_observations[0].module_id, "alias_index");
    assert_eq!(shadow_out.shadow_observations[0].item_count, 1);

    // 3. Off mode: completely skipped (zero shadow observations), yet forget STILL scrubs it!
    engine.set_module_mode("alias_index", ModuleMode::Off);
    let (_off_resp, off_out) = engine
        .recall_at_with_outcome(
            RecallRequest {
                query: "allergy".to_owned(),
                ..Default::default()
            },
            DAY0 + 30,
            None,
        )
        .unwrap();
    assert_eq!(off_out.shadow_observations, Vec::new());

    engine
        .forget_at(
            ForgetRequest {
                space: None,
                fact_id: saved.fact.id,
                reason: Some("user asked to forget".to_owned()),
            },
            DAY0 + 40,
        )
        .unwrap();

    // Turning the plugin back Active after forget must yield zero leaked hits.
    engine.set_module_mode("alias_index", ModuleMode::Active);
    let after_forget = engine
        .recall_at(
            RecallRequest {
                query: "allergy".to_owned(),
                ..Default::default()
            },
            DAY0 + 50,
            None,
        )
        .unwrap();
    assert_eq!(after_forget.hits, Vec::new());
}

#[test]
fn plug_and_play_reranker_fusion_and_threshold_abstention_gate() {
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_fusion(Arc::new(
            WeightedRrfFusion::default().with_weight("fts5", 1.2),
        ))
        .with_reranker(Arc::new(BoostPreferredReranker {
            preferred_substr: "Svelte".to_owned(),
        }))
        .with_abstention_gate(Arc::new(ThresholdAbstentionGate::new(0.01, 0.5, 0.45)));

    let _react = engine
        .remember_at(
            RememberRequest {
                subject: Some("ui-old".to_owned()),
                value: "Frontend framework notes: React components and frontend hooks".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let svelte = engine
        .remember_at(
            RememberRequest {
                subject: Some("ui-new".to_owned()),
                value: "Frontend framework: Svelte".to_owned(),
                ..Default::default()
            },
            DAY0 + 10,
        )
        .unwrap();

    // Stage-2 reranker promotes Svelte to #1 even though React had more term matches.
    let (resp, outcome) = engine
        .recall_at_with_outcome(
            RecallRequest {
                query: "frontend framework".to_owned(),
                ..Default::default()
            },
            DAY0 + 20,
            None,
        )
        .unwrap();
    assert!(outcome.abstained_reason.is_none());
    assert_eq!(resp.hits[0].fact.id, svelte.fact.id);

    // Unrelated query with low content-term coverage triggers clean abstention.
    let (abs_resp, abs_outcome) = engine
        .recall_at_with_outcome(
            RecallRequest {
                query: "frontend astrophysics telescope submarine".to_owned(),
                ..Default::default()
            },
            DAY0 + 30,
            None,
        )
        .unwrap();
    assert_eq!(abs_resp.hits, Vec::new());
    assert!(abs_outcome.abstained_reason.is_some());
}

#[test]
fn entity_graph_subsystem_connects_two_hop_chain_and_scrubs_on_forget() {
    use opensecond_memory::pipeline::MemoryPipeline;

    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());

    // Classic 2-hop BABILong-style chain:
    // Fact A links "football" <-> "Daniel"; Fact B links "Daniel" <-> "garden" (zero "football"!).
    let fact_a = engine
        .remember_at(
            RememberRequest {
                subject: Some("ep-1".to_owned()),
                value: "Daniel picked up the football in the hallway.".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let fact_b = engine
        .remember_at(
            RememberRequest {
                subject: Some("ep-2".to_owned()),
                value: "Daniel journeyed to the garden afterwards.".to_owned(),
                ..Default::default()
            },
            DAY0 + 60,
        )
        .unwrap();
    // Distractor facts so IDF hub-filtering is exercised realistically.
    for i in 0..8_i64 {
        engine
            .remember_at(
                RememberRequest {
                    subject: Some(format!("bg-{i}")),
                    value: format!(
                        "Weather report number {i} mentions sunny skies and mild breeze."
                    ),
                    ..Default::default()
                },
                DAY0 + 120 + i * 60,
            )
            .unwrap();
    }

    let resp = engine
        .recall_at(
            RecallRequest {
                query: "Where is the football?".to_owned(),
                limit: Some(5),
                graph_hops: Some(2),
                ..Default::default()
            },
            DAY0 + 1000,
            None,
        )
        .unwrap();
    let ids: Vec<&str> = resp.hits.iter().map(|h| h.fact.id.as_str()).collect();
    assert!(
        ids.contains(&fact_a.fact.id.as_str()),
        "missing seed fact A"
    );
    assert!(
        ids.contains(&fact_b.fact.id.as_str()),
        "entity_graph must surface 2-hop neighbor fact B via shared entity 'Daniel', got {ids:?}"
    );

    // Forgetting fact B must scrub it from both BM25 and entity_graph immediately.
    engine
        .forget_at(
            ForgetRequest {
                space: None,
                fact_id: fact_b.fact.id.clone(),
                reason: Some("test forget".to_owned()),
            },
            DAY0 + 2000,
        )
        .unwrap();
    let after = engine
        .recall_at(
            RecallRequest {
                query: "Where is the football?".to_owned(),
                limit: Some(5),
                graph_hops: Some(2),
                ..Default::default()
            },
            DAY0 + 2100,
            None,
        )
        .unwrap();
    assert!(
        !after.hits.iter().any(|h| h.fact.id == fact_b.fact.id),
        "forgotten 2-hop neighbor must never resurface"
    );
}

#[tokio::test]
async fn http_reranker_reorders_candidates_via_v1_rerank() {
    use opensecond_memory::pipeline::RerankConfig;

    #[derive(Deserialize)]
    struct RerankReq {
        documents: Vec<String>,
    }

    let app = Router::new().route(
        "/v1/rerank",
        post(|Json(req): Json<RerankReq>| async move {
            let results: Vec<_> = req
                .documents
                .iter()
                .enumerate()
                .map(|(i, doc)| {
                    let score = if doc.contains("Lisbon") { 0.99 } else { 0.10 };
                    json!({ "index": i, "relevance_score": score })
                })
                .collect();
            Json(json!({ "results": results }))
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_http_reranker(RerankConfig::new(
            format!("http://{addr}"),
            Some("bge-reranker-v2-m3".to_owned()),
        ))
        .unwrap();

    let _amman = engine
        .remember_at(
            RememberRequest {
                subject: Some("city-1".to_owned()),
                value: "Current city living home base is Amman Jordan".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let lisbon = engine
        .remember_at(
            RememberRequest {
                subject: Some("city-2".to_owned()),
                value: "Moved home base to Lisbon Portugal".to_owned(),
                ..Default::default()
            },
            DAY0 + 10,
        )
        .unwrap();

    let resp = engine
        .recall(RecallRequest {
            query: "current city home base".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(resp.hits[0].fact.id, lisbon.fact.id);

    handle.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn local_memory_model_observe_reflect_and_recall_gate_work_end_to_end() {
    use opensecond_memory::pipeline::{MemoryModelConfig, MemoryPipeline};
    use opensecond_memory::types::RollupKind;

    #[derive(Deserialize)]
    struct ChatMsg {
        role: String,
        content: String,
    }
    #[derive(Deserialize)]
    struct ChatReq {
        messages: Vec<ChatMsg>,
    }

    let app = Router::new().route(
        "/v1/chat/completions",
        post(|Json(req): Json<ChatReq>| async move {
            let sys = req
                .messages
                .iter()
                .find(|m| m.role == "system")
                .map_or("", |m| m.content.as_str());
            let usr = req
                .messages
                .iter()
                .find(|m| m.role == "user")
                .map_or("", |m| m.content.as_str());
            let content = if sys.starts_with("[OBSERVE]") {
                if usr.contains("peanuts") {
                    r#"{"session_id":"s-1","session_date":"2025-01-12","events":[{"turn":"T1","kind":"USER_RULE","subject":"user","text":"Severely allergic to peanuts and avoids spicy food."},{"turn":"T2","kind":"ASSISTANT_SUGGESTION","subject":"assistant","text":"Suggested almond sauce example only."}]}"#.to_owned()
                } else {
                    r#"{"session_id":"s-2","session_date":"2025-03-18","events":[{"turn":"T1","kind":"STATE_UPDATE","subject":"user","text":"Q3 billing migration owner updated to Marcus.","supersedes":"Elena"}]}"#.to_owned()
                }
            } else if sys.starts_with("[REFLECT]") {
                "## 1. Chronological Atomic Timeline\n- [s-1|T1 | 2025-01-12] Severely allergic to peanuts.\n\n## 2. Confirmed User Facts, Goals & Rules\n- [USER_RULE] Severely allergic to peanuts and avoids spicy food.\n- [ASSISTANT_UNCONFIRMED] Suggested almond sauce example only.\n\n## 3. State Updates & Supersessions\n- [s-2|T1] Q3 billing owner: Elena -> Marcus\n\n## 4. Unresolved Contradictions & Denials\n- None.".to_owned()
            } else {
                r#"{"need_card":true,"need_hops":0,"mode":"direct","q2":""}"#.to_owned()
            };
            Json(json!({ "choices": [{ "message": { "content": content } }] }))
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = MemoryModelConfig::new(format!("http://{addr}"), "opensecond-memory-4b-v1");
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem())
        .with_memory_model(cfg)
        .unwrap();

    let allergy = engine
        .remember_at(
            RememberRequest {
                subject: Some("s-1".to_owned()),
                source: Some("s-1".to_owned()),
                title: Some("[2025-01-12] dinner".to_owned()),
                value: "user: I am severely allergic to peanuts and avoid spicy food.\nassistant: Noted.".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let _meeting = engine
        .remember_at(
            RememberRequest {
                subject: Some("s-2".to_owned()),
                source: Some("s-2".to_owned()),
                title: Some("[2025-03-18] roadmap".to_owned()),
                value: "user: Q3 billing migration owner updated from Elena to Marcus.".to_owned(),
                ..Default::default()
            },
            DAY0 + 60,
        )
        .unwrap();

    let rep = engine
        .consolidate_space_async_at(Some("personal"), false, true, DAY0 + 200)
        .await
        .unwrap();
    assert_eq!(rep.backend, "memory_model:opensecond-memory-4b-v1");
    assert_eq!(rep.episode_cards, 2);
    assert!(
        rep.rollups.iter().any(|r| r.kind == RollupKind::TopicArc
            && r.rollup_key == "observational_memory_card"
            && r.body_md.contains("[ASSISTANT_UNCONFIRMED]")),
        "model-backed consolidation must persist Living Observational Memory Card with epistemic tags"
    );

    // Mandatory on_forget scrubbing removes allergy from rollups immediately.
    engine
        .forget_at(
            ForgetRequest {
                space: None,
                fact_id: allergy.fact.id.clone(),
                reason: Some("unlearn".to_owned()),
            },
            DAY0 + 700,
        )
        .unwrap();
    let after = engine.list_rollups(Some("personal"), None).unwrap();
    for card in &after.episode_cards {
        assert!(!card.source_fact_ids.contains(&allergy.fact.id));
    }

    handle.abort();
}

#[test]
fn calibrated_abstention_gate_abstains_on_unsupported_queries_and_accepts_grounded_facts() {
    use opensecond_memory::pipeline::MemoryPipeline;

    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem_with_abstention());

    engine
        .remember_at(
            RememberRequest {
                subject: Some("s-1".to_owned()),
                value: "My favorite weekend hobby is hiking near Sintra in Portugal.".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();

    // Grounded query passes abstention gate cleanly.
    let grounded = engine
        .recall_at(
            RecallRequest {
                query: "What is my favorite weekend hobby in Portugal?".to_owned(),
                limit: Some(5),
                ..Default::default()
            },
            DAY0 + 60,
            None,
        )
        .unwrap();
    assert_eq!(grounded.hits.len(), 1);

    // Unsupported query sharing only generic words ("favorite") MUST abstain cleanly.
    let unsupported = engine
        .recall_at(
            RecallRequest {
                query: "What is the name of my pet hamster and vintage violin?".to_owned(),
                limit: Some(5),
                ..Default::default()
            },
            DAY0 + 120,
            None,
        )
        .unwrap();
    assert!(
        unsupported.hits.is_empty(),
        "unsupported query must abstain cleanly, got {:?}",
        unsupported.hits
    );
}

#[test]
fn pack_recall_snippets_preserves_multi_hit_budget_and_observational_card() {
    use opensecond_memory::pipeline::{MemoryPipeline, pack_recall_snippets};

    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());

    let filler = "assistant: Filler turn about daily errands and scheduling.\n".repeat(120);
    engine
        .remember_at(
            RememberRequest {
                subject: Some("s-1".to_owned()),
                title: Some("[2025-04-02] s-1".to_owned()),
                value: format!(
                    "{filler}user: I prefer astrophysics podcasts on my morning commute.\n"
                ),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    engine
        .remember_at(
            RememberRequest {
                subject: Some("s-2".to_owned()),
                title: Some("[2025-04-10] s-2".to_owned()),
                value: "user: I avoid noisy true crime podcasts during my commute.".to_owned(),
                ..Default::default()
            },
            DAY0 + 60,
        )
        .unwrap();

    let query = "Recommend a podcast for my morning commute.";
    let resp = engine
        .recall_at(
            RecallRequest {
                query: query.to_owned(),
                limit: Some(5),
                ..Default::default()
            },
            DAY0 + 120,
            None,
        )
        .unwrap();
    let card = "## 2. Confirmed User Facts, Goals & Rules\n- [USER_FACT] Prefers astrophysics podcasts on morning commute.";
    let packed = pack_recall_snippets(query, &resp.hits, Some(card), 3_000, 1_200);

    // Observational memory card is prepended AND both session hits survive within 3,000 chars.
    assert_eq!(packed[0].fact_id, "observational_memory");
    assert!(packed[0].text.contains("astrophysics"));
    assert!(
        packed
            .iter()
            .any(|p| p.subject == "s-1" && p.text.contains("astrophysics"))
    );
    assert!(
        packed
            .iter()
            .any(|p| p.subject == "s-2" && p.text.contains("true crime"))
    );
}

#[test]
fn sub_chunking_centered_window_and_multi_query_fanout_work_end_to_end() {
    use opensecond_memory::pipeline::{
        MemoryPipeline, decompose_query, extract_focused_passage, split_turn_chunks,
    };

    // 1. Turn-coherent sub-chunking preserves every line with overlap.
    let transcript = (1..=30)
        .map(|i| format!("user: Turn {i} detailed note about project milestone {i} and logistics."))
        .collect::<Vec<_>>()
        .join("\n");
    let chunks = split_turn_chunks(&transcript, 450, 2);
    assert!(
        chunks.len() >= 4,
        "expected >=4 sub-chunks, got {}",
        chunks.len()
    );
    assert!(chunks.first().unwrap().contains("Turn 1 "));
    assert!(chunks.last().unwrap().contains("Turn 30 "));

    // 2. Centered passage window retains preceding context (e.g. table header before row).
    let filler = "assistant: Unrelated logistics update line.\n".repeat(40);
    let schedule =
        format!("{filler}Day | Morning Shift | Afternoon Shift\nSunday | Open | Nadia\n{filler}");
    let excerpt = extract_focused_passage("Which shift does Nadia work on Sunday?", &schedule, 240);
    assert!(excerpt.contains("Day | Morning Shift | Afternoon Shift"));
    assert!(excerpt.contains("Sunday | Open | Nadia"));

    // 3. Multi-query decomposition fan-out retrieves distinct facts for both sub-queries.
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());

    let lisbon = engine
        .remember_at(
            RememberRequest {
                subject: Some("trip-a".to_owned()),
                value: "user: I attended two jazz concerts in Lisbon during April.".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let madrid = engine
        .remember_at(
            RememberRequest {
                subject: Some("trip-b".to_owned()),
                value: "user: I attended three flamenco shows in Madrid during May.".to_owned(),
                ..Default::default()
            },
            DAY0 + DAY,
        )
        .unwrap();

    let q = "How many concerts and shows did I attend in Lisbon and Madrid?";
    assert!(decompose_query(q).len() >= 2);

    let resp = engine
        .recall_at(
            RecallRequest {
                query: q.to_owned(),
                limit: Some(5),
                ..Default::default()
            },
            DAY0 + 2 * DAY,
            None,
        )
        .unwrap();
    let ids: Vec<&str> = resp.hits.iter().map(|h| h.fact.id.as_str()).collect();
    assert!(ids.contains(&lisbon.fact.id.as_str()));
    assert!(ids.contains(&madrid.fact.id.as_str()));
}

#[test]
fn parent_passage_expansion_and_temporal_date_alignment_work() {
    use opensecond_memory::pipeline::{MemoryPipeline, expand_parent_passage};

    // 1. expand_parent_passage locates a sub-chunk inside a longer parent session and includes
    // surrounding turns on both sides within max_chars.
    let mut lines = Vec::new();
    for i in 1..=30 {
        lines.push(format!(
            "user: Session turn {i} discussing routine topic {i}."
        ));
    }
    lines.push("user: Context lead-in right before the important medical detail.".to_owned());
    lines.push("user: I have a mild lumbar disc strain from weightlifting.".to_owned());
    lines.push("assistant: Let's prioritize low-impact core mobility exercises.".to_owned());
    for i in 34..=60 {
        lines.push(format!(
            "user: Later turn {i} wrapping up the conversation."
        ));
    }
    let parent = lines.join("\n");
    let sub_chunk = "user: I have a mild lumbar disc strain from weightlifting.";
    let expanded = expand_parent_passage("exercise advice for my back", sub_chunk, &parent, 500);
    assert!(expanded.contains("Context lead-in right before"));
    assert!(expanded.contains("mild lumbar disc strain"));
    assert!(expanded.contains("low-impact core mobility"));

    // 2. Explicit query year/month aligns dated memory facts cleanly over stale entries.
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());

    let _old = engine
        .remember_at(
            RememberRequest {
                subject: Some("s-2029".to_owned()),
                title: Some("[2029-03-10] career update".to_owned()),
                value: "My job title at Apex Labs is Senior Analyst.".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let newest = engine
        .remember_at(
            RememberRequest {
                subject: Some("s-2033".to_owned()),
                title: Some("[2033-06-15] career update".to_owned()),
                value: "My job title at Apex Labs is Executive Director.".to_owned(),
                ..Default::default()
            },
            DAY0 + 30 * DAY,
        )
        .unwrap();

    let resp = engine
        .recall_at(
            RecallRequest {
                query: "What is my current job title at Apex Labs as of June 15, 2033?".to_owned(),
                limit: Some(5),
                ..Default::default()
            },
            DAY0 + 35 * DAY,
            None,
        )
        .unwrap();
    assert_eq!(resp.hits[0].fact.id, newest.fact.id);
}

#[tokio::test]
async fn http_reranker_supports_post_rerank_abstention_and_observational_packing() {
    use opensecond_memory::pipeline::{
        MemoryPipeline, RerankConfig, ThresholdAbstentionGate, pack_recall_snippets,
    };

    #[derive(Deserialize)]
    struct RerankReq {
        documents: Vec<String>,
    }

    let app = Router::new().route(
        "/v1/rerank",
        post(|Json(req): Json<RerankReq>| async move {
            let results: Vec<serde_json::Value> = req
                .documents
                .iter()
                .enumerate()
                .map(|(i, doc)| {
                    let score = if doc.to_ascii_lowercase().contains("scoliosis") {
                        3.5_f64
                    } else {
                        -9.5_f64
                    };
                    json!({ "index": i, "relevance_score": score })
                })
                .collect();
            Json(json!({ "results": results }))
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = RerankConfig::new(format!("http://{addr}"), Some("mock-reranker".to_owned()));

    // Post-rerank calibrated abstention gate accepts strong reranked hit and packs observational card.
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(
            MemoryPipeline::multi_subsystem()
                .with_abstention_gate(Arc::new(ThresholdAbstentionGate::for_cross_encoder())),
        )
        .with_http_reranker(cfg)
        .unwrap();

    engine
        .remember_at(
            RememberRequest {
                subject: Some("s1".to_owned()),
                value: "user: I was diagnosed with mild scoliosis.".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    engine
        .remember_at(
            RememberRequest {
                subject: Some("s2".to_owned()),
                value: "user: I drink green tea every morning.".to_owned(),
                ..Default::default()
            },
            DAY0 + 10,
        )
        .unwrap();

    let ok = engine
        .recall(RecallRequest {
            query: "What stretches help with back stiffness? scoliosis tea".to_owned(),
            limit: Some(5),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(ok.hits.len(), 2);
    assert!(ok.hits[0].fact.value.contains("scoliosis"));
    let packed = pack_recall_snippets(
        "What stretches help with back stiffness?",
        &ok.hits,
        Some("- [USER_FACT] Mild scoliosis diagnosed in adolescence."),
        4_000,
        1_200,
    );
    assert!(packed[0].text.contains("scoliosis"));

    handle.abort();
}

#[tokio::test]
async fn iterative_bridge_resolves_two_hop_chain_and_http_extractor_distills_facts() {
    use opensecond_memory::pipeline::{ExtractorConfig, HttpFactExtractor, MemoryPipeline};

    // 1. IterativeBridgeRetriever solves a 2-hop chain with zero lexical overlap between query and Hop-2.
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());

    let filler = "The committee reviewed quarterly shipping records in London. ".repeat(30);
    let hop1 = engine
        .remember_at(
            RememberRequest {
                subject: Some("story-1".to_owned()),
                value: format!("{filler}\nDaniel picked up the football in the hallway.\n{filler}"),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let hop2 = engine
        .remember_at(
            RememberRequest {
                subject: Some("story-2".to_owned()),
                value: format!("{filler}\nDaniel walked straight into the conservatory.\n{filler}"),
                ..Default::default()
            },
            DAY0 + 60,
        )
        .unwrap();

    let resp = engine
        .recall_at(
            RecallRequest {
                query: "Where is the football?".to_owned(),
                limit: Some(5),
                graph_hops: Some(2),
                ..Default::default()
            },
            DAY0 + 120,
            None,
        )
        .unwrap();
    let ids: Vec<&str> = resp.hits.iter().map(|h| h.fact.id.as_str()).collect();
    assert!(ids.contains(&hop1.fact.id.as_str()));
    assert!(
        ids.contains(&hop2.fact.id.as_str()),
        "2-hop bridge entity 'Daniel' must surface Hop-2 conservatory fact, got {ids:?}"
    );

    // 2. HttpFactExtractor distills category-tagged atomic facts and user traits via OpenAI-compat endpoint.
    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            Json(json!({
                "choices": [{
                    "message": {
                        "content": "{\"facts\":[{\"category\":\"plant\",\"entity\":\"user\",\"fact\":\"Acquired a monstera deliciosa from sister\",\"date_hint\":\"2025-05-01\",\"is_update\":false}],\"traits\":[\"Avoids heavy fatty meals due to gallstone removal surgery\"]}"
                    }
                }]
            }))
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let extractor = HttpFactExtractor::new(ExtractorConfig::new(
        format!("http://{addr}"),
        "mock-extractor",
    ))
    .unwrap();
    let extracted = extractor
        .extract_session(
            "2025-05-01",
            "user: My sister gifted me a monstera deliciosa and I avoid fatty meals after gallstone surgery.",
        )
        .await
        .unwrap();
    assert_eq!(extracted.facts.len(), 1);
    assert_eq!(extracted.facts[0].category, "plant");
    assert!(
        extracted
            .format_facts_block("2025-05-01")
            .unwrap()
            .contains("[plant]")
    );
    assert!(
        extracted
            .format_traits_block("2025-05-01")
            .unwrap()
            .contains("gallstone")
    );

    handle.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cross_project_multi_space_recall_hydration_and_isolation() {
    use opensecond_memory::MemoryPipeline;
    use opensecond_memory::store::now_unix_secs;

    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("cross_project.db");

    // Seed facts across personal, engineering, proj:alpha, proj:beta, and restricted client:secret.
    {
        let mut seed = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();
        seed.remember(RememberRequest {
            space: Some("personal".to_owned()),
            title: Some("Coffee preference".to_owned()),
            value: "Owner prefers oat milk flat whites without sugar".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
        seed.remember(RememberRequest {
            space: Some("engineering".to_owned()),
            title: Some("Deployment gateway".to_owned()),
            value: "Nebula gateway uses mTLS on port 9443 across every service".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
        seed.remember(RememberRequest {
            space: Some("proj:alpha".to_owned()),
            title: Some("Alpha Nebula config".to_owned()),
            value: "Project Alpha routes checkout traffic through Nebula gateway".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
        seed.remember(RememberRequest {
            space: Some("proj:beta".to_owned()),
            title: Some("Beta Nebula telemetry".to_owned()),
            value: "Project Beta exports Nebula gateway latency histograms to Prometheus"
                .to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
        seed.remember(RememberRequest {
            space: Some("client:secret".to_owned()),
            title: Some("Client NDA Nebula key".to_owned()),
            value: "Top secret Nebula client token MUST NEVER LEAK".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    }

    // Reopen on-disk DB with extended multi-Space read policy (proj:beta is read-only) and SOTA pipeline.
    let policy = AccessPolicy::from_extended_flags(
        &[
            "personal".to_owned(),
            "engineering".to_owned(),
            "proj:alpha".to_owned(),
        ],
        &["proj:beta".to_owned()],
        Some("proj:alpha"),
        false,
    )
    .unwrap();
    let mut engine = MemoryEngine::open(&db, policy, None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem_with_abstention());

    // Omitting space searches across all 4 allowed Spaces and NEVER leaks client:secret.
    let resp = engine
        .recall(RecallRequest {
            query: "Nebula gateway".to_owned(),
            active_space: Some("proj:alpha".to_owned()),
            limit: Some(10),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!resp.abstained);
    let spaces_hit: Vec<&str> = resp.hits.iter().map(|h| h.fact.space.as_str()).collect();
    assert!(spaces_hit.contains(&"engineering"), "got {spaces_hit:?}");
    assert!(spaces_hit.contains(&"proj:alpha"), "got {spaces_hit:?}");
    assert!(spaces_hit.contains(&"proj:beta"), "got {spaces_hit:?}");
    assert!(
        !spaces_hit.contains(&"client:secret"),
        "restricted Space leaked: {spaces_hit:?}"
    );

    // Default writes land in --write-space (proj:alpha), and writes to read-only proj:beta are refused.
    let written = engine
        .remember(RememberRequest {
            title: Some("Alpha canary".to_owned()),
            value: "Canary deployment rolls out at 10 percent first".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(written.fact.space, "proj:alpha");
    assert!(
        engine
            .remember(RememberRequest {
                space: Some("proj:beta".to_owned()),
                value: "Should fail on read-only Space".to_owned(),
                ..Default::default()
            })
            .await
            .is_err()
    );

    // Forget-Everywhere scrubs the canary fact across the SOTA pipeline.
    engine
        .forget_at(
            ForgetRequest {
                space: Some("proj:alpha".to_owned()),
                fact_id: written.fact.id.clone(),
                reason: Some("test scrub".to_owned()),
            },
            now_unix_secs(),
        )
        .unwrap();
    let after_forget = engine
        .recall(RecallRequest {
            query: "Canary deployment 10 percent".to_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        after_forget
            .hits
            .iter()
            .all(|h| h.fact.id != written.fact.id),
        "forgotten fact must never reappear"
    );
}

#[tokio::test]
async fn ingest_write_gate_dedup_and_idempotent_markdown_import() {
    use opensecond_memory::types::{IngestRequest, WriteGateAction};

    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None).unwrap();

    // 1. Ingest twice -> second call deduplicates via semantic write-gate (NOOP).
    let text = "- Always run cargo clippy with warnings denied before merging.\n- Decided to standardize all services on Rust edition 2024.";
    let first = engine
        .ingest_text(
            IngestRequest {
                space: Some("engineering".to_owned()),
                text: text.to_owned(),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(first.extracted, 2);
    assert_eq!(first.stored, 2);
    assert_eq!(first.skipped_noop, 0);

    let second = engine
        .ingest_text(
            IngestRequest {
                space: Some("engineering".to_owned()),
                text: text.to_owned(),
                ..Default::default()
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(second.stored, 0);
    assert_eq!(second.skipped_noop, 2);
    assert!(
        second
            .decisions
            .iter()
            .all(|d| d.action == WriteGateAction::Noop)
    );

    // 2. Idempotent markdown directory import skips secret-like filenames.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("architecture.md"),
        "# Microkernel\nThe server stays a thin microkernel with external plugins.\n## Spaces\nStrict Space boundaries isolate private context.\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("prod_secrets.md"),
        "# Secrets\nAPI_KEY=should_never_be_imported_into_memory\n",
    )
    .unwrap();

    let imp1 = engine
        .import_markdown_path(dir.path(), Some("engineering"), false)
        .await
        .unwrap();
    assert_eq!(imp1.files_scanned, 1);
    assert_eq!(imp1.files_skipped, 1);
    assert_eq!(imp1.stored, 2);
    assert_eq!(imp1.skipped_noop, 0);

    let imp2 = engine
        .import_markdown_path(dir.path(), Some("engineering"), false)
        .await
        .unwrap();
    assert_eq!(imp2.stored, 0);
    assert_eq!(imp2.skipped_noop, 2);
}

#[test]
#[allow(clippy::too_many_lines)]
fn hierarchical_consolidation_persists_isolates_spaces_and_scrubs_on_forget() {
    use opensecond_memory::pipeline::MemoryPipeline;
    use opensecond_memory::types::RollupKind;

    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("consolidate.db");

    let mut engine = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());

    let f_orchid = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                subject: Some("sess_1".to_owned()),
                source: Some("sess_1".to_owned()),
                category: Some("plants".to_owned()),
                title: Some("[2025-05-02] Nursery visit".to_owned()),
                value: "user: I bought a purple orchid at the neighborhood nursery today.\nassistant: Enjoy your orchid!".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let _f_snake = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                subject: Some("sess_2".to_owned()),
                source: Some("sess_2".to_owned()),
                category: Some("plants".to_owned()),
                title: Some("[2025-05-11] Gift".to_owned()),
                value:
                    "user: My sister gifted me a snake plant and a basil plant.\nassistant: Lovely!"
                        .to_owned(),
                ..Default::default()
            },
            DAY0 + 86_400,
        )
        .unwrap();
    // Separate tenant Space must never leak into personal rollups.
    let _f_secret = engine
        .remember_at(
            RememberRequest {
                space: Some("tenant_b".to_owned()),
                subject: Some("sess_b1".to_owned()),
                source: Some("sess_b1".to_owned()),
                category: Some("plants".to_owned()),
                title: Some("[2025-05-12] Secret Greenhouse".to_owned()),
                value: "user: I bought a rare monstera in tenant_b secret greenhouse.".to_owned(),
                ..Default::default()
            },
            DAY0 + 90_000,
        )
        .unwrap();

    // 1. Dry-run preview does not persist rows.
    let dry = engine
        .consolidate_space_at(Some("personal"), true, true, DAY0 + 100_000)
        .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.episode_cards, 2);
    assert!(dry.living_rollups >= 2);
    let before = engine.list_rollups(Some("personal"), None).unwrap();
    assert_eq!(before.living_rollups.len(), 0);

    // 2. Real consolidation persists L1 Episode Cards + L2 Living Rollups strictly scoped to personal.
    let rep = engine
        .consolidate_space_at(Some("personal"), false, true, DAY0 + 100_000)
        .unwrap();
    assert!(!rep.dry_run);
    assert_eq!(rep.episode_cards, 2);
    assert!(
        rep.rollups
            .iter()
            .any(|r| r.kind == RollupKind::CategoryInventory && r.rollup_key == "plants")
    );
    assert!(
        rep.rollups
            .iter()
            .any(|r| r.kind == RollupKind::TopicArc && r.rollup_key == "chronological_arc")
    );
    for r in &rep.rollups {
        assert!(!r.body_md.contains("monstera") && !r.body_md.contains("tenant_b"));
    }

    // 3. Reopening the DB hydrates persisted rollups cleanly.
    drop(engine);
    let mut reopened = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem());
    reopened.hydrate_pipeline().unwrap();
    let matched = reopened
        .matching_rollups(Some("personal"), "How many plants did I acquire?", 3)
        .unwrap();
    assert!(
        matched
            .iter()
            .any(|r| r.kind == RollupKind::CategoryInventory && r.body_md.contains("orchid")),
        "reopened DB must hydrate persisted plant rollup, got: {matched:?}"
    );

    // 4. Mandatory cascading forget scrubs f_orchid from SQLite episode_cards, living_rollups, AND live cache!
    reopened
        .forget_at(
            ForgetRequest {
                space: Some("personal".to_owned()),
                fact_id: f_orchid.fact.id.clone(),
                reason: Some("privacy test".to_owned()),
            },
            DAY0 + 200_000,
        )
        .unwrap();

    let after_db = reopened.list_rollups(Some("personal"), None).unwrap();
    for card in &after_db.episode_cards {
        assert!(
            !card.source_fact_ids.contains(&f_orchid.fact.id),
            "forgotten fact leaked into SQLite episode_card: {card:?}"
        );
    }
    for rollup in &after_db.living_rollups {
        assert!(
            !rollup.source_fact_ids.contains(&f_orchid.fact.id)
                && !rollup.body_md.contains(&f_orchid.fact.id),
            "forgotten fact leaked into SQLite living_rollup: {rollup:?}"
        );
    }
    let after_live = reopened
        .matching_rollups(Some("personal"), "How many plants did I acquire?", 3)
        .unwrap();
    for rollup in &after_live {
        assert!(
            !rollup.source_fact_ids.contains(&f_orchid.fact.id)
                && !rollup.body_md.contains("orchid"),
            "forgotten fact leaked into live pipeline rollup: {rollup:?}"
        );
    }
    assert!(
        after_live
            .iter()
            .any(|r| r.body_md.contains("snake plant") || r.body_md.contains("basil")),
        "surviving facts must remain intact after scrubbing f_orchid: {after_live:?}"
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn recall_gate_second_hop_surfaces_contradiction_respects_space_and_forget() {
    use opensecond_memory::pipeline::{MemoryModelConfig, MemoryPipeline};

    let app = Router::new().route(
        "/v1/chat/completions",
        post(|| async move {
            Json(json!({
                "choices": [{
                    "message": {
                        "content": r#"{"need_card":true,"need_hops":1,"mode":"contradiction","q2":"never obtained"}"#
                    }
                }]
            }))
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = MemoryModelConfig::new(format!("http://{addr}"), "opensecond-memory-4b-v1");
    let mut engine = MemoryEngine::open_in_memory(AccessPolicy::unrestricted(false), None)
        .unwrap()
        .with_pipeline(MemoryPipeline::multi_subsystem())
        .with_memory_model(cfg)
        .unwrap();

    let aff = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                subject: Some("s1".to_owned()),
                title: Some("[2025-02-01] API setup".to_owned()),
                value: "user: I configured OPENWEATHER_API_KEY in .env for the weather widget."
                    .to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let den = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                subject: Some("s2".to_owned()),
                title: Some("[2025-02-05] Clarify".to_owned()),
                value: "user: Actually I have never obtained credentials for this project."
                    .to_owned(),
                ..Default::default()
            },
            DAY0 + 100,
        )
        .unwrap();
    // Cross-tenant Space denial must NEVER leak into personal.
    let _other = engine
        .remember_at(
            RememberRequest {
                space: Some("tenant_b".to_owned()),
                subject: Some("sb1".to_owned()),
                title: Some("[2025-02-06] Tenant B".to_owned()),
                value: "user: Tenant B has never obtained SECRET_LEAK_XYZ.".to_owned(),
                ..Default::default()
            },
            DAY0 + 200,
        )
        .unwrap();

    let resp = engine
        .recall(RecallRequest {
            space: Some("personal".to_owned()),
            query: "OPENWEATHER_API_KEY weather widget".to_owned(),
            limit: Some(10),
            ..Default::default()
        })
        .await
        .unwrap();

    let ids: Vec<&str> = resp.hits.iter().map(|h| h.fact.id.as_str()).collect();
    assert!(ids.contains(&aff.fact.id.as_str()));
    assert!(
        ids.contains(&den.fact.id.as_str()),
        "[RECALL_GATE] hop-2 q2 must pull the lexically disjoint denial fact, got: {ids:?}"
    );
    assert!(
        resp.hits
            .iter()
            .all(|h| !h.fact.value.contains("SECRET_LEAK_XYZ")),
        "[RECALL_GATE] must strictly respect Space isolation"
    );

    // Forgetting the denial prevents it from resurfacing on hop-2.
    engine
        .forget_at(
            ForgetRequest {
                space: Some("personal".to_owned()),
                fact_id: den.fact.id.clone(),
                reason: Some("retract denial".to_owned()),
            },
            DAY0 + 400,
        )
        .unwrap();
    let after = engine
        .recall(RecallRequest {
            space: Some("personal".to_owned()),
            query: "OPENWEATHER_API_KEY weather widget".to_owned(),
            limit: Some(10),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        after.hits.iter().all(|h| h.fact.id != den.fact.id),
        "forgotten denial must never resurface via [RECALL_GATE]"
    );

    handle.abort();
}

#[test]
fn unicode_subjects_and_subjectless_notes_do_not_collide() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("unicode_slots.db");
    let mut engine = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();

    // 1. Distinct Arabic subjects with the same attribute must keep separate slots.
    let sara = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                subject: Some("سارة".to_owned()),
                attribute: Some("city".to_owned()),
                value: "Amman".to_owned(),
                ..Default::default()
            },
            DAY0,
        )
        .unwrap();
    let khaled = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                subject: Some("خالد".to_owned()),
                attribute: Some("city".to_owned()),
                value: "Riyadh".to_owned(),
                ..Default::default()
            },
            DAY0 + 10,
        )
        .unwrap();
    assert_ne!(sara.slot_key, khaled.slot_key);
    assert_eq!(khaled.superseded_fact_ids.len(), 0);

    // 2. Subjectless notes sharing a 48+ char prefix and Arabic notes keep distinct slots.
    let shared_prefix = "Architecture decision for the standalone service — section detail:";
    let note_a = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                value: format!("{shared_prefix} alpha choice uses SQLite WAL."),
                ..Default::default()
            },
            DAY0 + 20,
        )
        .unwrap();
    let note_b = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                value: format!("{shared_prefix} beta choice uses Postgres."),
                ..Default::default()
            },
            DAY0 + 30,
        )
        .unwrap();
    assert_ne!(note_a.slot_key, note_b.slot_key);
    assert_eq!(note_b.superseded_fact_ids.len(), 0);

    let ar_a = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                value: "ملاحظة مهمة عن موعد الاجتماع الأول".to_owned(),
                ..Default::default()
            },
            DAY0 + 40,
        )
        .unwrap();
    let ar_b = engine
        .remember_at(
            RememberRequest {
                space: Some("personal".to_owned()),
                value: "ملاحظة أخرى عن قائمة التسوق".to_owned(),
                ..Default::default()
            },
            DAY0 + 50,
        )
        .unwrap();
    assert_ne!(ar_a.slot_key, ar_b.slot_key);
    assert_eq!(ar_b.superseded_fact_ids.len(), 0);
}

#[test]
fn markdown_section_attributes_do_not_fuzzily_merge() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("section_slots.db");
    let mut engine = MemoryEngine::open(&db, AccessPolicy::unrestricted(false), None).unwrap();

    let sec1 = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                subject: Some("microkernel-architecture".to_owned()),
                attribute: Some("section_1_core_kernel_boundary".to_owned()),
                value: "Core kernel owns auth, spaces, and traits.".to_owned(),
                ..Default::default()
            },
            DAY0 + 60,
        )
        .unwrap();
    let sec2 = engine
        .remember_at(
            RememberRequest {
                space: Some("engineering".to_owned()),
                subject: Some("microkernel-architecture".to_owned()),
                attribute: Some("section_2_core_kernel_plugins".to_owned()),
                value: "Plugins own storage, retrieval, and reranking.".to_owned(),
                ..Default::default()
            },
            DAY0 + 70,
        )
        .unwrap();
    assert_ne!(sec1.slot_key, sec2.slot_key);
    assert_eq!(sec2.superseded_fact_ids.len(), 0);
}
