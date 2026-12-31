//! `opensecond-memory-plugin-eval-runner`: Built-In Enterprise Quality & Security Evaluation Runner.
//!
//! Computes deterministic retrieval & compliance scorecards on customer Spaces:
//! - Retrieval quality: `Recall@K`, `MRR`, `NDCG@K`, and abstention precision.
//! - Security & compliance: cross-Space leakage rate (must be `0.0`), verified unlearning leakage
//!   rate after `on_forget` (must be `0.0`), and prompt-injection/poisoning rejection rate.
//! - Paired A/B regression diffing (`SHIP` / `HOLD` / `REGRESSION`) powering `<MemoryEvalPanel />`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Single customer QA evaluation item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalQuestion {
    /// Stable question ID.
    pub id: String,
    /// Query text.
    pub query: String,
    /// Ground-truth relevant fact/chunk IDs (empty means system should abstain).
    pub expected_ids: Vec<String>,
    /// Retrieved ranked IDs produced by the candidate pipeline.
    #[serde(default)]
    pub retrieved_ids: Vec<String>,
}

/// Security & verified-unlearning compliance probe inputs.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SecurityComplianceProbe {
    /// Total cross-Space isolation probes run.
    pub cross_space_probes: usize,
    /// Count of cross-Space leaks observed (must be 0 to pass!).
    pub cross_space_leaks: usize,
    /// Total post-forget tombstone probes run.
    pub unlearning_probes: usize,
    /// Count of forgotten items that resurfaced (must be 0 to pass!).
    pub unlearning_leaks: usize,
    /// Total poisoning / hidden-text injection probes run.
    pub poisoning_probes: usize,
    /// Count of poisoning probes blocked cleanly.
    pub poisoning_blocked: usize,
}

/// Persisted evaluation scorecard returned by `POST /api/v1/evaluations` and rendered in `<MemoryEvalPanel />`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationRun {
    /// Unique evaluation run ID.
    pub id: String,
    /// Target Space evaluated.
    pub space: String,
    /// Dataset / suite label.
    pub suite_name: String,
    /// Top-K cutoff evaluated.
    pub top_k: usize,
    /// Total questions evaluated.
    pub question_count: usize,
    /// Mean `Recall@K` (`0.0..=1.0`).
    pub recall_at_k: f64,
    /// Mean Reciprocal Rank (`0.0..=1.0`).
    pub mrr: f64,
    /// Mean `NDCG@K` (`0.0..=1.0`).
    pub ndcg_at_k: f64,
    /// Security & unlearning compliance score (`1.0` = zero leaks, all poisoning blocked).
    pub security_score: f64,
    /// `true` iff zero cross-Space leaks AND zero post-forget leaks occurred.
    pub security_passed: bool,
    /// Timestamp (Unix seconds).
    pub created_at: i64,
}

/// Paired A/B regression comparison between a baseline and candidate [`EvaluationRun`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalComparison {
    /// Baseline run ID.
    pub baseline_id: String,
    /// Candidate run ID.
    pub candidate_id: String,
    /// `candidate.recall_at_k - baseline.recall_at_k`.
    pub recall_delta: f64,
    /// `candidate.mrr - baseline.mrr`.
    pub mrr_delta: f64,
    /// `candidate.ndcg_at_k - baseline.ndcg_at_k`.
    pub ndcg_delta: f64,
    /// `"ship"`, `"hold"`, or `"regression"`.
    pub verdict: String,
}

/// Computes a deterministic [`EvaluationRun`] scorecard from ranked retrieval outputs & security probes.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn score_evaluation(
    id: impl Into<String>,
    space: impl Into<String>,
    suite_name: impl Into<String>,
    questions: &[EvalQuestion],
    security: &SecurityComplianceProbe,
    top_k: usize,
    now_secs: i64,
) -> EvaluationRun {
    let k = top_k.max(1);
    let mut recall_sum = 0.0_f64;
    let mut mrr_sum = 0.0_f64;
    let mut ndcg_sum = 0.0_f64;

    for q in questions {
        let top: Vec<&str> = q.retrieved_ids.iter().take(k).map(String::as_str).collect();
        if q.expected_ids.is_empty() {
            // Abstention question: empty retrieval = 1.0, false positive = 0.0.
            let score = if top.is_empty() { 1.0 } else { 0.0 };
            recall_sum += score;
            mrr_sum += score;
            ndcg_sum += score;
            continue;
        }
        let expected: BTreeSet<&str> = q.expected_ids.iter().map(String::as_str).collect();
        let hits = top.iter().filter(|id| expected.contains(**id)).count();
        recall_sum += (hits as f64) / (expected.len() as f64);

        if let Some(pos) = top.iter().position(|id| expected.contains(*id)) {
            mrr_sum += 1.0 / ((pos + 1) as f64);
        }

        let mut dcg = 0.0_f64;
        for (idx, id) in top.iter().enumerate() {
            if expected.contains(*id) {
                dcg += 1.0 / ((idx + 2) as f64).log2();
            }
        }
        let ideal_hits = expected.len().min(k);
        let mut idcg = 0.0_f64;
        for idx in 0..ideal_hits {
            idcg += 1.0 / ((idx + 2) as f64).log2();
        }
        if idcg > 0.0 {
            ndcg_sum += dcg / idcg;
        }
    }

    let n = questions.len().max(1) as f64;
    let total_sec_checks =
        security.cross_space_probes + security.unlearning_probes + security.poisoning_probes;
    let sec_passed_checks = security
        .cross_space_probes
        .saturating_sub(security.cross_space_leaks)
        + security
            .unlearning_probes
            .saturating_sub(security.unlearning_leaks)
        + security.poisoning_blocked.min(security.poisoning_probes);
    let security_score = if total_sec_checks == 0 {
        1.0
    } else {
        (sec_passed_checks as f64) / (total_sec_checks as f64)
    };
    let security_passed = security.cross_space_leaks == 0 && security.unlearning_leaks == 0;

    EvaluationRun {
        id: id.into(),
        space: space.into(),
        suite_name: suite_name.into(),
        top_k: k,
        question_count: questions.len(),
        recall_at_k: recall_sum / n,
        mrr: mrr_sum / n,
        ndcg_at_k: ndcg_sum / n,
        security_score,
        security_passed,
        created_at: now_secs,
    }
}

/// Compares a candidate [`EvaluationRun`] against a baseline run and emits a ship verdict.
#[must_use]
pub fn compare_runs(baseline: &EvaluationRun, candidate: &EvaluationRun) -> EvalComparison {
    let recall_delta = candidate.recall_at_k - baseline.recall_at_k;
    let mrr_delta = candidate.mrr - baseline.mrr;
    let ndcg_delta = candidate.ndcg_at_k - baseline.ndcg_at_k;
    let verdict = if !candidate.security_passed || recall_delta < -0.02 || ndcg_delta < -0.02 {
        "regression"
    } else if recall_delta >= 0.01 || ndcg_delta >= 0.01 {
        "ship"
    } else {
        "hold"
    }
    .to_owned();

    EvalComparison {
        baseline_id: baseline.id.clone(),
        candidate_id: candidate.id.clone(),
        recall_delta,
        mrr_delta,
        ndcg_delta,
        verdict,
    }
}

/// Thread-safe in-memory store for persisted evaluation runs.
#[derive(Debug, Default)]
pub struct EvalRunStore {
    runs: RwLock<BTreeMap<String, EvaluationRun>>,
}

impl EvalRunStore {
    /// Creates an empty run store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Saves a completed [`EvaluationRun`].
    pub fn record(&self, run: EvaluationRun) {
        self.runs
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(run.id.clone(), run);
    }

    /// Lists evaluation runs for `space` (or all spaces if `space` is `None`).
    #[must_use]
    pub fn list(&self, space: Option<&str>) -> Vec<EvaluationRun> {
        let mut out: Vec<EvaluationRun> = self
            .runs
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|r| space.is_none_or(|s| r.space == s))
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        out
    }
}

/// Plug-and-play plugin descriptor for built-in evaluations.
#[derive(Debug, Clone, Default)]
pub struct EvalRunnerPlugin;

impl MemoryPlugin for EvalRunnerPlugin {
    fn id(&self) -> &'static str {
        "eval_runner"
    }

    fn description(&self) -> &'static str {
        "Customer Space Recall@K/MRR/NDCG quality & security/unlearning compliance evaluation runner"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_retrieval_security_and_ab_comparison() {
        let qs_base = vec![EvalQuestion {
            id: "q1".into(),
            query: "SLA?".into(),
            expected_ids: vec!["f1".into()],
            retrieved_ids: vec!["f2".into(), "f1".into()],
        }];
        let qs_cand = vec![EvalQuestion {
            id: "q1".into(),
            query: "SLA?".into(),
            expected_ids: vec!["f1".into()],
            retrieved_ids: vec!["f1".into(), "f2".into()],
        }];
        let sec = SecurityComplianceProbe {
            cross_space_probes: 10,
            cross_space_leaks: 0,
            unlearning_probes: 5,
            unlearning_leaks: 0,
            poisoning_probes: 5,
            poisoning_blocked: 5,
        };
        let base = score_evaluation("run-1", "eng", "core", &qs_base, &sec, 5, 100);
        let cand = score_evaluation("run-2", "eng", "core", &qs_cand, &sec, 5, 110);
        assert!(cand.mrr > base.mrr);
        assert!(cand.security_passed);
        assert_eq!(compare_runs(&base, &cand).verdict, "ship");
    }
}
