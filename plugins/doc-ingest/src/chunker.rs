//! Adaptive 3-Tier Chunker with Atomic Protected Spans, Parent-Child Hierarchy,
//! and Live Chunking Debugger.
//!
//! 1. **Document Profiler** inspects heading structure, code fences, GFM tables, and LaTeX math.
//! 2. **Tier 1 (Heading Breadcrumbs)** splits at Markdown headings while storing `context_header`
//!    separately from `content` so byte/character offsets stay exact.
//! 3. **Tier 2 (Heuristic Boundaries)** splits on paragraph / sentence boundaries while treating
//!    fenced code blocks, GFM tables, and display LaTeX (`$$...$$`) as atomic protected spans.
//! 4. **Tier 3 (Recursive Fallback)** cleanly bounds oversized prose with deterministic overlap.
//! 5. **Parent-Child Mode** emits large unindexed `parent_text` chunks (~4096 chars) linked to
//!    small indexed child chunks (~384 chars) via `parent_chunk_id`, `prev_chunk_id`, `next_chunk_id`.

use opensecond_memory_sdk::enterprise::{ChunkType, DocumentChunk, SourceLocator};
use serde::{Deserialize, Serialize};

/// Detected structural profile of an input document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentProfile {
    /// Total Unicode characters.
    pub char_count: usize,
    /// Number of Markdown headings found.
    pub heading_count: usize,
    /// Number of fenced code blocks found.
    pub code_block_count: usize,
    /// Number of GFM table blocks found.
    pub table_block_count: usize,
    /// Number of display LaTeX math blocks (`$$...$$`) found.
    pub latex_block_count: usize,
    /// Selected chunking tier (`"tier1_headings"`, `"tier2_heuristic"`, `"tier3_recursive"`).
    pub selected_tier: String,
}

/// Configuration for [`AdaptiveChunker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkingPolicy {
    /// Target child chunk size in Unicode characters (default: 384).
    pub child_chunk_chars: usize,
    /// Overlap between consecutive child chunks (default: 64).
    pub child_overlap_chars: usize,
    /// Target parent chunk size in Unicode characters (default: 4096).
    pub parent_chunk_chars: usize,
    /// Emit `parent_text` wrapper chunks in addition to indexed child chunks (default: `true`).
    pub enable_parent_child: bool,
    /// Keep fenced code blocks, GFM tables, and display LaTeX intact (default: `true`).
    pub protect_atomic_spans: bool,
}

impl Default for ChunkingPolicy {
    fn default() -> Self {
        Self {
            child_chunk_chars: 384,
            child_overlap_chars: 64,
            parent_chunk_chars: 4096,
            enable_parent_child: true,
            protect_atomic_spans: true,
        }
    }
}

/// Diagnostic preview returned by the Live Chunking Debugger (`POST /api/v1/documents/parse-preview`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChunkDebugReport {
    /// Detected document profile.
    pub profile: DocumentProfile,
    /// Total parent chunks emitted.
    pub parent_count: usize,
    /// Total indexed child chunks emitted.
    pub child_count: usize,
    /// Preview chunks with exact `context_header`, `content`, `parent_chunk_id`, and `source_locators`.
    pub chunks: Vec<DocumentChunk>,
}

/// Pure zero-I/O Adaptive 3-Tier & Parent-Child Chunker.
#[derive(Debug, Clone, Default)]
pub struct AdaptiveChunker;

impl AdaptiveChunker {
    /// Profiles raw text and selects the optimal chunking tier.
    #[must_use]
    pub fn profile_document(text: &str) -> DocumentProfile {
        let mut heading_count = 0usize;
        let mut code_block_count = 0usize;
        let mut table_block_count = 0usize;
        let mut latex_block_count = 0usize;
        let mut in_fence = false;
        let mut in_table = false;
        let mut in_latex = false;

        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("```") || t.starts_with("~~~") {
                if !in_fence {
                    code_block_count += 1;
                }
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            if let Some(after_dollar) = t.strip_prefix("$$") {
                if !in_latex {
                    latex_block_count += 1;
                }
                if !after_dollar.contains("$$") {
                    in_latex = !in_latex;
                }
                continue;
            }
            if t.starts_with('#') && t.chars().take_while(|&c| c == '#').count() <= 6 {
                heading_count += 1;
            }
            if t.starts_with('|') && t.ends_with('|') {
                if !in_table {
                    table_block_count += 1;
                    in_table = true;
                }
            } else {
                in_table = false;
            }
        }

        let selected_tier = if heading_count >= 2 {
            "tier1_headings"
        } else if text.contains("\n\n") || code_block_count > 0 || table_block_count > 0 {
            "tier2_heuristic"
        } else {
            "tier3_recursive"
        }
        .to_owned();

        DocumentProfile {
            char_count: text.chars().count(),
            heading_count,
            code_block_count,
            table_block_count,
            latex_block_count,
            selected_tier,
        }
    }

    /// Splits `text` into linked [`DocumentChunk`] records according to `policy`.
    #[must_use]
    pub fn chunk_document(
        document_id: &str,
        space: &str,
        attempt: u64,
        text: &str,
        policy: &ChunkingPolicy,
        now_secs: i64,
    ) -> ChunkDebugReport {
        let profile = Self::profile_document(text);
        let sections = split_by_headings_and_protected_spans(text, policy.protect_atomic_spans);

        let mut chunks: Vec<DocumentChunk> = Vec::new();
        let mut parent_seq = 0usize;
        let mut child_seq = 0usize;
        let mut child_indices: Vec<usize> = Vec::new();

        for section in sections {
            let parent_slices = if policy.enable_parent_child {
                slice_with_budget(
                    &section.body,
                    policy.parent_chunk_chars.max(256),
                    0,
                    section.is_atomic,
                )
            } else {
                vec![(0usize, section.body.clone())]
            };

            for (parent_rel_offset, parent_text) in parent_slices {
                let parent_id = if policy.enable_parent_child {
                    parent_seq += 1;
                    let pid = format!("{document_id}:a{attempt}:p{parent_seq}");
                    let start = section.char_offset + parent_rel_offset;
                    let end = start + parent_text.chars().count();
                    chunks.push(DocumentChunk {
                        id: pid.clone(),
                        document_id: document_id.to_owned(),
                        space: space.to_owned(),
                        attempt,
                        chunk_type: ChunkType::ParentText,
                        parent_chunk_id: None,
                        prev_chunk_id: None,
                        next_chunk_id: None,
                        context_header: section.breadcrumb.clone(),
                        content: parent_text.clone(),
                        source_content: parent_text.clone(),
                        content_revision: 1,
                        source_locators: vec![SourceLocator::TextSpan { start, end }],
                        generated_questions: Vec::new(),
                        metadata: serde_json::json!({ "atomic": section.is_atomic }),
                        status: "ready".into(),
                        created_at: now_secs,
                        updated_at: now_secs,
                    });
                    Some(pid)
                } else {
                    None
                };

                let child_slices = slice_with_budget(
                    &parent_text,
                    policy.child_chunk_chars.max(64),
                    policy.child_overlap_chars.min(policy.child_chunk_chars / 2),
                    section.is_atomic,
                );
                for (child_rel_offset, child_text) in child_slices {
                    let trimmed = child_text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    child_seq += 1;
                    let cid = format!("{document_id}:a{attempt}:c{child_seq}");
                    let start = section.char_offset + parent_rel_offset + child_rel_offset;
                    let end = start + trimmed.chars().count();
                    let idx = chunks.len();
                    chunks.push(DocumentChunk {
                        id: cid,
                        document_id: document_id.to_owned(),
                        space: space.to_owned(),
                        attempt,
                        chunk_type: ChunkType::Text,
                        parent_chunk_id: parent_id.clone(),
                        prev_chunk_id: None,
                        next_chunk_id: None,
                        context_header: section.breadcrumb.clone(),
                        content: trimmed.to_owned(),
                        source_content: trimmed.to_owned(),
                        content_revision: 1,
                        source_locators: vec![SourceLocator::TextSpan { start, end }],
                        generated_questions: Vec::new(),
                        metadata: serde_json::json!({ "atomic": section.is_atomic }),
                        status: "ready".into(),
                        created_at: now_secs,
                        updated_at: now_secs,
                    });
                    child_indices.push(idx);
                }
            }
        }

        // Link `prev_chunk_id` and `next_chunk_id` across sequential indexed child chunks.
        for pair in child_indices.windows(2) {
            let prev_id = chunks[pair[0]].id.clone();
            let next_id = chunks[pair[1]].id.clone();
            chunks[pair[0]].next_chunk_id = Some(next_id);
            chunks[pair[1]].prev_chunk_id = Some(prev_id);
        }

        ChunkDebugReport {
            profile,
            parent_count: parent_seq,
            child_count: child_seq,
            chunks,
        }
    }
}

#[derive(Debug, Clone)]
struct SectionSpan {
    breadcrumb: String,
    body: String,
    char_offset: usize,
    is_atomic: bool,
}

#[allow(clippy::too_many_lines)]
fn split_by_headings_and_protected_spans(text: &str, protect_atomic: bool) -> Vec<SectionSpan> {
    let mut out = Vec::new();
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut buf = String::new();
    let mut buf_start = 0usize;
    let mut cursor = 0usize;
    let mut in_fence = false;
    let mut in_latex = false;
    let mut in_table = false;

    let breadcrumb_of = |stack: &[(usize, String)]| -> String {
        stack
            .iter()
            .map(|(_, h)| h.as_str())
            .collect::<Vec<_>>()
            .join(" > ")
    };

    let flush = |out: &mut Vec<SectionSpan>,
                 buf: &mut String,
                 start: usize,
                 stack: &[(usize, String)],
                 is_atomic: bool| {
        if buf.trim().is_empty() {
            buf.clear();
        } else {
            out.push(SectionSpan {
                breadcrumb: breadcrumb_of(stack),
                body: std::mem::take(buf),
                char_offset: start,
                is_atomic,
            });
        }
    };

    for raw_line in text.split_inclusive('\n') {
        let line_chars = raw_line.chars().count();
        let trimmed = raw_line.trim();

        if protect_atomic && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            if in_fence {
                buf.push_str(raw_line);
                flush(&mut out, &mut buf, buf_start, &heading_stack, true);
                in_fence = false;
                buf_start = cursor + line_chars;
            } else {
                flush(&mut out, &mut buf, buf_start, &heading_stack, false);
                buf_start = cursor;
                in_fence = true;
                buf.push_str(raw_line);
            }
            cursor += line_chars;
            continue;
        }
        if in_fence {
            buf.push_str(raw_line);
            cursor += line_chars;
            continue;
        }

        if protect_atomic && trimmed.starts_with("$$") {
            let single_line = trimmed.len() > 2 && trimmed[2..].contains("$$");
            if single_line {
                flush(&mut out, &mut buf, buf_start, &heading_stack, false);
                out.push(SectionSpan {
                    breadcrumb: breadcrumb_of(&heading_stack),
                    body: raw_line.to_owned(),
                    char_offset: cursor,
                    is_atomic: true,
                });
                buf_start = cursor + line_chars;
            } else if !in_latex {
                flush(&mut out, &mut buf, buf_start, &heading_stack, false);
                buf_start = cursor;
                in_latex = true;
                buf.push_str(raw_line);
            } else {
                buf.push_str(raw_line);
                flush(&mut out, &mut buf, buf_start, &heading_stack, true);
                in_latex = false;
                buf_start = cursor + line_chars;
            }
            cursor += line_chars;
            continue;
        }
        if in_latex {
            buf.push_str(raw_line);
            cursor += line_chars;
            continue;
        }

        let is_table_line = protect_atomic && trimmed.starts_with('|') && trimmed.ends_with('|');
        if is_table_line {
            if !in_table {
                flush(&mut out, &mut buf, buf_start, &heading_stack, false);
                buf_start = cursor;
                in_table = true;
            }
            buf.push_str(raw_line);
            cursor += line_chars;
            continue;
        } else if in_table {
            flush(&mut out, &mut buf, buf_start, &heading_stack, true);
            in_table = false;
            buf_start = cursor;
        }

        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|&c| c == '#').count();
            let title = trimmed[level..].trim();
            if level <= 6 && !title.is_empty() {
                flush(&mut out, &mut buf, buf_start, &heading_stack, false);
                while heading_stack.last().is_some_and(|(l, _)| *l >= level) {
                    heading_stack.pop();
                }
                heading_stack.push((level, format!("{} {title}", "#".repeat(level))));
                buf_start = cursor;
            }
        }

        buf.push_str(raw_line);
        cursor += line_chars;
    }

    flush(
        &mut out,
        &mut buf,
        buf_start,
        &heading_stack,
        in_fence || in_latex || in_table,
    );
    out
}

fn slice_with_budget(
    text: &str,
    max_chars: usize,
    overlap: usize,
    is_atomic: bool,
) -> Vec<(usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    if is_atomic || chars.len() <= max_chars {
        return vec![(0, text.to_owned())];
    }

    let mut slices = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let hard_end = (start + max_chars).min(chars.len());
        let end = if hard_end == chars.len() {
            hard_end
        } else {
            // Prefer paragraph, newline, or sentence boundary within last 35% of window.
            let min_break = start + (max_chars * 65 / 100);
            find_clean_break(&chars, min_break, hard_end).unwrap_or(hard_end)
        };
        let slice: String = chars[start..end].iter().collect();
        slices.push((start, slice));
        if end == chars.len() {
            break;
        }
        let next_start = end.saturating_sub(overlap);
        start = if next_start <= start { end } else { next_start };
    }
    slices
}

fn find_clean_break(chars: &[char], min_idx: usize, max_idx: usize) -> Option<usize> {
    for i in (min_idx..max_idx).rev() {
        if chars[i] == '\n' && i > 0 && chars[i - 1] == '\n' {
            return Some(i + 1);
        }
    }
    for i in (min_idx..max_idx).rev() {
        if matches!(chars[i], '.' | '!' | '?' | '\n') {
            return Some(i + 1);
        }
    }
    for i in (min_idx..max_idx).rev() {
        if chars[i].is_whitespace() {
            return Some(i + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_chunker_protects_code_tables_and_links_parent_child_siblings() {
        let doc = "\
# Platform Guide

## Deployment

Here is the deployment overview paragraph with enough content to explain the workflow cleanly.

```rust
fn deploy() {
    println!(\"atomic code block must never split\");
}
```

| Tier | SLA |
| --- | --- |
| Enterprise | 99.99% |

## Appendix

Additional operational details for production verification and failover drills.
";
        let policy = ChunkingPolicy {
            child_chunk_chars: 120,
            child_overlap_chars: 20,
            parent_chunk_chars: 1000,
            enable_parent_child: true,
            protect_atomic_spans: true,
        };
        let report = AdaptiveChunker::chunk_document("doc-1", "engineering", 1, doc, &policy, 100);
        assert_eq!(report.profile.selected_tier, "tier1_headings");
        assert_eq!(report.profile.code_block_count, 1);
        assert_eq!(report.profile.table_block_count, 1);
        assert!(report.parent_count >= 2);
        assert!(report.child_count >= 3);

        // Code block stays intact in a single child chunk.
        assert!(report.chunks.iter().any(|c| {
            c.chunk_type == ChunkType::Text
                && c.content.contains("fn deploy()")
                && c.content.contains("println!")
        }));
        // Sibling chain is wired.
        let children: Vec<_> = report
            .chunks
            .iter()
            .filter(|c| c.chunk_type == ChunkType::Text)
            .collect();
        assert_eq!(
            children[0].next_chunk_id.as_deref(),
            Some(children[1].id.as_str())
        );
        assert_eq!(
            children[1].prev_chunk_id.as_deref(),
            Some(children[0].id.as_str())
        );
    }
}
