//! Self-populating Space-isolated Entity/Anchor Graph with ADR 0052 multi-hop spreading
//! activation, hub dampening, and lateral inhibition.
//!
//! Unlike manual `concept_edges`, [`EntityGraphSubsystem`] automatically indexes salient
//! proper-noun entities, alphanumeric identifiers, and rare anchors on every [`IngestStage::on_remember`]
//! call in `O(anchors_in_fact)` time (zero `O(N^2)` write scans), scrubs retracted facts on
//! [`IngestStage::on_forget`] for strict unlearning compliance, and expands primary recall seeds
//! across 1–2 hops during [`Retriever::retrieve`] so multi-hop chains surface automatically.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use opensecond_memory_sdk::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::IngestStage;
use opensecond_memory_sdk::traits::Retriever;

/// Configuration governing automatic entity indexing and lateral-inhibition spreading activation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EntityGraphConfig {
    /// Maximum propagation hops from primary seeds (`1..=3`, default `2`).
    pub max_hops: usize,
    /// Per-hop energy damping factor in `(0.05, 0.95)` (default `0.55`).
    pub hop_damping: f64,
    /// Lateral inhibition strength in `[0.0, 0.90)` suppressing noisy peer nodes (default `0.20`).
    pub lateral_inhibition: f64,
    /// Hub dampening exponent applied to anchor posting-list degree (default `0.65`).
    pub hub_dampening: f64,
    /// Maximum fraction of facts in a Space an anchor may appear in before being treated as a
    /// stop-hub (`0.05..=0.80`, default `0.35`).
    pub max_doc_freq_ratio: f64,
    /// Hard cap on posting list degree considered during spreading (prevents hub explosion).
    pub max_anchor_degree: usize,
    /// Maximum anchors indexed per fact (caps RAM and keeps write cost `O(1)`).
    pub max_anchors_per_fact: usize,
    /// Minimum post-inhibition activation score retained (default `0.06`).
    pub min_activation: f64,
    /// Maximum expanded non-seed facts returned (default `16`).
    pub max_expanded: usize,
    /// Score multiplier scaling graph activation relative to primary lexical/semantic signals.
    pub output_scale: f64,
}

impl Default for EntityGraphConfig {
    fn default() -> Self {
        Self {
            max_hops: 2,
            hop_damping: 0.55,
            lateral_inhibition: 0.25,
            hub_dampening: 0.70,
            max_doc_freq_ratio: 0.25,
            max_anchor_degree: 24,
            max_anchors_per_fact: 32,
            min_activation: 0.08,
            max_expanded: 6,
            output_scale: 0.22,
        }
    }
}

#[derive(Debug, Default)]
struct SpaceEntityIndex {
    /// `anchor -> set of fact_ids` inside this Space.
    anchor_to_facts: BTreeMap<String, BTreeSet<String>>,
    /// `fact_id -> list of (anchor, weight)` inside this Space.
    fact_to_anchors: BTreeMap<String, Vec<(String, f64)>>,
}

impl SpaceEntityIndex {
    fn insert(&mut self, fact_id: &str, anchors: Vec<(String, f64)>) {
        self.remove(fact_id);
        for (anchor, _) in &anchors {
            self.anchor_to_facts
                .entry(anchor.clone())
                .or_default()
                .insert(fact_id.to_owned());
        }
        self.fact_to_anchors.insert(fact_id.to_owned(), anchors);
    }

    fn remove(&mut self, fact_id: &str) {
        if let Some(old_anchors) = self.fact_to_anchors.remove(fact_id) {
            for (anchor, _) in old_anchors {
                if let Some(postings) = self.anchor_to_facts.get_mut(&anchor) {
                    postings.remove(fact_id);
                    if postings.is_empty() {
                        self.anchor_to_facts.remove(&anchor);
                    }
                }
            }
        }
    }
}

/// Self-populating Space-isolated Entity/Anchor Graph subsystem implementing BOTH
/// [`IngestStage`] (write + tombstone scrubbing) and [`Retriever`] (`Expansion` stage).
#[derive(Debug)]
pub struct EntityGraphSubsystem {
    config: EntityGraphConfig,
    spaces: RwLock<BTreeMap<String, SpaceEntityIndex>>,
}

impl Default for EntityGraphSubsystem {
    fn default() -> Self {
        Self::new(EntityGraphConfig::default())
    }
}

impl EntityGraphSubsystem {
    /// Creates a new [`EntityGraphSubsystem`] with custom [`EntityGraphConfig`].
    pub fn new(config: EntityGraphConfig) -> Self {
        Self {
            config,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }

    /// Returns the number of indexed facts inside `space` (useful for telemetry and tests).
    pub fn indexed_fact_count(&self, space: &str) -> usize {
        self.spaces
            .read()
            .ok()
            .and_then(|map| map.get(space).map(|idx| idx.fact_to_anchors.len()))
            .unwrap_or(0)
    }
}

impl IngestStage for EntityGraphSubsystem {
    fn id(&self) -> &'static str {
        "entity_graph"
    }

    fn description(&self) -> &'static str {
        "Auto-linked entity/anchor graph with ADR 0052 multi-hop lateral-inhibition spreading"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        let anchors = extract_salient_anchors(
            &event.fact.title,
            &event.fact.subject,
            &event.fact.value,
            self.config.max_anchors_per_fact,
        );
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("entity_graph lock poisoned".to_owned()))?;
        let idx = guard.entry(event.space.to_owned()).or_default();
        for old_id in event.superseded_fact_ids {
            idx.remove(old_id);
        }
        idx.insert(&event.fact.id, anchors);
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("entity_graph lock poisoned".to_owned()))?;
        if let Some(idx) = guard.get_mut(event.space) {
            idx.remove(event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for EntityGraphSubsystem {
    fn id(&self) -> &'static str {
        "entity_graph"
    }

    fn description(&self) -> &'static str {
        "Multi-hop spreading activation with hub dampening and lateral inhibition over auto-linked entities"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Expansion
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Graph
    }

    #[allow(clippy::too_many_lines)]
    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        if ctx.graph_hops == 0 || seeds.is_empty() || self.config.max_hops == 0 {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        let guard = self
            .spaces
            .read()
            .map_err(|_| MemoryError::Storage("entity_graph lock poisoned".to_owned()))?;
        let Some(idx) = guard.get(ctx.space) else {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        };

        let total_docs = idx.fact_to_anchors.len();
        if total_docs < 2 {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let total_docs_f = total_docs as f64;
        let max_hops = ctx.graph_hops.min(self.config.max_hops).clamp(1, 3);
        let damping = self.config.hop_damping.clamp(0.05, 0.95);
        let hub_exp = self.config.hub_dampening.clamp(0.0, 1.0);
        let inhibition = self.config.lateral_inhibition.clamp(0.0, 0.90);

        let seed_set: BTreeSet<&str> = seeds.iter().map(|(id, _)| id.as_str()).collect();
        let mut frontier: BTreeMap<String, f64> = BTreeMap::new();
        for (fid, energy) in seeds {
            if energy.is_finite() && *energy > 0.0 {
                frontier.insert(fid.clone(), *energy);
            }
        }

        let mut accumulated: BTreeMap<String, f64> = BTreeMap::new();

        for _hop in 1..=max_hops {
            let mut next_frontier: BTreeMap<String, f64> = BTreeMap::new();
            for (src_id, energy) in &frontier {
                let Some(anchors) = idx.fact_to_anchors.get(src_id) else {
                    continue;
                };
                if anchors.is_empty() {
                    continue;
                }
                for (anchor, anchor_weight) in anchors {
                    let Some(postings) = idx.anchor_to_facts.get(anchor) else {
                        continue;
                    };
                    let deg = postings.len();
                    if deg < 2 || deg > self.config.max_anchor_degree {
                        continue;
                    }
                    #[allow(clippy::cast_precision_loss)]
                    let deg_f = deg as f64;
                    if total_docs >= 8 && (deg_f / total_docs_f) > self.config.max_doc_freq_ratio {
                        continue;
                    }
                    let idf = ((total_docs_f + 1.0) / (deg_f + 0.5)).ln().max(0.25);
                    let degree_norm = deg_f.powf(hub_exp).max(1.0);
                    let transferred =
                        (energy * damping * anchor_weight * (idf / 3.0)) / degree_norm;
                    if transferred < 1e-4 {
                        continue;
                    }

                    for neighbor_id in postings {
                        if neighbor_id == src_id || seed_set.contains(neighbor_id.as_str()) {
                            continue;
                        }
                        *accumulated.entry(neighbor_id.clone()).or_insert(0.0) += transferred;
                        let nf = next_frontier.entry(neighbor_id.clone()).or_insert(0.0);
                        if transferred > *nf {
                            *nf = transferred;
                        }
                    }
                }
            }
            if next_frontier.is_empty() {
                break;
            }
            // Keep top 12 frontier nodes for hop 2+ so spreading stays sub-millisecond.
            let mut ranked: Vec<(String, f64)> = next_frontier.into_iter().collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            ranked.truncate(12);
            frontier = ranked.into_iter().collect();
        }
        drop(guard);

        if accumulated.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: Retriever::id(self).to_owned(),
                signal: SignalKind::Graph,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }

        // ADR 0052 lateral inhibition: subtract `inhibition * mean_peer_activation`.
        let sum: f64 = accumulated.values().sum();
        #[allow(clippy::cast_precision_loss)]
        let mean_energy = sum / (accumulated.len() as f64).max(1.0);
        let max_energy = accumulated
            .values()
            .copied()
            .fold(0.0_f64, f64::max)
            .max(1e-6);

        let mut candidates: Vec<Candidate> = accumulated
            .into_iter()
            .filter_map(|(fact_id, raw)| {
                let inhibited = (raw - inhibition * mean_energy).max(0.0);
                if inhibited < self.config.min_activation {
                    return None;
                }
                let norm = (inhibited / max_energy).clamp(0.0, 1.0) * self.config.output_scale;
                Some(Candidate {
                    fact_id,
                    score: norm,
                    raw_score: Some(inhibited),
                    signal: SignalKind::Graph,
                })
            })
            .collect();

        candidates.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.fact_id.cmp(&b.fact_id))
        });
        candidates.truncate(self.config.max_expanded);

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Graph,
            candidates,
            used_embeddings: false,
        })
    }
}

const ENTITY_STOPWORDS: &[&str] = &[
    "about",
    "after",
    "again",
    "all",
    "also",
    "always",
    "and",
    "another",
    "any",
    "are",
    "assistant",
    "because",
    "been",
    "before",
    "being",
    "between",
    "both",
    "but",
    "can",
    "could",
    "did",
    "does",
    "doing",
    "done",
    "down",
    "during",
    "each",
    "even",
    "every",
    "for",
    "from",
    "further",
    "get",
    "got",
    "had",
    "has",
    "have",
    "having",
    "her",
    "here",
    "hers",
    "him",
    "his",
    "how",
    "into",
    "its",
    "just",
    "know",
    "like",
    "made",
    "make",
    "many",
    "may",
    "might",
    "more",
    "most",
    "much",
    "must",
    "never",
    "new",
    "not",
    "now",
    "off",
    "often",
    "once",
    "one",
    "only",
    "other",
    "our",
    "out",
    "over",
    "own",
    "really",
    "said",
    "same",
    "see",
    "she",
    "should",
    "since",
    "some",
    "still",
    "such",
    "sure",
    "system",
    "take",
    "than",
    "thank",
    "thanks",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "think",
    "this",
    "those",
    "though",
    "through",
    "time",
    "today",
    "too",
    "two",
    "under",
    "until",
    "use",
    "used",
    "user",
    "using",
    "very",
    "want",
    "was",
    "way",
    "well",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "without",
    "would",
    "yes",
    "you",
    "your",
];

fn is_entity_stopword(lower: &str) -> bool {
    ENTITY_STOPWORDS.binary_search(&lower).is_ok()
}

/// Extracts salient weighted anchors (proper nouns, alphanumeric codes, rare nouns)
/// from one fact in `O(tokens)` time.
fn extract_salient_anchors(
    title: &str,
    subject: &str,
    value: &str,
    max_anchors: usize,
) -> Vec<(String, f64)> {
    let mut best_weights: BTreeMap<String, f64> = BTreeMap::new();

    for (source_text, base_boost) in [(title, 1.15_f64), (subject, 1.10), (value, 1.0)] {
        let mut at_sentence_start = true;
        for raw_word in source_text.split_whitespace() {
            let trimmed =
                raw_word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            let ends_sentence = raw_word.ends_with(['.', '!', '?', ':', '\n']);

            if trimmed.len() >= 3 {
                let lower = trimmed.to_ascii_lowercase();
                if !is_entity_stopword(&lower) {
                    let first_upper = trimmed.chars().next().is_some_and(char::is_uppercase);
                    let has_digit = trimmed.chars().any(|c| c.is_ascii_digit());
                    let has_alpha = trimmed.chars().any(char::is_alphabetic);

                    let weight = if has_digit && has_alpha {
                        // Alphanumeric IDs/codes (e.g. ZX-9941, K9-4412, Q3) are highest-signal anchors.
                        1.50 * base_boost
                    } else if first_upper && !at_sentence_start && trimmed.len() >= 3 {
                        // Mid-sentence capitalized proper noun (person, city, project, org).
                        1.35 * base_boost
                    } else if first_upper && trimmed.len() >= 4 {
                        // Sentence-start capitalized entity (e.g. "John picked up the football.").
                        1.15 * base_boost
                    } else if trimmed.len() >= 6 && has_alpha {
                        // Specific longer domain nouns.
                        0.75 * base_boost
                    } else {
                        0.0
                    };

                    if weight > 0.0 {
                        let entry = best_weights.entry(lower).or_insert(0.0);
                        if weight > *entry {
                            *entry = weight;
                        }
                    }
                }
            }
            at_sentence_start = ends_sentence;
        }
    }

    let mut anchors: Vec<(String, f64)> = best_weights.into_iter().collect();
    anchors.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    anchors.truncate(max_anchors);
    anchors
}
