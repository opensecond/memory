//! Concept graph traversal, spreading activation, and FSRS-5 retention helpers
//! built directly on `opensecond-mnemonic`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use opensecond_mnemonic::{
    Concept, ConceptGraph, ConceptHealth, ConceptId, ConceptLink, ConceptState, LinkKind,
    MemoryState, Parameters, QueuePolicy, Rating, ReviewOutcome, SECONDS_PER_DAY, ScopeId,
    Timestamp, fsrs, queue,
};

use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::types::{
    ConceptEdgeView, ConceptNodeView, FactUtilityStats, FeedbackOutcome, GraphView,
};

/// Valid typed relationship names for concept-graph edges.
pub const VALID_LINK_KINDS: &[&str] =
    &["requires", "solves", "contrasts_with", "part_of", "extends"];

/// Valid FSRS-5 manual review outcomes.
pub const VALID_REVIEW_OUTCOMES: &[&str] = &["boost", "easy", "good", "hard", "again"];

/// Parses a relationship string into `opensecond_mnemonic::LinkKind`.
///
/// Accepts the five canonical kinds (`requires`, `solves`, `contrasts_with`, `part_of`,
/// `extends`) plus the convenient alias `relates` (mapped to `LinkKind::Extends`).
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] on unknown relationship names.
pub fn parse_link_kind(raw: &str) -> Result<LinkKind, MemoryError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "requires" | "depends_on" | "prereq" => Ok(LinkKind::Requires),
        "solves" | "fixes" => Ok(LinkKind::Solves),
        "contrasts_with" | "contrasts-with" | "contrast" => Ok(LinkKind::ContrastsWith),
        "part_of" | "part-of" | "belongs_to" => Ok(LinkKind::PartOf),
        "extends" | "relates" | "relates_to" => Ok(LinkKind::Extends),
        other => Err(MemoryError::InvalidInput(format!(
            "unsupported link kind '{other}'; expected one of: {}",
            VALID_LINK_KINDS.join(", ")
        ))),
    }
}

/// Canonical lowercase wire string for a [`LinkKind`].
pub const fn link_kind_str(kind: LinkKind) -> &'static str {
    match kind {
        LinkKind::Requires => "requires",
        LinkKind::Solves => "solves",
        LinkKind::ContrastsWith => "contrasts_with",
        LinkKind::PartOf => "part_of",
        LinkKind::Extends => "extends",
    }
}

/// Parses a manual review outcome into a normalized label and FSRS-5 [`Rating`].
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] on unsupported outcome labels.
pub fn parse_review_outcome(raw: &str) -> Result<(&'static str, Rating), MemoryError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "boost" => Ok(("boost", Rating::Easy)),
        "easy" => Ok(("easy", Rating::Easy)),
        "good" => Ok(("good", Rating::Good)),
        "hard" => Ok(("hard", Rating::Hard)),
        "again" => Ok(("again", Rating::Again)),
        other => Err(MemoryError::InvalidInput(format!(
            "unsupported review outcome '{other}'; expected one of: {}",
            VALID_REVIEW_OUTCOMES.join(", ")
        ))),
    }
}

/// Maps a closed-loop [`FeedbackOutcome`] to an optional FSRS-5 [`Rating`].
///
/// - `Helpful` reinforces stability/retrievability (`Rating::Good`).
/// - `Unused` records neutral hit-rate telemetry without destructive decay (`None`).
/// - `Wrong` / `Outdated` applies negative FSRS feedback (`Rating::Again`) so stale or inaccurate
///   facts decay quickly and stop winning recall.
#[must_use]
pub const fn feedback_to_fsrs_rating(outcome: FeedbackOutcome) -> Option<Rating> {
    match outcome {
        FeedbackOutcome::Helpful => Some(Rating::Good),
        FeedbackOutcome::Unused => None,
        FeedbackOutcome::Wrong | FeedbackOutcome::Outdated => Some(Rating::Again),
    }
}

/// Computes an updated fact confidence in `[0.05, 0.99]` after applying closed-loop feedback.
#[must_use]
pub fn adjusted_confidence_after_feedback(current: f64, outcome: FeedbackOutcome) -> f64 {
    let base = if current.is_finite() {
        current.clamp(0.05, 0.99)
    } else {
        0.85
    };
    match outcome {
        FeedbackOutcome::Helpful => (base + 0.05).min(0.99),
        FeedbackOutcome::Unused => base,
        FeedbackOutcome::Wrong => (base * 0.40).max(0.10),
        FeedbackOutcome::Outdated => (base * 0.50).max(0.15),
    }
}

/// Computes aggregate recall hit-rate and utility ratio from raw feedback outcome counters.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn compute_utility_stats(
    helpful: u64,
    unused: u64,
    wrong: u64,
    outdated: u64,
    last_feedback_at: Option<i64>,
) -> FactUtilityStats {
    let total = helpful
        .saturating_add(unused)
        .saturating_add(wrong)
        .saturating_add(outdated);
    let decisive = helpful.saturating_add(wrong).saturating_add(outdated);
    let hit_rate = if total == 0 {
        0.0
    } else {
        ((helpful as f64) / (total as f64) * 10_000.0).round() / 10_000.0
    };
    let utility_ratio = if decisive == 0 {
        0.0
    } else {
        ((helpful as f64) / (decisive as f64) * 10_000.0).round() / 10_000.0
    };
    FactUtilityStats {
        helpful_count: helpful,
        unused_count: unused,
        wrong_count: wrong,
        outdated_count: outdated,
        total_feedback: total,
        hit_rate,
        utility_ratio,
        last_feedback_at,
    }
}

/// Canonical lowercase wire string for a [`ConceptHealth`] band.
pub const fn health_str(health: ConceptHealth) -> &'static str {
    match health {
        ConceptHealth::New => "new",
        ConceptHealth::Solid => "solid",
        ConceptHealth::Fading => "fading",
        ConceptHealth::Due => "due",
    }
}

/// Runs the initial FSRS-5 review when a fact is first remembered.
///
/// # Errors
///
/// Returns [`MemoryError::Cognition`] if `opensecond-mnemonic` rejects the FSRS parameters.
pub fn initial_review(pinned: bool, params: &Parameters) -> Result<ReviewOutcome, MemoryError> {
    let rating = if pinned { Rating::Easy } else { Rating::Good };
    fsrs::review(None, 0.0, rating, params).map_err(|err| MemoryError::Cognition(err.to_string()))
}

/// Applies an FSRS-5 review using elapsed days since `last_review_at`.
///
/// # Errors
///
/// Returns [`MemoryError::Cognition`] if `opensecond-mnemonic` rejects the inputs.
pub fn apply_review(
    prev: Option<MemoryState>,
    last_review_at: Option<i64>,
    rating: Rating,
    now_secs: i64,
    params: &Parameters,
) -> Result<(f64, ReviewOutcome), MemoryError> {
    let elapsed_days = last_review_at.map_or(0.0, |last| {
        #[allow(clippy::cast_precision_loss)]
        let days = ((now_secs - last).max(0) as f64) / SECONDS_PER_DAY;
        days
    });
    let outcome = fsrs::review(prev, elapsed_days, rating, params)
        .map_err(|err| MemoryError::Cognition(err.to_string()))?;
    Ok((elapsed_days, outcome))
}

/// Evaluates live FSRS-5 retrievability and health band at `now_secs`.
pub fn evaluate_retention(
    state: &ConceptState,
    now_secs: i64,
    policy: &QueuePolicy,
) -> (Option<f64>, ConceptHealth) {
    let now_ts = Timestamp::from_unix_secs(now_secs);
    let r = queue::evaluate_retrievability(state, now_ts);
    let health = queue::classify_health(r, policy);
    (r, health)
}

/// Builds an `opensecond_mnemonic::ConceptState` from persisted scalar fields.
#[allow(clippy::too_many_arguments)]
pub fn make_concept_state(
    space: &str,
    item_id: &str,
    difficulty: Option<f64>,
    stability: Option<f64>,
    last_review_at: Option<i64>,
    next_due_at: Option<i64>,
    review_count: u32,
    lapses: u32,
) -> ConceptState {
    let memory = match (difficulty, stability) {
        (Some(d), Some(s)) if d.is_finite() && s.is_finite() && s > 0.0 => Some(MemoryState {
            difficulty: d,
            stability: s,
        }),
        _ => None,
    };
    ConceptState {
        concept_id: ConceptId::new(item_id),
        scope: ScopeId::new(space),
        memory,
        last_reviewed_at: last_review_at.map(Timestamp::from_unix_secs),
        next_due_at: next_due_at.map(Timestamp::from_unix_secs),
        review_count,
        lapse_count: lapses,
    }
}

/// Performs bounded spreading activation across an `opensecond_mnemonic::ConceptGraph`.
///
/// Starting from `(concept_id, initial_energy)` seeds, propagates energy up to `max_hops`
/// (clamped to `0..=3`) using `energy * edge_weight * 0.55` per hop. Returns a map of
/// activated neighbor concept IDs to their accumulated boost clamped to `[0.0, 2.0]`.
pub fn spreading_activation(
    concepts: &[Concept],
    links: &[ConceptLink],
    weights: &BTreeMap<(String, String, String), f64>,
    seeds: &[(String, f64)],
    max_hops: usize,
) -> BTreeMap<String, f64> {
    let hops = max_hops.clamp(0, 3);
    if hops == 0 || seeds.is_empty() || links.is_empty() {
        return BTreeMap::new();
    }

    let graph = ConceptGraph::new(concepts, links);
    let mut boosts: BTreeMap<String, f64> = BTreeMap::new();
    let mut queue: VecDeque<(String, f64, usize, BTreeSet<String>)> = VecDeque::new();

    for (seed_id, energy) in seeds {
        if *energy <= 0.0 {
            continue;
        }
        let mut path_seen = BTreeSet::new();
        path_seen.insert(seed_id.clone());
        queue.push_back((seed_id.clone(), *energy, 0, path_seen));
    }

    while let Some((current, energy, depth, path_seen)) = queue.pop_front() {
        if depth >= hops {
            continue;
        }
        for neighbor in graph.neighbors(&ConceptId::new(current.as_str())) {
            let next_id = neighbor.concept.id.as_str().to_owned();
            if path_seen.contains(&next_id) {
                continue;
            }
            let kind = link_kind_str(neighbor.link.kind).to_owned();
            let weight = weights
                .get(&(
                    neighbor.link.from.as_str().to_owned(),
                    neighbor.link.to.as_str().to_owned(),
                    kind,
                ))
                .copied()
                .unwrap_or(1.0)
                .clamp(0.1, 2.0);
            let propagated = energy * weight * 0.55;
            if propagated < 0.01 {
                continue;
            }
            let entry = boosts.entry(next_id.clone()).or_insert(0.0);
            *entry = (*entry + propagated).min(2.0);
            if depth + 1 < hops {
                let mut next_seen = path_seen.clone();
                next_seen.insert(next_id.clone());
                queue.push_back((next_id, propagated, depth + 1, next_seen));
            }
        }
    }

    boosts
}

/// Builds a [`GraphView`] using `opensecond_mnemonic::ConceptGraph` for cycle detection,
/// bounded neighborhood slicing, and transitive prerequisite readiness.
///
/// # Errors
///
/// Returns [`MemoryError::NotFound`] if `center` is supplied and absent from `space`.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub fn build_graph_view(
    space: &str,
    concepts: &[Concept],
    links: &[ConceptLink],
    fact_links: &BTreeMap<String, Option<String>>,
    edge_meta: &BTreeMap<(String, String, String), ConceptEdgeView>,
    retention_states: &BTreeMap<String, ConceptState>,
    center: Option<&str>,
    hops: usize,
    now_secs: i64,
    policy: &QueuePolicy,
) -> Result<GraphView, MemoryError> {
    let graph = ConceptGraph::new(concepts, links);
    let has_cycle = graph.has_prerequisite_cycle();
    let now_ts = Timestamp::from_unix_secs(now_secs);

    let live_r: BTreeMap<String, Option<f64>> = concepts
        .iter()
        .map(|c| {
            let r = retention_states
                .get(c.id.as_str())
                .and_then(|st| queue::evaluate_retrievability(st, now_ts));
            (c.id.as_str().to_owned(), r)
        })
        .collect();

    let (selected_concepts, selected_edges, resolved_center): (
        Vec<&Concept>,
        Vec<ConceptEdgeView>,
        Option<String>,
    ) = if let Some(raw_center) = center {
        let cid = ConceptId::new(raw_center.trim());
        let neighborhood = graph
            .local_neighborhood(&cid, hops.clamp(1, 4))
            .ok_or_else(|| {
                MemoryError::NotFound(format!(
                    "concept '{raw_center}' not found in space '{space}'"
                ))
            })?;
        let mut nodes = Vec::with_capacity(1 + neighborhood.related.len());
        nodes.push(neighborhood.center);
        nodes.extend(neighborhood.related);
        let edges = neighborhood
            .links
            .into_iter()
            .filter_map(|ml| {
                let key = (
                    ml.from.as_str().to_owned(),
                    ml.to.as_str().to_owned(),
                    link_kind_str(ml.kind).to_owned(),
                );
                edge_meta.get(&key).cloned()
            })
            .collect();
        (nodes, edges, Some(cid.as_str().to_owned()))
    } else {
        (
            concepts.iter().collect(),
            edge_meta.values().cloned().collect(),
            None,
        )
    };

    let nodes = selected_concepts
        .into_iter()
        .map(|c| {
            let cid = c.id.as_str();
            let r = live_r.get(cid).copied().flatten();
            let health = queue::classify_health(r, policy);
            let readiness = graph.prerequisite_readiness(
                &c.id,
                |prereq| live_r.get(prereq.as_str()).copied().flatten(),
                policy.prerequisite_readiness_floor,
            );
            ConceptNodeView {
                concept_id: cid.to_owned(),
                space: space.to_owned(),
                fact_id: fact_links.get(cid).cloned().flatten(),
                title: c.title.clone(),
                intuition: c.intuition.clone(),
                formal_anchor: c.formal_anchor.clone(),
                where_it_breaks: c.where_it_breaks.clone(),
                topics: c.topics.clone(),
                retrievability: r,
                health: health_str(health).to_owned(),
                prerequisites_ready: readiness.is_ready,
                unready_prerequisites: readiness
                    .unready
                    .into_iter()
                    .map(|u| u.concept_id.as_str().to_owned())
                    .collect(),
                updated_at: c.updated_at.unix_secs(),
            }
        })
        .collect();

    Ok(GraphView {
        space: space.to_owned(),
        center_concept_id: resolved_center,
        has_prerequisite_cycle: has_cycle,
        nodes,
        edges: selected_edges,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spreading_activation_propagates_across_hops_without_loops() {
        let now = Timestamp::from_unix_secs(1_765_000_000);
        let scope = ScopeId::new("personal");
        let a = Concept::new("a", scope.clone(), "A", "Seed", now);
        let b = Concept::new("b", scope.clone(), "B", "One hop", now);
        let c = Concept::new("c", scope.clone(), "C", "Two hops", now);
        let links = vec![
            ConceptLink::new(scope.clone(), "a", "b", LinkKind::Requires, now),
            ConceptLink::new(scope, "b", "c", LinkKind::Extends, now),
        ];
        let mut weights = BTreeMap::new();
        weights.insert(("a".to_owned(), "b".to_owned(), "requires".to_owned()), 1.2);
        weights.insert(("b".to_owned(), "c".to_owned(), "extends".to_owned()), 1.0);

        let boosts =
            spreading_activation(&[a, b, c], &links, &weights, &[("a".to_owned(), 1.0)], 2);
        assert!(boosts.get("b").copied().unwrap_or(0.0) > 0.6);
        assert!(boosts.get("c").copied().unwrap_or(0.0) > 0.3);
        assert!(!boosts.contains_key("a"));
    }
}
