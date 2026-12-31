//! Atomic in-place document reparse fencing and inline chunk/image OCC revision editing.

use opensecond_memory_sdk::MemoryError;
use opensecond_memory_sdk::enterprise::{
    ChunkRevision, DocumentChunk, DocumentParseStatus, DocumentRecord,
};
use serde::{Deserialize, Serialize};

/// Generation-fenced state machine for crash-safe atomic in-place document reparses.
///
/// Old chunks (`attempt == old_attempt`) remain live and searchable until `publish_attempt`
/// commits atomically, then retired chunks are returned for vector/blob garbage collection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReparseFence {
    /// Document identifier.
    pub document_id: String,
    /// Active published attempt visible to readers.
    pub active_attempt: u64,
    /// Pending staged attempt currently being parsed.
    pub staged_attempt: u64,
}

impl ReparseFence {
    /// Allocates a new monotonic reparse attempt for `doc`.
    #[must_use]
    pub fn begin(doc: &DocumentRecord) -> Self {
        Self {
            document_id: doc.id.clone(),
            active_attempt: doc.current_attempt,
            staged_attempt: doc.current_attempt.saturating_add(1),
        }
    }

    /// Atomically publishes the staged attempt if no newer attempt superseded it.
    ///
    /// Returns the retired chunk IDs from prior attempts ready for garbage collection.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Conflict`] if a newer attempt already published on `doc`.
    pub fn publish(
        &self,
        doc: &mut DocumentRecord,
        all_chunks: &mut Vec<DocumentChunk>,
        staged_chunks: Vec<DocumentChunk>,
        now_secs: i64,
    ) -> Result<Vec<String>, MemoryError> {
        if doc.current_attempt != self.active_attempt {
            return Err(MemoryError::Conflict(format!(
                "stale reparse attempt {} for document '{}' (active attempt is {})",
                self.staged_attempt, doc.id, doc.current_attempt
            )));
        }
        let retired: Vec<String> = all_chunks
            .iter()
            .filter(|c| c.document_id == doc.id && c.attempt <= self.active_attempt)
            .map(|c| c.id.clone())
            .collect();
        all_chunks.retain(|c| c.document_id != doc.id || c.attempt > self.active_attempt);
        all_chunks.extend(staged_chunks);
        doc.current_attempt = self.staged_attempt;
        doc.parse_status = DocumentParseStatus::Completed;
        doc.updated_at = now_secs;
        Ok(retired)
    }
}

/// Line-level diff entry returned for inline chunk revision comparisons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    /// `"same"`, `"removed"`, or `"added"`.
    pub op: String,
    /// Line text.
    pub text: String,
}

/// Applies an optimistic-concurrency inline edit to `chunk`, recording an immutable
/// [`ChunkRevision`] snapshot before mutation.
///
/// # Errors
///
/// Returns [`MemoryError::Conflict`] if `expected_revision != chunk.content_revision`.
pub fn edit_chunk_occ(
    chunk: &mut DocumentChunk,
    expected_revision: u64,
    new_content: String,
    editor_principal: &str,
    now_secs: i64,
) -> Result<ChunkRevision, MemoryError> {
    if chunk.content_revision != expected_revision {
        return Err(MemoryError::Conflict(format!(
            "chunk '{}' revision mismatch: expected {}, current {}",
            chunk.id, expected_revision, chunk.content_revision
        )));
    }
    let snapshot = ChunkRevision {
        id: format!("{}:rev:{}", chunk.id, chunk.content_revision),
        chunk_id: chunk.id.clone(),
        revision: chunk.content_revision,
        content: chunk.content.clone(),
        editor_principal: editor_principal.to_owned(),
        created_at: now_secs,
    };
    chunk.content = new_content;
    chunk.content_revision = chunk.content_revision.saturating_add(1);
    chunk.updated_at = now_secs;
    Ok(snapshot)
}

/// One-click revert of `chunk` to a previously captured [`ChunkRevision`], preserving full history.
///
/// # Errors
///
/// Returns [`MemoryError::Conflict`] if `expected_revision != chunk.content_revision`.
pub fn revert_chunk_to_revision(
    chunk: &mut DocumentChunk,
    expected_revision: u64,
    target: &ChunkRevision,
    editor_principal: &str,
    now_secs: i64,
) -> Result<ChunkRevision, MemoryError> {
    edit_chunk_occ(
        chunk,
        expected_revision,
        target.content.clone(),
        editor_principal,
        now_secs,
    )
}

/// Computes a deterministic line-level diff between `before` and `after`.
#[must_use]
pub fn diff_lines(before: &str, after: &str) -> Vec<DiffLine> {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let mut out = Vec::new();
    let max_len = old_lines.len().max(new_lines.len());
    for i in 0..max_len {
        match (old_lines.get(i), new_lines.get(i)) {
            (Some(&a), Some(&b)) if a == b => out.push(DiffLine {
                op: "same".into(),
                text: a.to_owned(),
            }),
            (Some(&a), Some(&b)) => {
                out.push(DiffLine {
                    op: "removed".into(),
                    text: a.to_owned(),
                });
                out.push(DiffLine {
                    op: "added".into(),
                    text: b.to_owned(),
                });
            }
            (Some(&a), None) => out.push(DiffLine {
                op: "removed".into(),
                text: a.to_owned(),
            }),
            (None, Some(&b)) => out.push(DiffLine {
                op: "added".into(),
                text: b.to_owned(),
            }),
            (None, None) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use opensecond_memory_sdk::enterprise::{ChunkType, ClassificationTier};

    use super::*;

    fn sample_chunk(attempt: u64) -> DocumentChunk {
        DocumentChunk {
            id: format!("c-{attempt}"),
            document_id: "doc-1".into(),
            space: "engineering".into(),
            attempt,
            chunk_type: ChunkType::Text,
            parent_chunk_id: None,
            prev_chunk_id: None,
            next_chunk_id: None,
            context_header: String::new(),
            content: "Original paragraph".into(),
            source_content: "Original paragraph".into(),
            content_revision: 1,
            source_locators: Vec::new(),
            generated_questions: Vec::new(),
            metadata: serde_json::json!({}),
            status: "ready".into(),
            created_at: 10,
            updated_at: 10,
        }
    }

    #[test]
    fn reparse_fence_swaps_atomically_and_rejects_stale_attempts() {
        let mut doc = DocumentRecord {
            id: "doc-1".into(),
            workspace_id: "default".into(),
            space: "engineering".into(),
            folder_path: String::new(),
            title: "spec.pdf".into(),
            source_type: "file".into(),
            datasource_id: None,
            external_id: None,
            file_hash: String::new(),
            blob_id: None,
            parse_status: DocumentParseStatus::Completed,
            current_attempt: 1,
            pending_subtasks: 0,
            classification: ClassificationTier::Internal,
            profile: serde_json::json!({}),
            custom_metadata: BTreeMap::new(),
            created_at: 10,
            updated_at: 10,
        };
        let mut chunks = vec![sample_chunk(1)];
        let fence_a = ReparseFence::begin(&doc);
        let fence_b = ReparseFence::begin(&doc);

        let retired = fence_a
            .publish(&mut doc, &mut chunks, vec![sample_chunk(2)], 20)
            .expect("publish a");
        assert_eq!(retired, vec!["c-1"]);
        assert_eq!(doc.current_attempt, 2);
        assert!(
            fence_b
                .publish(&mut doc, &mut chunks, vec![sample_chunk(2)], 25)
                .is_err()
        );
    }

    #[test]
    fn inline_occ_edit_and_one_click_revert_preserve_history() {
        let mut chunk = sample_chunk(1);
        let rev1 = edit_chunk_occ(&mut chunk, 1, "Edited paragraph".into(), "web_user:u1", 20)
            .expect("edit");
        assert_eq!(chunk.content_revision, 2);
        assert!(edit_chunk_occ(&mut chunk, 1, "Stale".into(), "web_user:u2", 21).is_err());

        let rev2 =
            revert_chunk_to_revision(&mut chunk, 2, &rev1, "web_user:u1", 30).expect("revert");
        assert_eq!(chunk.content, "Original paragraph");
        assert_eq!(chunk.content_revision, 3);
        assert_eq!(rev2.content, "Edited paragraph");

        let diff = diff_lines(&rev1.content, &rev2.content);
        assert_eq!(diff.len(), 2);
        assert_eq!(diff[0].op, "removed");
        assert_eq!(diff[1].op, "added");
    }
}
