//! Space-isolated Okapi BM25 lexical subsystem implementing BOTH [`IngestStage`] and
//! [`Retriever`] (`SignalKind::Lexical`).
//!
//! Complements SQLite FTS5's multi-column BM25 with a full-document Okapi BM25 (`k1 = 1.5`,
//! `b = 0.75`) inverted index that handles arbitrarily long natural-language queries without
//! term-count truncation and purges forgotten facts immediately on [`IngestStage::on_forget`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use opensecond_memory_sdk::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::IngestStage;
use opensecond_memory_sdk::traits::Retriever;

#[derive(Debug, Default)]
struct SpaceBm25Index {
    /// `fact_id -> (doc_len, term_freq_map)`
    docs: BTreeMap<String, (usize, BTreeMap<String, usize>)>,
    /// `term -> set of fact_ids`
    postings: BTreeMap<String, BTreeSet<String>>,
    total_tokens: usize,
}

impl SpaceBm25Index {
    fn insert(&mut self, fact_id: &str, text: &str) {
        self.remove(fact_id);
        let tokens = tokenize_bm25(text);
        let doc_len = tokens.len();
        let mut tf: BTreeMap<String, usize> = BTreeMap::new();
        for tok in tokens {
            *tf.entry(tok).or_insert(0) += 1;
        }
        for term in tf.keys() {
            self.postings
                .entry(term.clone())
                .or_default()
                .insert(fact_id.to_owned());
        }
        self.total_tokens = self.total_tokens.saturating_add(doc_len);
        self.docs.insert(fact_id.to_owned(), (doc_len, tf));
    }

    fn remove(&mut self, fact_id: &str) {
        if let Some((doc_len, tf)) = self.docs.remove(fact_id) {
            self.total_tokens = self.total_tokens.saturating_sub(doc_len);
            for term in tf.keys() {
                if let Some(set) = self.postings.get_mut(term) {
                    set.remove(fact_id);
                    if set.is_empty() {
                        self.postings.remove(term);
                    }
                }
            }
        }
    }

    fn search(&self, query: &str, k1: f64, b: f64, limit: usize) -> Vec<(String, f64)> {
        if self.docs.is_empty() || query.trim().is_empty() {
            return Vec::new();
        }
        let q_tokens = tokenize_bm25(query);
        if q_tokens.is_empty() {
            return Vec::new();
        }
        let mut q_tf_map: BTreeMap<String, usize> = BTreeMap::new();
        for tok in q_tokens {
            *q_tf_map.entry(tok).or_insert(0) += 1;
        }

        #[allow(clippy::cast_precision_loss)]
        let n = self.docs.len() as f64;
        #[allow(clippy::cast_precision_loss)]
        let avgdl = ((self.total_tokens as f64) / n).max(1.0);

        let mut scores: BTreeMap<&str, f64> = BTreeMap::new();
        for (term, q_tf) in &q_tf_map {
            let Some(posting) = self.postings.get(term) else {
                continue;
            };
            #[allow(clippy::cast_precision_loss)]
            let df = posting.len() as f64;
            let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            if idf <= 0.0 {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let q_weight = (*q_tf as f64).min(3.0);
            for doc_id in posting {
                if let Some((doc_len, tf_map)) = self.docs.get(doc_id) {
                    let tf = tf_map.get(term).copied().unwrap_or(0);
                    if tf == 0 {
                        continue;
                    }
                    #[allow(clippy::cast_precision_loss)]
                    let tf_f = tf as f64;
                    #[allow(clippy::cast_precision_loss)]
                    let dl_f = *doc_len as f64;
                    let denom = tf_f + k1 * (1.0 - b + b * (dl_f / avgdl));
                    let contrib = q_weight * idf * ((tf_f * (k1 + 1.0)) / denom.max(1e-6));
                    *scores.entry(doc_id.as_str()).or_insert(0.0) += contrib;
                }
            }
        }

        let mut ranked: Vec<(String, f64)> = scores
            .into_iter()
            .filter(|(_, s)| *s > 0.0)
            .map(|(id, s)| (id.to_owned(), s))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked.truncate(limit);
        ranked
    }
}

/// Plug-and-play Space-isolated full-document Okapi BM25 subsystem (`k1 = 1.5`, `b = 0.75`).
#[derive(Debug)]
pub struct OkapiBm25Subsystem {
    /// Okapi BM25 term-frequency saturation parameter (default `1.5`).
    pub k1: f64,
    /// Okapi BM25 document-length normalization parameter (default `0.75`).
    pub b: f64,
    /// Maximum candidates emitted per query (default `100`).
    pub max_candidates: usize,
    spaces: RwLock<BTreeMap<String, SpaceBm25Index>>,
}

impl Default for OkapiBm25Subsystem {
    fn default() -> Self {
        Self {
            k1: 1.5,
            b: 0.75,
            max_candidates: 100,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl OkapiBm25Subsystem {
    /// Creates an [`OkapiBm25Subsystem`] with custom `(k1, b)` parameters.
    pub fn new(k1: f64, b: f64) -> Self {
        Self {
            k1,
            b,
            max_candidates: 100,
            spaces: RwLock::new(BTreeMap::new()),
        }
    }
}

impl IngestStage for OkapiBm25Subsystem {
    fn id(&self) -> &'static str {
        "okapi_bm25"
    }

    fn description(&self) -> &'static str {
        "Space-isolated full-document Okapi BM25 inverted index with tombstone scrubbing"
    }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        // Index the clean fact body (plus tags) so synthetic metadata titles/IDs do not
        // distort document-length normalization or IDF on large multi-session corpora.
        let combined = if event.fact.tags.is_empty() {
            event.fact.value.clone()
        } else {
            format!("{} {}", event.fact.value, event.fact.tags.join(" "))
        };
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("okapi_bm25 lock poisoned".to_owned()))?;
        let idx = guard.entry(event.space.to_owned()).or_default();
        for old_id in event.superseded_fact_ids {
            idx.remove(old_id);
        }
        idx.insert(&event.fact.id, &combined);
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .spaces
            .write()
            .map_err(|_| MemoryError::Storage("okapi_bm25 lock poisoned".to_owned()))?;
        if let Some(idx) = guard.get_mut(event.space) {
            idx.remove(event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for OkapiBm25Subsystem {
    fn id(&self) -> &'static str {
        "okapi_bm25"
    }

    fn description(&self) -> &'static str {
        "Full-document Okapi BM25 lexical retriever without query-length truncation"
    }

    fn stage(&self) -> RetrieverStage {
        RetrieverStage::Primary
    }

    fn signal(&self) -> SignalKind {
        SignalKind::Lexical
    }

    fn retrieve(
        &self,
        ctx: &RecallContext<'_>,
        _store: &dyn StoreView,
        _seeds: &[(String, f64)],
    ) -> Result<RetrieverOutput, MemoryError> {
        let guard = self
            .spaces
            .read()
            .map_err(|_| MemoryError::Storage("okapi_bm25 lock poisoned".to_owned()))?;
        let raw_hits = guard.get(ctx.space).map_or_else(Vec::new, |idx| {
            idx.search(ctx.query, self.k1, self.b, self.max_candidates)
        });
        drop(guard);

        let max_mag = raw_hits
            .iter()
            .map(|(_, s)| *s)
            .fold(0.0_f64, f64::max)
            .max(1e-6);

        let candidates = raw_hits
            .into_iter()
            .map(|(fact_id, raw)| {
                let rel = (raw / max_mag).clamp(0.0, 1.0);
                let abs = (raw / (8.0 + raw)).clamp(0.0, 1.0);
                // Match Fts5Retriever's [0.05, 1.0] scale while passing raw Okapi BM25 IDF magnitude.
                let score = (0.65 * rel + 0.35 * abs).clamp(0.05, 1.0);
                Candidate {
                    fact_id,
                    score,
                    raw_score: Some(raw),
                    signal: SignalKind::Lexical,
                }
            })
            .collect();

        Ok(RetrieverOutput {
            retriever_id: Retriever::id(self).to_owned(),
            signal: SignalKind::Lexical,
            candidates,
            used_embeddings: false,
        })
    }
}

fn tokenize_bm25(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}
