//! `opensecond-memory-vector-opensearch`: Space-isolated `OpenSearch` / Elasticsearch hybrid
//! BM25 + kNN vector adapter.

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Configuration for `OpenSearch` / Elasticsearch hybrid indexing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSearchConfig {
    /// Cluster base URL (SSRF-validated before requests).
    pub endpoint: String,
    /// Target index name.
    pub index: String,
    /// Dense vector dimensionality.
    pub vector_dim: usize,
}

/// Space-isolated `OpenSearch` / Elasticsearch hybrid query & mapping builder.
#[derive(Debug, Clone)]
pub struct OpenSearchAdapter {
    config: OpenSearchConfig,
}

impl OpenSearchAdapter {
    /// Validates and constructs an [`OpenSearchAdapter`].
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on empty endpoint/index or zero dimension.
    pub fn new(config: OpenSearchConfig) -> Result<Self, MemoryError> {
        if config.endpoint.trim().is_empty()
            || config.index.trim().is_empty()
            || config.vector_dim == 0
        {
            return Err(MemoryError::InvalidInput(
                "OpenSearch config requires endpoint, index, and vector_dim > 0".into(),
            ));
        }
        Ok(Self { config })
    }

    /// Returns an `OpenSearch` kNN + BM25 index mapping with keyword `space` partitioning.
    #[must_use]
    pub fn index_mapping(&self) -> Value {
        json!({
            "settings": { "index": { "knn": true } },
            "mappings": {
                "properties": {
                    "space": { "type": "keyword" },
                    "fact_id": { "type": "keyword" },
                    "content": { "type": "text" },
                    "embedding": {
                        "type": "knn_vector",
                        "dimension": self.config.vector_dim,
                        "method": { "name": "hnsw", "space_type": "cosinesimil", "engine": "nmslib" }
                    }
                }
            }
        })
    }

    /// Builds a Space-isolated hybrid BM25 + kNN query payload.
    #[must_use]
    pub fn hybrid_search_payload(
        &self,
        space: &str,
        query_text: &str,
        query_vector: Option<&[f32]>,
        limit: usize,
    ) -> Value {
        let mut should = vec![json!({
            "match": { "content": { "query": query_text } }
        })];
        if let Some(vec) = query_vector {
            should.push(json!({
                "knn": {
                    "embedding": {
                        "vector": vec,
                        "k": limit.clamp(1, 100)
                    }
                }
            }));
        }
        json!({
            "size": limit.clamp(1, 100),
            "query": {
                "bool": {
                    "filter": [{ "term": { "space": space } }],
                    "should": should,
                    "minimum_should_match": 1
                }
            }
        })
    }

    /// Builds an `on_forget` `_delete_by_query` payload scoped to `(space, fact_id)`.
    #[must_use]
    pub fn delete_by_fact_payload(&self, space: &str, fact_id: &str) -> Value {
        json!({
            "query": {
                "bool": {
                    "filter": [
                        { "term": { "space": space } },
                        { "term": { "fact_id": fact_id } }
                    ]
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opensearch_builds_space_filtered_hybrid_and_delete_queries() {
        let adapter = OpenSearchAdapter::new(OpenSearchConfig {
            endpoint: "https://search.example.com:9200".into(),
            index: "osm_chunks".into(),
            vector_dim: 4,
        })
        .expect("adapter");
        let q = adapter.hybrid_search_payload("finance", "EBITDA", Some(&[0.1, 0.2, 0.3, 0.4]), 10);
        assert_eq!(q["query"]["bool"]["filter"][0]["term"]["space"], "finance");
        assert_eq!(
            q["query"]["bool"]["should"].as_array().map(Vec::len),
            Some(2)
        );
        let del = adapter.delete_by_fact_payload("finance", "doc-9");
        assert_eq!(
            del["query"]["bool"]["filter"][1]["term"]["fact_id"],
            "doc-9"
        );
    }
}
