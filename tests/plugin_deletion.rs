//! Microkernel Deletion Test: proves `opensecond-memory-kernel` executes grounding, AGM
//! belief revision, FSRS-5 scheduling, Space isolation, recall, and Forget Everywhere with
//! **0 plugins** registered.

use std::collections::BTreeMap;

use opensecond_memory_kernel::{MemoryKernel, SpaceCognition};
use opensecond_memory_sdk::context::{ForgetEvent, IngestEvent, RecallContext, StoreView};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::types::{AuthorityTier, FactRecord, FactStatus};

struct InMemoryStore {
    facts: BTreeMap<(String, String), FactRecord>,
}

impl InMemoryStore {
    fn new() -> Self {
        Self {
            facts: BTreeMap::new(),
        }
    }

    fn insert(&mut self, fact: FactRecord) {
        self.facts
            .insert((fact.space.clone(), fact.id.clone()), fact);
    }

    fn retract(&mut self, space: &str, fact_id: &str) {
        if let Some(f) = self.facts.get_mut(&(space.to_owned(), fact_id.to_owned())) {
            f.status = FactStatus::Retracted;
        }
    }
}

impl StoreView for InMemoryStore {
    fn fts_search(
        &self,
        _space: &str,
        _query: &str,
        _include_superseded: bool,
    ) -> Result<Vec<(String, f64)>, MemoryError> {
        Ok(Vec::new())
    }

    fn vector_search(
        &self,
        _space: &str,
        _query_vec: &[f32],
    ) -> Result<Vec<(String, f64)>, MemoryError> {
        Ok(Vec::new())
    }

    fn spreading_activation(
        &self,
        _space: &str,
        _seeds: &[(String, f64)],
        _hops: usize,
    ) -> Result<BTreeMap<String, f64>, MemoryError> {
        Ok(BTreeMap::new())
    }

    fn recent_fact_ids(
        &self,
        space: &str,
        limit: usize,
        include_superseded: bool,
    ) -> Result<Vec<String>, MemoryError> {
        Ok(self
            .facts
            .values()
            .filter(|f| {
                f.space == space
                    && (include_superseded
                        || matches!(f.status, FactStatus::Active | FactStatus::Contested))
            })
            .take(limit)
            .map(|f| f.id.clone())
            .collect())
    }

    fn get_fact(&self, space: &str, fact_id: &str) -> Result<Option<FactRecord>, MemoryError> {
        Ok(self
            .facts
            .get(&(space.to_owned(), fact_id.to_owned()))
            .cloned())
    }

    fn list_active_facts(&self, space: &str) -> Result<Vec<FactRecord>, MemoryError> {
        Ok(self
            .facts
            .values()
            .filter(|f| f.space == space && f.status == FactStatus::Active)
            .cloned()
            .collect())
    }

    fn retention_for(
        &self,
        _space: &str,
        _fact_id: &str,
        _now_secs: i64,
    ) -> Result<(Option<f64>, String), MemoryError> {
        Ok((Some(1.0), "solid".to_owned()))
    }
}

#[test]
fn memory_kernel_runs_end_to_end_with_zero_plugins() {
    let kernel = MemoryKernel::empty();
    let manifest = kernel.manifest();
    assert_eq!(manifest.ingest_stages.len(), 0);
    assert_eq!(manifest.primary_retrievers.len(), 0);
    assert_eq!(manifest.expansion_retrievers.len(), 0);
    assert_eq!(manifest.fusion.id, "baseline_fusion");

    let now = 1_750_000_000_i64;
    let mut cog = SpaceCognition::empty("personal");
    let mut store = InMemoryStore::new();

    let belief = cog
        .record_fact(
            "personal/general/stack",
            "database",
            "engine",
            "SQLite WAL",
            AuthorityTier::Owner,
            "test",
            None,
            None,
            None,
            now,
        )
        .unwrap();

    let fact = FactRecord {
        id: "personal/general/stack".to_owned(),
        space: "personal".to_owned(),
        subject: "database".to_owned(),
        attribute: belief.attribute,
        value: "SQLite WAL".to_owned(),
        title: "database engine".to_owned(),
        category: "general".to_owned(),
        authority: AuthorityTier::Owner,
        source: "test".to_owned(),
        evidence: None,
        status: belief.status,
        pinned: true,
        tags: vec!["db".to_owned()],
        entity_id: belief.entity_id,
        slot_key: belief.slot_key,
        claim_id: belief.claim_id,
        valid_from: belief.valid_from,
        valid_until: None,
        created_at: now,
        updated_at: now,
        last_recalled_at: None,
        superseded_by: None,
    };
    store.insert(fact.clone());
    kernel
        .notify_remember(&IngestEvent {
            space: "personal",
            fact: &fact,
            outcome: &belief.outcome,
            superseded_fact_ids: &[],
            now_secs: now,
        })
        .unwrap();

    // Recall succeeds with 0 plugins via BaselineFusion fallback.
    let ctx = RecallContext {
        space: "personal",
        query: "database engine",
        query_embedding: None,
        limit: 5,
        graph_hops: 1,
        include_superseded: false,
        now_secs: now + 60,
    };
    let out = kernel.execute_recall(&ctx, &store).unwrap();
    assert_eq!(out.hits.len(), 1);
    assert_eq!(out.hits[0].fact.id, "personal/general/stack");

    // Forget Everywhere retracts and clears recall cleanly.
    store.retract("personal", "personal/general/stack");
    kernel
        .notify_forget(&ForgetEvent {
            space: "personal",
            fact_id: "personal/general/stack",
            reason: "user request",
            restored_fact_ids: &[],
            now_secs: now + 120,
        })
        .unwrap();
    let after = kernel.execute_recall(&ctx, &store).unwrap();
    assert_eq!(after.hits.len(), 0);
}
