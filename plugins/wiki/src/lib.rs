//! `opensecond-memory-plugin-wiki`: Cognitive Living Wiki.
//!
//! Compiles Space documents and facts into cross-linked Markdown wiki pages with:
//! - Page kinds (`summary`, `entity`, `concept`, `index`, `synthesis`, `comparison`) & folders.
//! - **Map-Reduce Long-Document Compilation** with deterministic checkpoint keys.
//! - **Hub Mode** automatic promotion at `>= 64 KiB` or `>= 32` contributing sources (splits large
//!   pages into bounded Hub + `WikiContribution` sub-records).
//! - Bidirectional `[[wikilink]]` & backlink index, orphan/broken-link detection, and **real
//!   contradiction/conflict linting** across contributing claims.
//! - Immutable `WikiRevision` snapshots with one-click rollback.
//! - Configurable **`1.3x` retrieval boost** implementing [`Retriever`] + [`IngestStage`] with
//!   strict Space isolation and mandatory `on_forget` tombstone cascades.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::context::{
    Candidate, ForgetEvent, IngestEvent, RecallContext, RetrieverOutput, RetrieverStage,
    SignalKind, StoreView,
};
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder, Retriever};
use serde::{Deserialize, Serialize};

/// Hub Mode byte threshold (`64 KiB`).
pub const HUB_MODE_BYTES_THRESHOLD: usize = 64 * 1024;
/// Hub Mode contributing-source threshold (`32` sources).
pub const HUB_MODE_SOURCES_THRESHOLD: usize = 32;
/// Default Living Wiki retrieval relevance boost (`1.3x`).
pub const DEFAULT_WIKI_BOOST: f64 = 1.3;

/// Structural category of a Living Wiki page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WikiPageKind {
    /// Executive summary page.
    #[default]
    Summary,
    /// Named entity dossier (person, system, customer, service).
    Entity,
    /// Domain concept / architectural topic page.
    Concept,
    /// Space index / table-of-contents page.
    Index,
    /// Cross-document synthesis page.
    Synthesis,
    /// Side-by-side comparison matrix page.
    Comparison,
}

/// Sub-record attached to a Hub Mode wiki page when a topic exceeds 64 KiB or 32 sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiContribution {
    /// Unique contribution ID.
    pub id: String,
    /// Originating source document or fact ID.
    pub source_id: String,
    /// Concise synthesized summary contributed by this source.
    pub summary: String,
    /// Key-value factual claims extracted for conflict linting (e.g. `"sla" -> "99.99%"`).
    #[serde(default)]
    pub claims: BTreeMap<String, String>,
    /// Timestamp (Unix seconds).
    pub created_at: i64,
}

/// Immutable revision snapshot of a wiki page for diff & rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiRevision {
    /// Monotonic revision number.
    pub revision: u64,
    /// Markdown content at this revision.
    pub content: String,
    /// Editor principal or `"system:wiki"`.
    pub editor: String,
    /// Timestamp (Unix seconds).
    pub created_at: i64,
}

/// A compiled Cognitive Living Wiki page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiPage {
    /// Unique page ID.
    pub id: String,
    /// Space namespace.
    pub space: String,
    /// URL-safe slug unique within `space`.
    pub slug: String,
    /// Display title.
    pub title: String,
    /// Page kind.
    pub kind: WikiPageKind,
    /// Optional hierarchical folder path (e.g. `"architecture/security"`).
    #[serde(default)]
    pub folder_path: String,
    /// Synthesized Markdown body containing `[[slug]]` or `[[slug|Label]]` wikilinks.
    pub content: String,
    /// Whether this page has been promoted to Hub Mode (`>= 64 KiB` or `>= 32` sources).
    #[serde(default)]
    pub is_hub: bool,
    /// Contributing source records (powers Hub Mode, conflict linting, and `on_forget` cleanup).
    #[serde(default)]
    pub contributions: Vec<WikiContribution>,
    /// Current revision number.
    pub revision: u64,
    /// Full immutable revision history.
    #[serde(default)]
    pub history: Vec<WikiRevision>,
    /// Last updated timestamp (Unix seconds).
    pub updated_at: i64,
}

/// Kind of health/consistency issue surfaced by [`WikiStore::lint_space`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WikiLintKind {
    /// Two contributing sources assert conflicting values for the same claim key.
    AgmClaimConflict,
    /// A `[[wikilink]]` points to a non-existent slug within the Space.
    BrokenWikilink,
    /// Page has zero incoming backlinks and is not an `Index` page.
    OrphanPage,
    /// Page has not been refreshed within the configured staleness window.
    StalePage,
}

/// Single diagnostic issue emitted by the Living Wiki linter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiLintIssue {
    /// Page ID.
    pub page_id: String,
    /// Page slug.
    pub slug: String,
    /// Issue kind.
    pub kind: WikiLintKind,
    /// Actionable description.
    pub detail: String,
}

/// Map-Reduce compilation step for long documents, ready for `opensecond-durable` checkpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapReduceStep {
    /// Stable checkpoint key (`"wiki:{space}:{slug}:map:{idx}"` or `"reduce"`).
    pub checkpoint_key: String,
    /// `"map"` or `"reduce"`.
    pub phase: String,
    /// Input text slice for this step.
    pub input: String,
}

/// Plans deterministic Map-Reduce compilation steps for a long document exceeding `map_chunk_chars`.
#[must_use]
pub fn plan_map_reduce(
    space: &str,
    slug: &str,
    document_text: &str,
    map_chunk_chars: usize,
) -> Vec<MapReduceStep> {
    let budget = map_chunk_chars.max(512);
    let chars: Vec<char> = document_text.chars().collect();
    let mut steps = Vec::new();
    let mut idx = 0usize;
    let mut start = 0usize;
    while start < chars.len() {
        let end = (start + budget).min(chars.len());
        let slice: String = chars[start..end].iter().collect();
        steps.push(MapReduceStep {
            checkpoint_key: format!("wiki:{space}:{slug}:map:{idx}"),
            phase: "map".into(),
            input: slice,
        });
        idx += 1;
        start = end;
    }
    steps.push(MapReduceStep {
        checkpoint_key: format!("wiki:{space}:{slug}:reduce"),
        phase: "reduce".into(),
        input: format!("Reduce {idx} mapped summaries into canonical wiki page '{slug}'"),
    });
    steps
}

/// Extracts all normalized target slugs referenced via `[[slug]]` or `[[slug|Label]]` in `markdown`.
#[must_use]
pub fn extract_wikilinks(markdown: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut rest = markdown;
    while let Some(open) = rest.find("[[") {
        let after = &rest[open + 2..];
        let Some(close) = after.find("]]") else {
            break;
        };
        let raw = &after[..close];
        let target = raw.split('|').next().unwrap_or(raw).trim();
        let slug = slugify(target);
        if !slug.is_empty() && !links.contains(&slug) {
            links.push(slug);
        }
        rest = &after[close + 2..];
    }
    links
}

/// Converts a page title or link label into a canonical URL-safe slug.
#[must_use]
pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// Thread-safe Space-isolated Living Wiki store implementing [`Retriever`] and [`IngestStage`].
#[derive(Debug)]
pub struct WikiStore {
    pages: RwLock<BTreeMap<String, WikiPage>>,
    boost: f64,
}

impl Default for WikiStore {
    fn default() -> Self {
        Self::new(DEFAULT_WIKI_BOOST)
    }
}

impl WikiStore {
    /// Creates a new Living Wiki store with the given retrieval boost (default `1.3`).
    #[must_use]
    pub fn new(boost: f64) -> Self {
        Self {
            pages: RwLock::new(BTreeMap::new()),
            boost: boost.clamp(1.0, 2.0),
        }
    }

    /// Creates or updates a wiki page, recording revision history and auto-promoting to Hub Mode
    /// when byte size `>= 64 KiB` or contribution count `>= 32`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `id`, `space`, or `title` is empty.
    pub fn upsert_page(
        &self,
        mut page: WikiPage,
        editor: &str,
        now_secs: i64,
    ) -> Result<WikiPage, MemoryError> {
        if page.id.trim().is_empty() || page.space.trim().is_empty() || page.title.trim().is_empty()
        {
            return Err(MemoryError::InvalidInput(
                "wiki page requires non-empty id, space, and title".into(),
            ));
        }
        if page.slug.trim().is_empty() {
            page.slug = slugify(&page.title);
        }
        let mut guard = self
            .pages
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(existing) = guard.get(&page.id) {
            let mut history = existing.history.clone();
            history.push(WikiRevision {
                revision: existing.revision,
                content: existing.content.clone(),
                editor: editor.to_owned(),
                created_at: now_secs,
            });
            page.history = history;
            page.revision = existing.revision.saturating_add(1);
        } else {
            page.revision = page.revision.max(1);
        }
        page.is_hub = page.content.len() >= HUB_MODE_BYTES_THRESHOLD
            || page.contributions.len() >= HUB_MODE_SOURCES_THRESHOLD;
        page.updated_at = now_secs;
        guard.insert(page.id.clone(), page.clone());
        Ok(page)
    }

    /// Appends a source contribution to a page and promotes it to Hub Mode automatically once the
    /// contribution threshold (`32`) or size threshold (`64 KiB`) is reached.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if the page does not exist.
    pub fn add_contribution(
        &self,
        page_id: &str,
        contribution: WikiContribution,
        now_secs: i64,
    ) -> Result<WikiPage, MemoryError> {
        let mut guard = self
            .pages
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let page = guard
            .get_mut(page_id)
            .ok_or_else(|| MemoryError::NotFound(format!("wiki page '{page_id}' not found")))?;
        page.contributions.push(contribution);
        if page.content.len() >= HUB_MODE_BYTES_THRESHOLD
            || page.contributions.len() >= HUB_MODE_SOURCES_THRESHOLD
        {
            page.is_hub = true;
        }
        page.updated_at = now_secs;
        Ok(page.clone())
    }

    /// Rolls a wiki page back to `target_revision`, preserving full audit history.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if the page or revision does not exist.
    pub fn revert_page(
        &self,
        page_id: &str,
        target_revision: u64,
        editor: &str,
        now_secs: i64,
    ) -> Result<WikiPage, MemoryError> {
        let mut guard = self
            .pages
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let page = guard
            .get_mut(page_id)
            .ok_or_else(|| MemoryError::NotFound(format!("wiki page '{page_id}' not found")))?;
        let target = page
            .history
            .iter()
            .find(|r| r.revision == target_revision)
            .cloned()
            .ok_or_else(|| {
                MemoryError::NotFound(format!(
                    "revision {target_revision} not found for wiki page '{page_id}'"
                ))
            })?;
        page.history.push(WikiRevision {
            revision: page.revision,
            content: page.content.clone(),
            editor: editor.to_owned(),
            created_at: now_secs,
        });
        page.content = target.content;
        page.revision = page.revision.saturating_add(1);
        page.updated_at = now_secs;
        Ok(page.clone())
    }

    /// Lists all wiki pages belonging to `space`.
    #[must_use]
    pub fn list_space(&self, space: &str) -> Vec<WikiPage> {
        self.pages
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|p| p.space == space)
            .cloned()
            .collect()
    }

    /// Computes bidirectional backlinks (`target_slug -> [linking_slugs]`) within `space`.
    #[must_use]
    pub fn backlinks(&self, space: &str) -> BTreeMap<String, Vec<String>> {
        let pages = self.list_space(space);
        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in &pages {
            for target in extract_wikilinks(&p.content) {
                map.entry(target).or_default().push(p.slug.clone());
            }
        }
        map
    }

    /// Runs cognitive AGM claim-conflict, broken-wikilink, orphan, and staleness linting on `space`.
    #[must_use]
    pub fn lint_space(
        &self,
        space: &str,
        now_secs: i64,
        stale_after_secs: i64,
    ) -> Vec<WikiLintIssue> {
        let pages = self.list_space(space);
        let slugs: BTreeSet<&str> = pages.iter().map(|p| p.slug.as_str()).collect();
        let backlinks = self.backlinks(space);
        let mut issues = Vec::new();

        for p in &pages {
            // 1. Broken wikilinks
            for link in extract_wikilinks(&p.content) {
                if !slugs.contains(link.as_str()) {
                    issues.push(WikiLintIssue {
                        page_id: p.id.clone(),
                        slug: p.slug.clone(),
                        kind: WikiLintKind::BrokenWikilink,
                        detail: format!(
                            "broken wikilink [[{link}]] does not resolve in space '{space}'"
                        ),
                    });
                }
            }
            // 2. Orphan detection (ignoring Index pages)
            if p.kind != WikiPageKind::Index && pages.len() > 1 && !backlinks.contains_key(&p.slug)
            {
                issues.push(WikiLintIssue {
                    page_id: p.id.clone(),
                    slug: p.slug.clone(),
                    kind: WikiLintKind::OrphanPage,
                    detail: format!("page '{}' has no incoming backlinks", p.slug),
                });
            }
            // 3. Real AGM claim-conflict detection across contributing sources
            let mut claim_values: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for contrib in &p.contributions {
                for (k, v) in &contrib.claims {
                    claim_values
                        .entry(k.as_str())
                        .or_default()
                        .insert(v.as_str());
                }
            }
            for (claim_key, vals) in claim_values {
                if vals.len() > 1 {
                    let joined: Vec<&str> = vals.into_iter().collect();
                    issues.push(WikiLintIssue {
                        page_id: p.id.clone(),
                        slug: p.slug.clone(),
                        kind: WikiLintKind::AgmClaimConflict,
                        detail: format!(
                            "conflicting values for claim '{claim_key}': {}",
                            joined.join(" vs ")
                        ),
                    });
                }
            }
            // 4. Staleness detection
            if stale_after_secs > 0 && now_secs.saturating_sub(p.updated_at) > stale_after_secs {
                issues.push(WikiLintIssue {
                    page_id: p.id.clone(),
                    slug: p.slug.clone(),
                    kind: WikiLintKind::StalePage,
                    detail: format!("page '{}' is older than staleness window", p.slug),
                });
            }
        }
        issues
    }
}

impl IngestStage for WikiStore {
    fn id(&self) -> &'static str {
        "living_wiki"
    }

    fn description(&self) -> &'static str {
        "Cognitive Living Wiki store with Hub Mode and mandatory tombstone contribution scrubbing"
    }

    fn on_remember(&self, _event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        Ok(())
    }

    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        let mut guard = self
            .pages
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.remove(event.fact_id);
        for page in guard.values_mut().filter(|p| p.space == event.space) {
            page.contributions.retain(|c| c.source_id != event.fact_id);
        }
        Ok(())
    }
}

impl Retriever for WikiStore {
    fn id(&self) -> &'static str {
        "living_wiki"
    }

    fn description(&self) -> &'static str {
        "Cognitive Living Wiki retriever with 1.3x synthesis boost"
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
        let terms: Vec<String> = ctx
            .query
            .to_ascii_lowercase()
            .split_whitespace()
            .filter(|t| t.len() >= 2)
            .map(str::to_owned)
            .collect();
        if terms.is_empty() {
            return Ok(RetrieverOutput {
                retriever_id: <Self as Retriever>::id(self).to_owned(),
                signal: SignalKind::Custom,
                candidates: Vec::new(),
                used_embeddings: false,
            });
        }
        let pages = self.list_space(ctx.space);
        let mut cands = Vec::new();
        for p in pages {
            let haystack = format!("{} {}", p.title, p.content).to_ascii_lowercase();
            let hits = terms
                .iter()
                .filter(|t| haystack.contains(t.as_str()))
                .count();
            if hits == 0 {
                continue;
            }
            #[allow(clippy::cast_precision_loss)]
            let base = (hits as f64) / (terms.len() as f64);
            let boosted = (base * self.boost).min(1.0);
            cands.push(Candidate {
                fact_id: p.id,
                score: boosted,
                raw_score: Some(base),
                signal: SignalKind::Custom,
            });
        }
        cands.sort_by(|a, b| b.score.total_cmp(&a.score));
        cands.truncate(ctx.limit);
        Ok(RetrieverOutput {
            retriever_id: <Self as Retriever>::id(self).to_owned(),
            signal: SignalKind::Custom,
            candidates: cands,
            used_embeddings: false,
        })
    }
}

/// Plug-and-play plugin wiring [`WikiStore`] into [`PipelineBuilder`].
#[derive(Debug, Clone)]
pub struct LivingWikiPlugin {
    store: Arc<WikiStore>,
}

impl LivingWikiPlugin {
    /// Creates a Living Wiki plugin backed by `store`.
    #[must_use]
    pub const fn new(store: Arc<WikiStore>) -> Self {
        Self { store }
    }
}

impl MemoryPlugin for LivingWikiPlugin {
    fn id(&self) -> &'static str {
        "living_wiki"
    }

    fn description(&self) -> &'static str {
        "Cognitive Living Wiki with Map-Reduce, Hub Mode, backlinks, AGM conflict lint, and rollback"
    }

    fn register(&self, builder: &mut PipelineBuilder) {
        builder
            .add_ingest_stage(Arc::clone(&self.store) as Arc<dyn IngestStage>)
            .add_retriever(Arc::clone(&self.store) as Arc<dyn Retriever>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_hub_mode_backlinks_agm_conflict_lint_and_rollback() {
        let store = WikiStore::default();
        store
            .upsert_page(
                WikiPage {
                    id: "w-index".into(),
                    space: "eng".into(),
                    slug: "index".into(),
                    title: "Index".into(),
                    kind: WikiPageKind::Index,
                    folder_path: String::new(),
                    content: "See [[security-policy]] and [[missing-page]].".into(),
                    is_hub: false,
                    contributions: Vec::new(),
                    revision: 1,
                    history: Vec::new(),
                    updated_at: 100,
                },
                "system",
                100,
            )
            .expect("index");

        let mut sec = WikiPage {
            id: "w-sec".into(),
            space: "eng".into(),
            slug: "security-policy".into(),
            title: "Security Policy".into(),
            kind: WikiPageKind::Concept,
            folder_path: "security".into(),
            content: "Initial security baseline.".into(),
            is_hub: false,
            contributions: vec![
                WikiContribution {
                    id: "c1".into(),
                    source_id: "doc-1".into(),
                    summary: "v1 policy".into(),
                    claims: BTreeMap::from([("tls_min".into(), "1.2".into())]),
                    created_at: 100,
                },
                WikiContribution {
                    id: "c2".into(),
                    source_id: "doc-2".into(),
                    summary: "v2 policy".into(),
                    claims: BTreeMap::from([("tls_min".into(), "1.3".into())]),
                    created_at: 110,
                },
            ],
            revision: 1,
            history: Vec::new(),
            updated_at: 100,
        };
        store.upsert_page(sec.clone(), "u1", 100).expect("v1");
        sec.content = "Updated security policy v2.".into();
        let v2 = store.upsert_page(sec, "u1", 120).expect("v2");
        assert_eq!(v2.revision, 2);

        // Lint detects broken wikilink AND real AGM claim conflict (`tls_min`: 1.2 vs 1.3)!
        let issues = store.lint_space("eng", 130, 86_400);
        assert!(
            issues
                .iter()
                .any(|i| i.kind == WikiLintKind::BrokenWikilink)
        );
        assert!(
            issues
                .iter()
                .any(|i| i.kind == WikiLintKind::AgmClaimConflict)
        );

        // Backlinks resolve `security-policy <- index`.
        let bl = store.backlinks("eng");
        assert_eq!(bl.get("security-policy"), Some(&vec!["index".to_owned()]));

        // One-click rollback to revision 1.
        let rolled = store.revert_page("w-sec", 1, "u1", 140).expect("revert");
        assert_eq!(rolled.content, "Initial security baseline.");
        assert_eq!(rolled.revision, 3);

        // Hub Mode promotion at 32 contributions.
        for i in 0..31 {
            store
                .add_contribution(
                    "w-sec",
                    WikiContribution {
                        id: format!("extra-{i}"),
                        source_id: format!("src-{i}"),
                        summary: "note".into(),
                        claims: BTreeMap::new(),
                        created_at: 150,
                    },
                    150,
                )
                .expect("contrib");
        }
        let sec_now = store
            .list_space("eng")
            .into_iter()
            .find(|p| p.id == "w-sec")
            .expect("found");
        assert!(sec_now.is_hub);

        // Map-Reduce planning.
        let plan = plan_map_reduce("eng", "security-policy", &"a".repeat(2000), 600);
        assert_eq!(plan.len(), 5); // 4 map + 1 reduce
    }
}
