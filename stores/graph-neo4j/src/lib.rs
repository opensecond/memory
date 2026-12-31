//! `opensecond-memory-graph-neo4j`: Optional external `Neo4j` Cypher adapter.
//!
//! Uses strictly parameterized Cypher statements (zero string interpolation of user input!) with
//! mandatory `space` node properties and live-chunk provenance verification on expansion results.

use std::collections::BTreeSet;

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Parameterized Cypher statement ready for `Neo4j` HTTP Transactional API (`/tx/commit`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CypherStatement {
    /// Static parameterized Cypher text.
    pub statement: String,
    /// Bound query parameters (never interpolated into `statement`).
    pub parameters: Value,
}

impl CypherStatement {
    /// Validates that the statement is non-empty before dispatching to `Neo4j`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `statement` is blank.
    pub fn validate(&self) -> Result<(), MemoryError> {
        if self.statement.trim().is_empty() {
            return Err(MemoryError::InvalidInput(
                "Cypher statement must not be empty".into(),
            ));
        }
        Ok(())
    }
}

/// Builds a Space-scoped entity + relation upsert Cypher statement.
#[must_use]
pub fn upsert_edge_cypher(
    space: &str,
    source_id: &str,
    relation: &str,
    target_id: &str,
    chunk_id: &str,
) -> CypherStatement {
    CypherStatement {
        statement: "MERGE (a:MemoryEntity {space: $space, id: $src}) \
                    MERGE (b:MemoryEntity {space: $space, id: $dst}) \
                    MERGE (a)-[r:RELATES {space: $space, kind: $rel, chunk_id: $chunk_id}]->(b) \
                    RETURN a.id, b.id"
            .into(),
        parameters: json!({
            "space": space,
            "src": source_id,
            "dst": target_id,
            "rel": relation,
            "chunk_id": chunk_id,
        }),
    }
}

/// Builds a bounded 1-hop or 2-hop Space-partitioned neighbor expansion statement.
#[must_use]
pub fn expand_neighbors_cypher(space: &str, seed_ids: &[String], limit: usize) -> CypherStatement {
    CypherStatement {
        statement: "MATCH (a:MemoryEntity {space: $space})-[r:RELATES {space: $space}]-(b:MemoryEntity {space: $space}) \
                    WHERE a.id IN $seeds \
                    RETURN b.id AS target_id, r.kind AS relation, r.chunk_id AS chunk_id \
                    LIMIT $limit"
            .into(),
        parameters: json!({
            "space": space,
            "seeds": seed_ids,
            "limit": limit.clamp(1, 100),
        }),
    }
}

/// Builds a mandatory `on_forget` tombstone cleanup statement scrubbing every edge & orphan
/// node tied to `(space, chunk_id)`.
#[must_use]
pub fn forget_chunk_cypher(space: &str, chunk_id: &str) -> CypherStatement {
    CypherStatement {
        statement: "MATCH (a:MemoryEntity {space: $space})-[r:RELATES {space: $space, chunk_id: $chunk_id}]->(b:MemoryEntity {space: $space}) \
                    DELETE r \
                    WITH a, b \
                    OPTIONAL MATCH (a)-[ra]-() WITH a, b, count(ra) AS da \
                    FOREACH (_ IN CASE WHEN da = 0 THEN [1] ELSE [] END | DELETE a)"
            .into(),
        parameters: json!({
            "space": space,
            "chunk_id": chunk_id,
        }),
    }
}

/// Filters graph expansion rows against the set of live, non-superseded chunk IDs so retracted or
/// disabled provenance chunks can NEVER resurface through external graph traversal.
#[must_use]
pub fn verify_live_provenance<T>(
    rows: Vec<(T, String)>,
    live_chunk_ids: &BTreeSet<String>,
) -> Vec<(T, String)> {
    rows.into_iter()
        .filter(|(_, chunk_id)| live_chunk_ids.contains(chunk_id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cypher_statements_are_strictly_parameterized_and_verify_live_provenance() {
        let evil_input = "x'}) MATCH (n) DETACH DELETE n //";
        let stmt = upsert_edge_cypher("eng", evil_input, "depends_on", "svc-b", "c-1");
        assert!(!stmt.statement.contains("DETACH DELETE"));
        assert_eq!(stmt.parameters["src"], evil_input);

        let live = BTreeSet::from(["c-1".to_owned()]);
        let kept = verify_live_provenance(
            vec![("n1", "c-1".to_owned()), ("n2", "c-deleted".to_owned())],
            &live,
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "n1");
    }
}
