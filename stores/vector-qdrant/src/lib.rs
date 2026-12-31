//! `opensecond-memory-vector-qdrant`: Space-isolated Qdrant vector store adapter.
//!
//! Builds deterministic, Space-filtered Qdrant REST/gRPC point payloads so every search and
//! tombstone deletion strictly scopes to the authorized `space` payload filter.

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Connection & collection configuration for Qdrant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QdrantConfig {
    /// Qdrant HTTP/gRPC endpoint URL (must be validated via `opensecond-memory-security` SSRF guard).
    pub endpoint: String,
    /// Collection name (e.g. `"opensecond_memory"`).
    pub collection: String,
    /// Vector dimensionality (e.g. `768`, `1536`).
    pub vector_dim: usize,
}

impl QdrantConfig {
    /// Validates basic configuration invariants before connecting.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if endpoint, collection, or `vector_dim` is invalid.
    pub fn validate(&self) -> Result<(), MemoryError> {
        if self.endpoint.trim().is_empty()
            || self.collection.trim().is_empty()
            || self.vector_dim == 0
        {
            return Err(MemoryError::InvalidInput(
                "Qdrant config requires non-empty endpoint, collection, and vector_dim > 0".into(),
            ));
        }
        Ok(())
    }
}

/// Space-isolated Qdrant query & mutation builder.
#[derive(Debug, Clone)]
pub struct QdrantAdapter {
    config: QdrantConfig,
}

impl QdrantAdapter {
    /// Creates a new adapter after validating `config`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on invalid configuration.
    pub fn new(config: QdrantConfig) -> Result<Self, MemoryError> {
        config.validate()?;
        Ok(Self { config })
    }

    /// Returns the collection creation payload (`Cosine` distance).
    #[must_use]
    pub fn create_collection_payload(&self) -> Value {
        json!({
            "vectors": {
                "size": self.config.vector_dim,
                "distance": "Cosine"
            }
        })
    }

    /// Builds a Space-tagged point upsert payload.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if `vector.len() != vector_dim`.
    pub fn upsert_point_payload(
        &self,
        id: &str,
        space: &str,
        vector: &[f32],
        metadata: &Value,
    ) -> Result<Value, MemoryError> {
        if vector.len() != self.config.vector_dim {
            return Err(MemoryError::InvalidInput(format!(
                "vector dim mismatch: expected {}, got {}",
                self.config.vector_dim,
                vector.len()
            )));
        }
        Ok(json!({
            "points": [{
                "id": id,
                "vector": vector,
                "payload": {
                    "space": space,
                    "fact_id": id,
                    "meta": metadata,
                }
            }]
        }))
    }

    /// Builds a mandatory Space-filtered nearest-neighbor search payload.
    #[must_use]
    pub fn search_payload(&self, space: &str, query_vector: &[f32], limit: usize) -> Value {
        json!({
            "vector": query_vector,
            "limit": limit.clamp(1, 100),
            "with_payload": true,
            "filter": {
                "must": [{
                    "key": "space",
                    "match": { "value": space }
                }]
            }
        })
    }

    /// Builds an `on_forget` tombstone deletion payload scoped to `(space, fact_id)`.
    #[must_use]
    pub fn delete_point_payload(&self, space: &str, fact_id: &str) -> Value {
        json!({
            "filter": {
                "must": [
                    { "key": "space", "match": { "value": space } },
                    { "key": "fact_id", "match": { "value": fact_id } }
                ]
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qdrant_enforces_dim_and_mandatory_space_filter() {
        let adapter = QdrantAdapter::new(QdrantConfig {
            endpoint: "https://qdrant.example.com:6333".into(),
            collection: "osm".into(),
            vector_dim: 3,
        })
        .expect("adapter");
        assert!(
            adapter
                .upsert_point_payload("f1", "eng", &[0.1, 0.2], &json!({}))
                .is_err()
        );
        let search = adapter.search_payload("eng", &[0.1, 0.2, 0.3], 10);
        assert_eq!(search["filter"]["must"][0]["match"]["value"], "eng");
        let del = adapter.delete_point_payload("eng", "f1");
        assert_eq!(del["filter"]["must"][1]["match"]["value"], "f1");
    }
}
