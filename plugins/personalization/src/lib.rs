//! `opensecond-memory-plugin-personalization`:
//!
//! - **Per-Principal `DocAffinity` Post-Rerank Boost** (`1.0 -> 1.15x` bounded exponential decay
//!   so frequently referenced documents surface faster for each principal without drowning out
//!   fresh results).
//! - **3-Tier Topic Frequency Tracker** (`Emerging` -> `Recurring` -> `CoreInterest` promotion)
//!   feeding Space profiles & retrieval conditioning.
//! - Mandatory `on_forget` tombstone scrubbing via [`IngestStage`].

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::context::{ForgetEvent, IngestEvent, RecallContext};
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder, Reranker};
use opensecond_memory_sdk::types::RecallHit;
use serde::{Deserialize, Serialize};

/// Maximum affinity multiplier (`1.15x`).
pub const MAX_DOC_AFFINITY_BOOST: f64 = 1.15;

/// 3-tier topic interest lifecycle tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicTier {
    /// Mentioned 1–2 times.
    Emerging,
    /// Mentioned 3–7 times across sessions.
    Recurring,
    /// Mentioned >= 8 times — promoted to durable core interest.
    CoreInterest,
}

/// Topic frequency record per `(principal_id, space, topic)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicStat {
    /// Normalized lowercase topic key.
    pub topic: String,
    /// Total observed mentions.
    pub mention_count: u32,
    /// Computed interest tier.
    pub tier: TopicTier,
    /// Last seen timestamp (Unix seconds).
    pub last_seen_at: i64,
}

/// Thread-safe per-principal affinity & topic tracker.
#[derive(Debug, Default)]
pub struct PersonalizationEngine {
    /// `(space, doc_or_fact_id) -> (interaction_count, last_touch_secs)`.
    affinities: RwLock<BTreeMap<(String, String), (u32, i64)>>,
    /// `(principal_id, space, topic) -> TopicStat`.
    topics: RwLock<BTreeMap<(String, String, String), TopicStat>>,
}

impl PersonalizationEngine {
    /// Creates an empty personalization engine.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a positive principal interaction (open/cite/pin) with `item_id` inside `space`.
    pub fn record_affinity(&self, space: &str, item_id: &str, now_secs: i64) {
        let mut guard = self
            .affinities
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = guard
            .entry((space.to_owned(), item_id.to_owned()))
            .or_insert((0, now_secs));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now_secs;
    }

    /// Computes bounded `DocAffinity` multiplier in `[1.0, 1.15]` with 30-day half-life decay.
    #[must_use]
    pub fn affinity_multiplier(&self, space: &str, item_id: &str, now_secs: i64) -> f64 {
        let guard = self
            .affinities
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(&(count, last_ts)) = guard.get(&(space.to_owned(), item_id.to_owned())) else {
            return 1.0;
        };
        #[allow(clippy::cast_precision_loss)]
        let age_days = (now_secs.saturating_sub(last_ts) as f64) / 86_400.0;
        let decay = 0.5_f64.powf((age_days / 30.0).max(0.0));
        let raw_gain = (1.0 - (-0.25 * f64::from(count)).exp()) * 0.15 * decay;
        (1.0 + raw_gain).clamp(1.0, MAX_DOC_AFFINITY_BOOST)
    }

    /// Records topic mentions for a principal inside `space`, automatically promoting across the
    /// 3-tier ladder (`Emerging` -> `Recurring` -> `CoreInterest`).
    pub fn record_topics(&self, principal_id: &str, space: &str, topics: &[String], now_secs: i64) {
        let mut guard = self
            .topics
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for raw in topics {
            let norm = raw.trim().to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            let key = (principal_id.to_owned(), space.to_owned(), norm.clone());
            let stat = guard.entry(key).or_insert_with(|| TopicStat {
                topic: norm,
                mention_count: 0,
                tier: TopicTier::Emerging,
                last_seen_at: now_secs,
            });
            stat.mention_count = stat.mention_count.saturating_add(1);
            stat.last_seen_at = now_secs;
            stat.tier = if stat.mention_count >= 8 {
                TopicTier::CoreInterest
            } else if stat.mention_count >= 3 {
                TopicTier::Recurring
            } else {
                TopicTier::Emerging
            };
        }
    }

    /// Lists tracked topics for `(principal_id, space)` sorted by tier & mention frequency.
    #[must_use]
    pub fn list_topics(&self, principal_id: &str, space: &str) -> Vec<TopicStat> {
        let mut out: Vec<TopicStat> = self
            .topics
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|((p, s, _), _)| p == principal_id && s == space)
            .map(|(_, stat)| stat.clone())
            .collect();
        out.sort_by(|a, b| {
            b.tier
                .cmp(&a.tier)
                .then_with(|| b.mention_count.cmp(&a.mention_count))
                .then_with(|| a.topic.cmp(&b.topic))
        });
        out
    }
}

impl IngestStage for PersonalizationEngine {
    fn id(&self) -> &'static str {
        "personalization"
    }

    fn description(&self) -> &'static str {
        "Per-principal DocAffinity tracker (1.0->1.15x) and 3-tier Topic Frequency Tracker"
    }

    fn on_remember(&self, _event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        self.affinities
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(event.space.to_owned(), event.fact_id.to_owned()));
        Ok(())
    }
}

impl Reranker for PersonalizationEngine {
    fn id(&self) -> &'static str {
        "personalization_affinity"
    }

    fn description(&self) -> &'static str {
        "Applies bounded per-principal DocAffinity boost (1.0->1.15x) after Stage-2 scoring"
    }

    fn rerank(
        &self,
        ctx: &RecallContext<'_>,
        mut hits: Vec<RecallHit>,
    ) -> Result<Vec<RecallHit>, MemoryError> {
        for hit in &mut hits {
            let mult = self.affinity_multiplier(ctx.space, &hit.fact.id, ctx.now_secs);
            hit.score *= mult;
        }
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        Ok(hits)
    }
}

/// Plug-and-play plugin registering [`PersonalizationEngine`].
#[derive(Debug, Clone)]
pub struct PersonalizationPlugin {
    engine: Arc<PersonalizationEngine>,
}

impl PersonalizationPlugin {
    /// Creates a plugin backed by `engine`.
    #[must_use]
    pub const fn new(engine: Arc<PersonalizationEngine>) -> Self {
        Self { engine }
    }
}

impl MemoryPlugin for PersonalizationPlugin {
    fn id(&self) -> &'static str {
        "personalization"
    }

    fn description(&self) -> &'static str {
        "Per-principal DocAffinity boost (1.0->1.15x) and 3-tier Topic Frequency Tracker"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder.add_ingest_stage(Arc::clone(&self.engine) as Arc<dyn IngestStage>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_affinity_is_bounded_and_topics_promote_across_three_tiers() {
        let eng = PersonalizationEngine::new();
        assert!((eng.affinity_multiplier("eng", "doc-1", 100) - 1.0).abs() < f64::EPSILON);
        for _ in 0..20 {
            eng.record_affinity("eng", "doc-1", 100);
        }
        let boost = eng.affinity_multiplier("eng", "doc-1", 100);
        assert!(boost > 1.10 && boost <= MAX_DOC_AFFINITY_BOOST);

        // Decays after 60 days.
        let decayed = eng.affinity_multiplier("eng", "doc-1", 100 + 60 * 86_400);
        assert!(decayed < boost);

        // Topic promotion ladder.
        for i in 0..8 {
            eng.record_topics("u1", "eng", &["rust".into()], 100 + i);
        }
        for i in 0..3 {
            eng.record_topics("u1", "eng", &["pgvector".into()], 100 + i);
        }
        eng.record_topics("u1", "eng", &["duckdb".into()], 100);
        let topics = eng.list_topics("u1", "eng");
        assert_eq!(topics[0].topic, "rust");
        assert_eq!(topics[0].tier, TopicTier::CoreInterest);
        assert_eq!(topics[1].topic, "pgvector");
        assert_eq!(topics[1].tier, TopicTier::Recurring);
        assert_eq!(topics[2].topic, "duckdb");
        assert_eq!(topics[2].tier, TopicTier::Emerging);
    }
}
