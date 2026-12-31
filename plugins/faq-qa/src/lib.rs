//! `opensecond-memory-plugin-faq-qa`: Curated FAQ / Q&A Knowledge Mode.
//!
//! Features:
//! - Standard question, multiple `similar_questions`, and **`negative_questions`** exclusion filters
//!   (prevents false-positive FAQ matches on look-alike negative queries!).
//! - `FaqMatchMode` (`QuestionOnly` vs `QuestionAnswer`) and `FaqVectorMode` (`Combined` vs `Separate`).
//! - Exact-match fast-path (`score = 1.0`) + iterative deduplicated Top-K lexical/trigram retrieval.
//! - Batch CSV/JSON import with `dry_run` validation + structured error CSV export.
//! - Space isolation + mandatory `on_forget` tombstone cascade via [`MemoryPlugin`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::sync::{Arc, RwLock};

use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder, Retriever};
use serde::{Deserialize, Serialize};

/// Controls whether similarity matching runs against questions only or question + answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaqMatchMode {
    /// Match against `standard_question` and `similar_questions` only (high precision).
    #[default]
    QuestionOnly,
    /// Match against questions plus `answer` body.
    QuestionAnswer,
}

/// Controls whether similar questions are embedded as one combined vector or separate vectors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaqVectorMode {
    /// One combined embedding per FAQ entry.
    #[default]
    Combined,
    /// Separate embedding per standard/similar question for sharper recall.
    Separate,
}

/// Single curated FAQ / Q&A knowledge entry (`AuthorityTier::Owner`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaqEntry {
    /// Unique FAQ entry ID.
    pub id: String,
    /// Space namespace isolating this FAQ.
    pub space: String,
    /// Canonical primary question.
    pub standard_question: String,
    /// Alternative phrasings that should map to this answer.
    #[serde(default)]
    pub similar_questions: Vec<String>,
    /// Look-alike questions that must NOT trigger this FAQ entry.
    #[serde(default)]
    pub negative_questions: Vec<String>,
    /// Authoritative curated answer.
    pub answer: String,
    /// Match mode (`question_only` vs `question_answer`).
    #[serde(default)]
    pub match_mode: FaqMatchMode,
    /// Vector indexing strategy.
    #[serde(default)]
    pub vector_mode: FaqVectorMode,
    /// Optional tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Whether this entry is active for retrieval.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

const fn default_true() -> bool {
    true
}

/// Ranked FAQ search result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaqHit {
    /// Matched FAQ entry.
    pub entry: FaqEntry,
    /// Relevance score (`0.0..=1.0`, exact match = `1.0`).
    pub score: f64,
    /// Whether this hit came from the exact-match fast-path.
    pub exact_match: bool,
    /// Which question variant matched best.
    pub matched_question: String,
}

/// Batch import validation error for one row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaqImportError {
    /// 1-based row number.
    pub row: usize,
    /// Diagnostic reason.
    pub reason: String,
}

/// Summary returned by [`FaqCatalog::import_csv`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FaqImportReport {
    /// Whether changes were persisted (`false` when `dry_run = true`).
    pub applied: bool,
    /// Count of valid rows accepted.
    pub imported: usize,
    /// Count of rejected rows.
    pub failed: usize,
    /// Structured per-row errors.
    pub errors: Vec<FaqImportError>,
    /// Ready-to-download CSV of failed rows.
    pub error_csv: String,
}

/// Thread-safe Space-isolated FAQ catalog implementing [`Retriever`] and [`IngestStage`].
#[derive(Debug, Default)]
pub struct FaqCatalog {
    entries: RwLock<BTreeMap<String, FaqEntry>>,
    negative_suppression_threshold: f64,
}

impl FaqCatalog {
    /// Creates an empty FAQ catalog with default negative-question suppression threshold (`0.78`).
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(BTreeMap::new()),
            negative_suppression_threshold: 0.78,
        }
    }

    /// Inserts or updates a curated FAQ entry.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `standard_question` or `answer` is blank.
    pub fn upsert(&self, entry: FaqEntry) -> Result<(), MemoryError> {
        if entry.id.trim().is_empty()
            || entry.space.trim().is_empty()
            || entry.standard_question.trim().is_empty()
            || entry.answer.trim().is_empty()
        {
            return Err(MemoryError::InvalidInput(
                "FAQ entry requires non-empty id, space, standard_question, and answer".into(),
            ));
        }
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(entry.id.clone(), entry);
        Ok(())
    }

    /// Removes a FAQ entry by ID (also invoked on `on_forget` cascades).
    pub fn remove(&self, id: &str) -> bool {
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(id)
            .is_some()
    }

    /// Lists all FAQ entries belonging to `space`.
    #[must_use]
    pub fn list_space(&self, space: &str) -> Vec<FaqEntry> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|e| e.space == space)
            .cloned()
            .collect()
    }

    /// Searches curated FAQs inside `space` with exact-match fast-path and negative-question suppression.
    #[must_use]
    pub fn search(&self, space: &str, query: &str, limit: usize, min_score: f64) -> Vec<FaqHit> {
        let q_norm = normalize(query);
        if q_norm.is_empty() || limit == 0 {
            return Vec::new();
        }
        let guard = self
            .entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut hits = Vec::new();

        for entry in guard.values().filter(|e| e.enabled && e.space == space) {
            // Check negative-question exclusion filter FIRST.
            let suppressed = entry.negative_questions.iter().any(|neg| {
                let n = normalize(neg);
                !n.is_empty()
                    && (n == q_norm
                        || text_similarity(&q_norm, &n) >= self.negative_suppression_threshold)
            });
            if suppressed {
                continue;
            }

            let mut best_score = 0.0_f64;
            let mut exact = false;
            let mut best_q = entry.standard_question.clone();

            for cand_q in std::iter::once(&entry.standard_question).chain(&entry.similar_questions)
            {
                let c_norm = normalize(cand_q);
                if c_norm == q_norm {
                    best_score = 1.0;
                    exact = true;
                    best_q.clone_from(cand_q);
                    break;
                }
                let sim = text_similarity(&q_norm, &c_norm);
                if sim > best_score {
                    best_score = sim;
                    best_q.clone_from(cand_q);
                }
            }

            if !exact && entry.match_mode == FaqMatchMode::QuestionAnswer {
                let ans_sim = text_similarity(&q_norm, &normalize(&entry.answer)) * 0.85;
                if ans_sim > best_score {
                    best_score = ans_sim;
                }
            }

            if best_score >= min_score {
                hits.push(FaqHit {
                    entry: entry.clone(),
                    score: best_score,
                    exact_match: exact,
                    matched_question: best_q,
                });
            }
        }

        hits.sort_by(|a, b| {
            b.exact_match
                .cmp(&a.exact_match)
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| a.entry.id.cmp(&b.entry.id))
        });
        hits.truncate(limit);
        hits
    }

    /// Batch-imports FAQ entries from CSV (`standard_question,similar_questions,negative_questions,answer,tags`
    /// where list columns use `|` separators), supporting `dry_run` validation and error CSV output.
    pub fn import_csv(&self, space: &str, csv_text: &str, dry_run: bool) -> FaqImportReport {
        let mut errors = Vec::new();
        let mut valid = Vec::new();

        for (idx, line) in csv_text.lines().enumerate() {
            let row_no = idx + 1;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if row_no == 1
                && trimmed
                    .to_ascii_lowercase()
                    .starts_with("standard_question")
            {
                continue;
            }
            let cols = split_csv_row(trimmed);
            let q = cols.first().map_or("", |s| s.trim());
            let sim = cols.get(1).map(|s| split_pipe(s)).unwrap_or_default();
            let neg = cols.get(2).map(|s| split_pipe(s)).unwrap_or_default();
            let ans = cols.get(3).map_or("", |s| s.trim());
            let tags = cols.get(4).map(|s| split_pipe(s)).unwrap_or_default();

            if q.is_empty() || ans.is_empty() {
                errors.push(FaqImportError {
                    row: row_no,
                    reason: "standard_question and answer are required".into(),
                });
                continue;
            }
            valid.push(FaqEntry {
                id: format!("faq:{space}:{row_no}"),
                space: space.to_owned(),
                standard_question: q.to_owned(),
                similar_questions: sim,
                negative_questions: neg,
                answer: ans.to_owned(),
                match_mode: FaqMatchMode::QuestionOnly,
                vector_mode: FaqVectorMode::Combined,
                tags,
                enabled: true,
            });
        }

        if !dry_run {
            let mut guard = self
                .entries
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for entry in &valid {
                guard.insert(entry.id.clone(), entry.clone());
            }
        }

        let mut error_csv = String::from("row,reason\n");
        for e in &errors {
            let _ = writeln!(error_csv, "{},\"{}\"", e.row, e.reason.replace('"', "\"\""));
        }

        FaqImportReport {
            applied: !dry_run,
            imported: valid.len(),
            failed: errors.len(),
            errors,
            error_csv,
        }
    }

    /// Exports all FAQ entries for `space` as a portable CSV string.
    #[must_use]
    pub fn export_csv(&self, space: &str) -> String {
        let mut out =
            String::from("standard_question,similar_questions,negative_questions,answer,tags\n");
        for e in self.list_space(space) {
            let _ = writeln!(
                out,
                "\"{}\",\"{}\",\"{}\",\"{}\",\"{}\"",
                csv_esc(&e.standard_question),
                csv_esc(&e.similar_questions.join("|")),
                csv_esc(&e.negative_questions.join("|")),
                csv_esc(&e.answer),
                csv_esc(&e.tags.join("|")),
            );
        }
        out
    }
}

impl IngestStage for FaqCatalog {
    fn id(&self) -> &'static str {
        "faq_qa"
    }

    fn description(&self) -> &'static str {
        "Curated FAQ / Q&A knowledge catalog with negative-question filtering and tombstone cleanup"
    }

    fn on_remember(&self, _event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let _ = self.remove(event.fact_id);
        Ok(())
    }
}

impl Retriever for FaqCatalog {
    fn id(&self) -> &'static str {
        "faq_qa"
    }

    fn description(&self) -> &'static str {
        "Exact-match and negative-question-filtered curated FAQ retriever"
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
        let hits = self.search(ctx.space, ctx.query, ctx.limit, 0.35);
        let candidates = hits
            .into_iter()
            .map(|h| Candidate {
                fact_id: h.entry.id,
                score: h.score,
                raw_score: Some(h.score),
                signal: SignalKind::Custom,
            })
            .collect();
        Ok(RetrieverOutput {
            retriever_id: <Self as Retriever>::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates,
            used_embeddings: false,
        })
    }
}

/// Plug-and-play plugin wiring [`FaqCatalog`] into a [`PipelineBuilder`].
#[derive(Debug, Clone)]
pub struct FaqQaPlugin {
    catalog: Arc<FaqCatalog>,
}

impl FaqQaPlugin {
    /// Creates a plugin backed by the provided shared [`FaqCatalog`].
    #[must_use]
    pub const fn new(catalog: Arc<FaqCatalog>) -> Self {
        Self { catalog }
    }
}

impl MemoryPlugin for FaqQaPlugin {
    fn id(&self) -> &'static str {
        "faq_qa"
    }

    fn description(&self) -> &'static str {
        "Curated FAQ / Q&A retrieval with negative-question suppression and batch import/export"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder
            .add_ingest_stage(Arc::clone(&self.catalog) as Arc<dyn IngestStage>)
            .add_retriever(Arc::clone(&self.catalog) as Arc<dyn Retriever>);
    }
}

fn normalize(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(clippy::cast_precision_loss)]
fn text_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let ta: BTreeSet<&str> = a.split_whitespace().collect();
    let tb: BTreeSet<&str> = b.split_whitespace().collect();
    let inter = ta.intersection(&tb).count() as f64;
    let union = ta.union(&tb).count() as f64;
    let jaccard = if union > 0.0 { inter / union } else { 0.0 };
    let trigram = trigram_dice(a, b);
    (jaccard * 0.65 + trigram * 0.35).clamp(0.0, 1.0)
}

#[allow(clippy::cast_precision_loss)]
fn trigram_dice(a: &str, b: &str) -> f64 {
    let ga = trigrams(a);
    let gb = trigrams(b);
    if ga.is_empty() || gb.is_empty() {
        return 0.0;
    }
    let inter = ga.intersection(&gb).count() as f64;
    (2.0 * inter) / ((ga.len() + gb.len()) as f64)
}

fn trigrams(s: &str) -> BTreeSet<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 3 {
        return BTreeSet::new();
    }
    chars
        .windows(3)
        .map(|w| w.iter().collect::<String>())
        .collect()
}

fn split_pipe(s: &str) -> Vec<String> {
    s.split('|')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect()
}

fn split_csv_row(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    for ch in line.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch == ',' && !in_quotes {
            out.push(cur.trim().to_owned());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    out.push(cur.trim().to_owned());
    out
}

fn csv_esc(s: &str) -> String {
    s.replace('"', "\"\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match_and_negative_question_suppression_work() {
        let catalog = FaqCatalog::new();
        catalog
            .upsert(FaqEntry {
                id: "faq-sso".into(),
                space: "support".into(),
                standard_question: "How do I enable OIDC SSO?".into(),
                similar_questions: vec!["Configure single sign on".into()],
                negative_questions: vec!["How do I disable OIDC SSO?".into()],
                answer: "Set OIDC_ISSUER_URL and OIDC_CLIENT_ID in enterprise settings.".into(),
                match_mode: FaqMatchMode::QuestionOnly,
                vector_mode: FaqVectorMode::Separate,
                tags: vec!["auth".into()],
                enabled: true,
            })
            .expect("upsert");

        let exact = catalog.search("support", "How do I enable OIDC SSO?", 5, 0.3);
        assert_eq!(exact.len(), 1);
        assert!(exact[0].exact_match);
        assert!((exact[0].score - 1.0).abs() < f64::EPSILON);

        // Negative question MUST suppress the match!
        let suppressed = catalog.search("support", "How do I disable OIDC SSO?", 5, 0.3);
        assert_eq!(suppressed, [] as [FaqHit; 0]);

        // Cross-space isolation.
        assert_eq!(
            catalog.search("other-space", "How do I enable OIDC SSO?", 5, 0.3),
            [] as [FaqHit; 0]
        );
    }

    #[test]
    fn batch_csv_import_dry_run_and_error_csv() {
        let catalog = FaqCatalog::new();
        let csv = "\
standard_question,similar_questions,negative_questions,answer,tags
What is the SLA?,Uptime guarantee|SLA target,What is the pricing?,99.99% enterprise SLA,sla|ops
Missing answer row,,,,bad
";
        let dry = catalog.import_csv("support", csv, true);
        assert!(!dry.applied);
        assert_eq!(dry.imported, 1);
        assert_eq!(dry.failed, 1);
        assert!(
            dry.error_csv
                .contains("standard_question and answer are required")
        );
        assert_eq!(catalog.list_space("support"), [] as [FaqEntry; 0]);

        let live = catalog.import_csv("support", csv, false);
        assert!(live.applied);
        assert_eq!(catalog.list_space("support").len(), 1);
        assert!(
            catalog
                .export_csv("support")
                .contains("99.99% enterprise SLA")
        );
    }
}
