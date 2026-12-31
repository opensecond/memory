//! Semantic write-gate (`ADD | NOOP | UPDATE | SUPERSEDE`), session text ingestion
//! (`HttpFactExtractor` with deterministic fallback), and idempotent Markdown importer.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::error::MemoryError;
use crate::pipeline::extractor::HttpFactExtractor;
use crate::store::MemoryEngine;
use crate::types::{
    AuthorityTier, FactRecord, ImportReceipt, IngestCandidate, IngestReceipt, IngestRequest,
    RememberRequest, WriteGateAction, WriteGateDecision,
};

const MAX_IMPORT_SECTION_CHARS: usize = 1_600;
const MIN_IMPORT_SECTION_CHARS: usize = 24;
const MAX_DETERMINISTIC_FACTS: usize = 12;

/// Pure semantic write-gate evaluating a candidate assertion against existing active facts in a
/// Space (`ADD | NOOP | UPDATE | SUPERSEDE`).
#[must_use]
pub fn evaluate_write_gate_against(
    existing: &[FactRecord],
    subject: &str,
    attribute: &str,
    value: &str,
    is_update_hint: bool,
) -> WriteGateDecision {
    let cand_tokens = normalize_tokens(value);
    let cand_norm = normalize_ws(value);
    let subj_norm = subject.trim().to_ascii_lowercase();
    let attr_norm = attribute.trim().to_ascii_lowercase();

    let mut best_sim = 0.0_f64;
    let mut best_fact: Option<&FactRecord> = None;
    let mut same_slot_fact: Option<&FactRecord> = None;

    for fact in existing {
        let f_subj = fact.subject.trim().to_ascii_lowercase();
        let f_attr = fact.attribute.trim().to_ascii_lowercase();
        if !subj_norm.is_empty() && f_subj == subj_norm && f_attr == attr_norm {
            same_slot_fact = Some(fact);
        }

        let f_norm = normalize_ws(&fact.value);
        if !cand_norm.is_empty() && f_norm == cand_norm {
            return WriteGateDecision {
                action: WriteGateAction::Noop,
                matched_fact_id: Some(fact.id.clone()),
                similarity: 1.0,
                reason: "exact duplicate of existing active fact".to_owned(),
            };
        }

        let f_tokens = normalize_tokens(&fact.value);
        let sim = token_jaccard(&cand_tokens, &f_tokens);
        if sim > best_sim {
            best_sim = sim;
            best_fact = Some(fact);
        }
    }

    if let Some(incumbent) = same_slot_fact {
        let inc_sim = token_jaccard(&cand_tokens, &normalize_tokens(&incumbent.value));
        if inc_sim >= 0.88 {
            return WriteGateDecision {
                action: WriteGateAction::Noop,
                matched_fact_id: Some(incumbent.id.clone()),
                similarity: inc_sim,
                reason: format!("same slot already holds equivalent value (sim={inc_sim:.2})"),
            };
        }
        return WriteGateDecision {
            action: if is_update_hint || inc_sim < 0.45 {
                WriteGateAction::Supersede
            } else {
                WriteGateAction::Update
            },
            matched_fact_id: Some(incumbent.id.clone()),
            similarity: inc_sim,
            reason: format!(
                "slot '{subj_norm}.{attr_norm}' already active with differing value (sim={inc_sim:.2})"
            ),
        };
    }

    if let Some(closest) = best_fact {
        if best_sim >= 0.82 {
            return WriteGateDecision {
                action: WriteGateAction::Noop,
                matched_fact_id: Some(closest.id.clone()),
                similarity: best_sim,
                reason: format!("near-duplicate of existing active fact (sim={best_sim:.2})"),
            };
        }
        if is_update_hint && best_sim >= 0.40 {
            return WriteGateDecision {
                action: WriteGateAction::Supersede,
                matched_fact_id: Some(closest.id.clone()),
                similarity: best_sim,
                reason: format!("explicit update overlapping incumbent fact (sim={best_sim:.2})"),
            };
        }
    }

    WriteGateDecision {
        action: WriteGateAction::Add,
        matched_fact_id: best_fact.map(|f| f.id.clone()),
        similarity: best_sim,
        reason: "novel assertion".to_owned(),
    }
}

#[derive(Debug, Clone)]
struct CandidateAssertion {
    subject: String,
    attribute: String,
    title: String,
    value: String,
    category: String,
    tags: Vec<String>,
    is_update: bool,
}

impl MemoryEngine {
    /// Evaluates the semantic write-gate for a candidate assertion inside `space`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on forbidden Space or SQLite failure.
    pub fn evaluate_write_gate(
        &self,
        space_opt: Option<&str>,
        subject: &str,
        attribute: &str,
        value: &str,
        is_update_hint: bool,
    ) -> Result<WriteGateDecision, MemoryError> {
        let space = self.policy().resolve_space(space_opt)?;
        let active = self.list_active_facts_in_space(&space)?;
        Ok(evaluate_write_gate_against(
            &active,
            subject,
            attribute,
            value,
            is_update_hint,
        ))
    }

    /// Distills raw session/conversation text into atomic facts & implicit traits using an
    /// optional [`HttpFactExtractor`] (with deterministic fallback) guarded by the semantic
    /// write-gate (`ADD | NOOP | UPDATE | SUPERSEDE`).
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only violation (when `!dry_run`), forbidden Space,
    /// empty text, or storage failure.
    #[allow(clippy::too_many_lines)]
    pub async fn ingest_text(
        &mut self,
        req: IngestRequest,
        extractor: Option<&HttpFactExtractor>,
    ) -> Result<IngestReceipt, MemoryError> {
        let space = if req.dry_run {
            self.policy().resolve_space(req.space.as_deref())?
        } else {
            self.policy().resolve_write_space(req.space.as_deref())?
        };
        let trimmed = req.text.trim();
        if trimmed.is_empty() {
            return Err(MemoryError::InvalidInput(
                "ingest text cannot be empty".to_owned(),
            ));
        }

        let source = req
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("ingest")
            .to_owned();
        let default_cat = req
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("general")
            .to_owned();
        let session_date = req.session_date.as_deref().unwrap_or("");

        let mut used_extractor = false;
        let mut candidates = Vec::new();
        if let Some(ext) = extractor {
            match ext.extract_session(session_date, trimmed).await {
                Ok(extracted) if !extracted.is_empty() => {
                    used_extractor = true;
                    for f in extracted.facts {
                        let fact_text = f.fact.trim();
                        if fact_text.is_empty() {
                            continue;
                        }
                        let cat = if f.category.trim().is_empty() {
                            default_cat.clone()
                        } else {
                            slugify(&f.category)
                        };
                        let subj = if f.entity.trim().is_empty() {
                            "user".to_owned()
                        } else {
                            f.entity.trim().to_owned()
                        };
                        let attr = format!("{cat}_{}", short_slug(fact_text, 4));
                        let title = format!("{subj}: {}", truncate_chars(fact_text, 72));
                        let mut tags = vec![cat.clone()];
                        if let Some(dt) = f.date_hint.as_deref().filter(|d| !d.trim().is_empty()) {
                            tags.push(dt.trim().to_owned());
                        }
                        candidates.push(CandidateAssertion {
                            subject: subj,
                            attribute: attr,
                            title,
                            value: fact_text.to_owned(),
                            category: cat,
                            tags,
                            is_update: f.is_update,
                        });
                    }
                    for trait_line in extracted.traits {
                        let t = trait_line.trim();
                        if t.is_empty() {
                            continue;
                        }
                        candidates.push(CandidateAssertion {
                            subject: "user".to_owned(),
                            attribute: format!("trait_{}", short_slug(t, 4)),
                            title: format!("Preference/Trait: {}", truncate_chars(t, 64)),
                            value: t.to_owned(),
                            category: "preferences".to_owned(),
                            tags: vec!["persona".to_owned(), "trait".to_owned()],
                            is_update: false,
                        });
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!("optional HTTP fact extractor failed; using fallback: {err}");
                }
            }
        }

        if candidates.is_empty() {
            candidates = deterministic_extract_candidates(trimmed, &default_cat);
        }

        let extracted_count = candidates.len();
        let authority = req.authority.unwrap_or(AuthorityTier::OwnerConfirmed);
        let mut active_snapshot = self.list_active_facts_in_space(&space)?;
        let mut decisions = Vec::with_capacity(extracted_count);
        let mut stored = 0_usize;
        let mut skipped_noop = 0_usize;
        let mut fact_ids = Vec::new();
        let mut previews = Vec::new();

        for cand in candidates {
            if req.dry_run {
                previews.push(IngestCandidate {
                    title: cand.title.clone(),
                    value: cand.value.clone(),
                    category: cand.category.clone(),
                });
            }
            let decision = evaluate_write_gate_against(
                &active_snapshot,
                &cand.subject,
                &cand.attribute,
                &cand.value,
                cand.is_update,
            );
            let is_noop = decision.action == WriteGateAction::Noop;
            decisions.push(decision);
            if is_noop {
                skipped_noop += 1;
                continue;
            }
            if req.dry_run {
                stored += 1;
                continue;
            }

            let receipt = self
                .remember(RememberRequest {
                    space: Some(space.clone()),
                    subject: Some(cand.subject),
                    attribute: Some(cand.attribute),
                    value: cand.value,
                    title: Some(cand.title),
                    category: Some(cand.category),
                    authority: Some(authority),
                    source: Some(source.clone()),
                    evidence: None,
                    tags: cand.tags,
                    pinned: false,
                    valid_from: None,
                    valid_until: None,
                    links: Vec::new(),
                })
                .await?;
            fact_ids.push(receipt.fact.id.clone());
            active_snapshot.push(receipt.fact);
            stored += 1;
        }

        Ok(IngestReceipt {
            space,
            used_extractor,
            dry_run: req.dry_run,
            extracted: extracted_count,
            stored,
            skipped_noop,
            fact_ids,
            decisions,
            candidates: previews,
        })
    }

    /// Idempotently imports one Markdown file or a directory of Markdown files into `space`.
    ///
    /// Secret-like filenames (`.env`, `credentials`, `secret`, `token`, `key`) and build/VCS
    /// directories (`.git`, `target`, `node_modules`) are skipped automatically.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError`] on read-only violation (when `!dry_run`), invalid path, or I/O error.
    pub async fn import_markdown_path(
        &mut self,
        path: &Path,
        space_opt: Option<&str>,
        dry_run: bool,
    ) -> Result<ImportReceipt, MemoryError> {
        let space = if dry_run {
            self.policy().resolve_space(space_opt)?
        } else {
            self.policy().resolve_write_space(space_opt)?
        };
        if !path.exists() {
            return Err(MemoryError::NotFound(format!(
                "import path '{}' does not exist",
                path.display()
            )));
        }

        let mut files = Vec::new();
        let mut files_skipped = 0_usize;
        collect_markdown_files(path, &mut files, &mut files_skipped)?;
        files.sort();

        let base_dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };

        let mut active_snapshot = self.list_active_facts_in_space(&space)?;
        let mut sections_found = 0_usize;
        let mut stored = 0_usize;
        let mut skipped_noop = 0_usize;
        let mut fact_ids = Vec::new();

        for file in &files {
            let content = std::fs::read_to_string(file)?;
            let rel = file
                .strip_prefix(base_dir)
                .unwrap_or(file)
                .display()
                .to_string();
            let file_stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("doc");
            let doc_slug = slugify(file_stem);
            let sections = split_markdown_sections(&content, file_stem);

            for (heading, body) in sections {
                let body_trimmed = body.trim();
                if body_trimmed.chars().count() < MIN_IMPORT_SECTION_CHARS {
                    continue;
                }
                sections_found += 1;
                let clipped = truncate_chars(body_trimmed, MAX_IMPORT_SECTION_CHARS);
                let attr = format!("section_{}", slugify(&heading));
                let title = format!("{file_stem} — {heading}");
                let decision = evaluate_write_gate_against(
                    &active_snapshot,
                    &doc_slug,
                    &attr,
                    &clipped,
                    false,
                );
                if decision.action == WriteGateAction::Noop {
                    skipped_noop += 1;
                    continue;
                }
                if dry_run {
                    stored += 1;
                    continue;
                }
                let receipt = self
                    .remember(RememberRequest {
                        space: Some(space.clone()),
                        subject: Some(doc_slug.clone()),
                        attribute: Some(attr),
                        value: clipped,
                        title: Some(title),
                        category: Some("imported".to_owned()),
                        authority: Some(AuthorityTier::OwnerConfirmed),
                        source: Some(format!("import:{rel}")),
                        evidence: None,
                        tags: vec!["imported".to_owned(), doc_slug.clone()],
                        pinned: false,
                        valid_from: None,
                        valid_until: None,
                        links: Vec::new(),
                    })
                    .await?;
                fact_ids.push(receipt.fact.id.clone());
                active_snapshot.push(receipt.fact);
                stored += 1;
            }
        }

        Ok(ImportReceipt {
            space,
            dry_run,
            files_scanned: files.len(),
            files_skipped,
            sections_found,
            stored,
            skipped_noop,
            fact_ids,
        })
    }
}

fn collect_markdown_files(
    path: &Path,
    out: &mut Vec<PathBuf>,
    skipped: &mut usize,
) -> Result<(), MemoryError> {
    if path.is_file() {
        if is_safe_markdown_file(path) {
            out.push(path.to_path_buf());
        } else {
            *skipped += 1;
        }
        return Ok(());
    }
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let p = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if p.is_dir() {
            if name_str.starts_with('.')
                || matches!(
                    name_str.as_ref(),
                    "node_modules" | "target" | "dist" | "build" | "vendor"
                )
            {
                continue;
            }
            collect_markdown_files(&p, out, skipped)?;
        } else if p.is_file() {
            if is_safe_markdown_file(&p) {
                out.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some("md") {
                *skipped += 1;
            }
        }
    }
    Ok(())
}

fn is_safe_markdown_file(path: &Path) -> bool {
    let ext_ok = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
    if !ext_ok {
        return false;
    }
    let lower = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    ![
        "secret",
        "credential",
        "token",
        "password",
        "private_key",
        ".env",
    ]
    .iter()
    .any(|bad| lower.contains(bad))
}

fn split_markdown_sections(content: &str, default_heading: &str) -> Vec<(String, String)> {
    // Strip YAML frontmatter if present.
    let body = strip_frontmatter(content);
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut cur_heading = default_heading.to_owned();
    let mut cur_lines: Vec<&str> = Vec::new();

    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(h) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            if !cur_lines.is_empty() {
                sections.push((cur_heading.clone(), cur_lines.join("\n")));
                cur_lines.clear();
            }
            let next_h = h.trim();
            if !next_h.is_empty() {
                next_h.clone_into(&mut cur_heading);
            }
        } else {
            cur_lines.push(line);
        }
    }
    if !cur_lines.is_empty() {
        sections.push((cur_heading, cur_lines.join("\n")));
    }
    sections
}

fn strip_frontmatter(content: &str) -> &str {
    let Some(rest) = content
        .strip_prefix("---\n")
        .or_else(|| content.strip_prefix("---\r\n"))
    else {
        return content;
    };
    if let Some(end) = rest.find("\n---") {
        let after = &rest[end + 4..];
        after.trim_start_matches(['\r', '\n'])
    } else {
        content
    }
}

fn deterministic_extract_candidates(text: &str, default_cat: &str) -> Vec<CandidateAssertion> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches(['-', '*', '•']).trim();
        if line.chars().count() < 16 || line.starts_with("```") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        let (category, is_update) = if lower.contains("prefer")
            || lower.contains("always use")
            || lower.contains("never ")
            || lower.contains("favorite")
        {
            ("preferences", false)
        } else if lower.contains("decided")
            || lower.contains("decision")
            || lower.contains("architecture")
            || lower.contains("moved to")
            || lower.contains("switched to")
        {
            (
                "architecture",
                lower.contains("moved to") || lower.contains("switched to"),
            )
        } else if lower.contains("rule") || lower.contains("lesson") || lower.contains("must ") {
            ("lessons", false)
        } else {
            (default_cat, false)
        };
        let value = truncate_chars(line, 500);
        let attr = format!("{}_{}", slugify(category), short_slug(&value, 4));
        out.push(CandidateAssertion {
            subject: "user".to_owned(),
            attribute: attr,
            title: truncate_chars(&value, 72),
            value,
            category: category.to_owned(),
            tags: vec![category.to_owned()],
            is_update,
        });
        if out.len() >= MAX_DETERMINISTIC_FACTS {
            break;
        }
    }
    if out.is_empty() && text.trim().chars().count() >= 10 {
        let value = truncate_chars(text.trim(), 600);
        out.push(CandidateAssertion {
            subject: "user".to_owned(),
            attribute: format!("{}_{}", slugify(default_cat), short_slug(&value, 4)),
            title: truncate_chars(&value, 72),
            value,
            category: default_cat.to_owned(),
            tags: vec![default_cat.to_owned()],
            is_update: false,
        });
    }
    out
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn normalize_tokens(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 2)
        .collect()
}

fn token_jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(b).count();
    let union = a.union(b).count();
    if union == 0 {
        0.0
    } else {
        #[allow(clippy::cast_precision_loss)]
        {
            inter as f64 / union as f64
        }
    }
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_owned();
    if trimmed.is_empty() {
        "note".to_owned()
    } else {
        trimmed.chars().take(40).collect()
    }
}

fn short_slug(s: &str, max_words: usize) -> String {
    let joined = s
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 2)
        .take(max_words)
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("_");
    if joined.is_empty() {
        "item".to_owned()
    } else {
        joined.chars().take(36).collect()
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let taken: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_gate_detects_noop_and_supersede() {
        let fact = FactRecord {
            id: "f1".to_owned(),
            space: "engineering".to_owned(),
            subject: "runtime".to_owned(),
            attribute: "embed_port".to_owned(),
            value: "EmbeddingGemma-300M runs on port 8795 with RTX 4070 CUDA".to_owned(),
            title: "Embed port".to_owned(),
            category: "architecture".to_owned(),
            authority: AuthorityTier::Owner,
            source: "test".to_owned(),
            evidence: None,
            slot_key: "runtime.embed_port".to_owned(),
            entity_id: "e1".to_owned(),
            claim_id: "c1".to_owned(),
            status: crate::types::FactStatus::Active,
            superseded_by: None,
            pinned: false,
            valid_from: 0,
            valid_until: None,
            created_at: 0,
            updated_at: 0,
            last_recalled_at: None,
            tags: Vec::new(),
        };

        let dup = evaluate_write_gate_against(
            std::slice::from_ref(&fact),
            "runtime",
            "embed_port",
            "EmbeddingGemma-300M runs on port 8795 with RTX 4070 CUDA",
            false,
        );
        assert_eq!(dup.action, WriteGateAction::Noop);

        let sup = evaluate_write_gate_against(
            std::slice::from_ref(&fact),
            "runtime",
            "embed_port",
            "Moved embedder to port 9900 on H100",
            true,
        );
        assert_eq!(sup.action, WriteGateAction::Supersede);
    }

    #[test]
    fn markdown_splitter_handles_frontmatter_and_headings() {
        let doc = "---\nname: test\n---\n# Title\nIntro text here with enough characters to keep.\n## Decisions\nAlways use strict Space isolation across projects.\n";
        let sections = split_markdown_sections(doc, "doc");
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].0, "Title");
        assert_eq!(sections[1].0, "Decisions");
    }
}
