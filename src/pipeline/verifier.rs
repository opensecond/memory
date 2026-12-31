//! Model-driven Bounded Recall Gate (`[RECALL_GATE]`) execution.
//!
//! Replaces English-only heuristic gap rules with a single bounded Space-scoped second-hop
//! lookup driven by [`crate::pipeline::memory_model::RecallGateDecision`] emitted by the
//! local cognitive memory model (`opensecond-memory-4b-v1`).
//!
//! When no local memory model is configured (offline mode), recall stays on the zero-overhead
//! fast path without executing English-only keyword heuristics.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::MemoryError;
use crate::pipeline::context::{RecallContext, StoreView};
use crate::pipeline::memory_model::{RecallGateDecision, RecallGateMode};
use crate::types::{FactStatus, RecallHit};

/// Hard-bounded configuration for model-driven Step-2 Recall Gate augmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundedVerificationConfig {
    /// Maximum newly injected second-hop hits per recall (default `3`).
    pub max_injected_hits: usize,
    /// Number of top Stage-1 hits summarized into the `[RECALL_GATE]` prompt (default `6`).
    pub inspect_top_n: usize,
}

impl Default for BoundedVerificationConfig {
    fn default() -> Self {
        Self {
            max_injected_hits: 3,
            inspect_top_n: 6,
        }
    }
}

/// Observability trace recorded on [`crate::pipeline::PipelineRecallOutcome`] when the local
/// `[RECALL_GATE]` router evaluates or augments a recall turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationTrace {
    /// `true` when the local `[RECALL_GATE]` executed a second-hop query.
    pub triggered: bool,
    /// Predicted cognitive recall mode from `[RECALL_GATE]`, if called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_mode: Option<RecallGateMode>,
    /// Whether `[RECALL_GATE]` requested attaching L2 observational rollups.
    #[serde(default)]
    pub need_card: bool,
    /// Bridge query executed on hop 2 (at most 1 query).
    pub micro_queries_run: Vec<String>,
    /// Fact IDs newly injected by the bounded hop-2 lookup.
    pub added_fact_ids: Vec<String>,
}

/// Executes at most one bounded Space-scoped second-hop retrieval for `decision.q2` and
/// merges up to `config.max_injected_hits` novel facts into `hits`.
///
/// Strictly enforces Space isolation via `store` (`ctx.space`) and never resurrects
/// retracted or superseded facts unless `ctx.include_superseded` is `true`.
///
/// # Errors
///
/// Propagates storage errors from `store.search_fts`.
pub fn apply_recall_gate_hop(
    ctx: &RecallContext<'_>,
    store: &dyn StoreView,
    decision: &RecallGateDecision,
    config: BoundedVerificationConfig,
    hits: &mut Vec<RecallHit>,
) -> Result<VerificationTrace, MemoryError> {
    let mut trace = VerificationTrace {
        triggered: false,
        gate_mode: Some(decision.mode),
        need_card: decision.need_card,
        micro_queries_run: Vec::new(),
        added_fact_ids: Vec::new(),
    };

    if decision.need_hops == 0 || decision.q2.trim().is_empty() || config.max_injected_hits == 0 {
        return Ok(trace);
    }

    let q2 = decision.q2.trim();
    trace.triggered = true;
    trace.micro_queries_run.push(q2.to_owned());

    let seen: BTreeSet<String> = hits.iter().map(|h| h.fact.id.clone()).collect();
    let fts_hits = store.fts_search(ctx.space, q2, ctx.include_superseded)?;
    let anchor_score = hits.last().map_or(0.5, |h| (h.score * 0.92).max(0.15));

    let mut added = 0_usize;
    for (fact_id, raw_score) in fts_hits {
        if added >= config.max_injected_hits {
            break;
        }
        if seen.contains(&fact_id) {
            continue;
        }
        let Some(fact) = store.get_fact(ctx.space, &fact_id)? else {
            continue;
        };
        if !ctx.include_superseded
            && !matches!(fact.status, FactStatus::Active | FactStatus::Contested)
        {
            continue;
        }
        let (ret, health) = store.retention_for(ctx.space, &fact_id, ctx.now_secs)?;
        let hit_score = anchor_score + (raw_score.clamp(0.0, 1.0) * 0.05);
        trace.added_fact_ids.push(fact_id);
        hits.push(RecallHit {
            fact,
            score: hit_score,
            lexical_score: raw_score,
            graph_activation: 0.0,
            embedding_score: None,
            retrievability: ret,
            health,
        });
        added += 1;
    }

    Ok(trace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::memory_model::RecallGateMode;
    use crate::types::{AuthorityTier, FactRecord};

    struct MockStore {
        facts: Vec<FactRecord>,
    }

    impl StoreView for MockStore {
        fn fts_search(
            &self,
            space: &str,
            query: &str,
            _include_superseded: bool,
        ) -> Result<Vec<(String, f64)>, MemoryError> {
            let q = query.to_lowercase();
            let mut out = Vec::new();
            for f in &self.facts {
                if f.space == space
                    && (f.value.to_lowercase().contains(&q) || f.title.to_lowercase().contains(&q))
                {
                    out.push((f.id.clone(), 0.9));
                }
            }
            Ok(out)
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
        ) -> Result<std::collections::BTreeMap<String, f64>, MemoryError> {
            Ok(std::collections::BTreeMap::new())
        }

        fn recent_fact_ids(
            &self,
            _space: &str,
            _limit: usize,
            _include_superseded: bool,
        ) -> Result<Vec<String>, MemoryError> {
            Ok(Vec::new())
        }

        fn get_fact(&self, space: &str, fact_id: &str) -> Result<Option<FactRecord>, MemoryError> {
            Ok(self
                .facts
                .iter()
                .find(|f| f.space == space && f.id == fact_id)
                .cloned())
        }

        fn list_active_facts(&self, space: &str) -> Result<Vec<FactRecord>, MemoryError> {
            Ok(self
                .facts
                .iter()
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
            Ok((Some(0.95), "solid".to_owned()))
        }
    }

    fn mk_fact(space: &str, id: &str, text: &str, status: FactStatus) -> FactRecord {
        FactRecord {
            id: id.to_owned(),
            space: space.to_owned(),
            subject: "user".to_owned(),
            attribute: "note".to_owned(),
            value: text.to_owned(),
            title: id.to_owned(),
            category: "note".to_owned(),
            authority: AuthorityTier::Owner,
            source: "test".to_owned(),
            evidence: None,
            slot_key: format!("{space}/{id}"),
            entity_id: "ent-1".to_owned(),
            claim_id: format!("c-{id}"),
            status,
            superseded_by: None,
            pinned: false,
            valid_from: 100,
            valid_until: None,
            created_at: 100,
            updated_at: 100,
            last_recalled_at: None,
            tags: Vec::new(),
        }
    }

    #[test]
    fn recall_gate_hop_injects_multilingual_bridge_strictly_within_space() {
        let store = MockStore {
            facts: vec![
                mk_fact(
                    "s1",
                    "f1",
                    "وقّعت إذن البائع بقلمي الأزرق",
                    FactStatus::Active,
                ),
                mk_fact("s1", "f2", "أنفي أنني وقّعت إذن البائع", FactStatus::Active),
                mk_fact("s2", "f3", "أنفي أنني وقّعت إذن البائع", FactStatus::Active),
                mk_fact(
                    "s1",
                    "f4",
                    "أنفي أنني وقّعت إذن البائع",
                    FactStatus::Retracted,
                ),
            ],
        };
        let ctx = RecallContext {
            space: "s1",
            query: "هل وقّعت إذن البائع؟",
            query_embedding: None,
            limit: 5,
            graph_hops: 1,
            include_superseded: false,
            now_secs: 200,
        };
        let mut hits = vec![RecallHit {
            fact: store.facts[0].clone(),
            score: 0.9,
            lexical_score: 0.9,
            graph_activation: 0.0,
            embedding_score: None,
            retrievability: Some(0.95),
            health: "solid".to_owned(),
        }];
        let dec = RecallGateDecision {
            need_card: true,
            need_hops: 1,
            mode: RecallGateMode::Contradiction,
            q2: "أنفي".to_owned(),
        };
        let trace = apply_recall_gate_hop(
            &ctx,
            &store,
            &dec,
            BoundedVerificationConfig::default(),
            &mut hits,
        )
        .unwrap();
        assert!(trace.triggered);
        assert_eq!(trace.gate_mode, Some(RecallGateMode::Contradiction));
        assert_eq!(trace.added_fact_ids, vec!["f2".to_owned()]);
        assert_eq!(hits.len(), 2);
    }
}
