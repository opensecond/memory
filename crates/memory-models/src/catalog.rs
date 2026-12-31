//! Multi-provider BYOM model registry, 3-layer hot-reloadable Model Catalog, safe server-side
//! cloning without secret exposure, and deletion reference guards.

use std::collections::{BTreeMap, BTreeSet};

use opensecond_memory_sdk::MemoryError;
use opensecond_model_gateway::{validate_base_url, validate_model_name};
use serde::{Deserialize, Serialize};

/// Five first-class BYOM model roles supported across `opensecond-memory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelType {
    /// Chat / grounded answer synthesis / fact extraction LLM.
    Chat,
    /// Dense vector embedding model.
    Embedding,
    /// Stage-2 cross-encoder reranker (text or multimodal).
    Rerank,
    /// Vision-language model (`VLM`) for Smart OCR & image captioning.
    Vision,
    /// Automatic speech recognition (`ASR`) audio transcription model.
    Asr,
}

/// Supported model provider slugs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSlug {
    /// `OpenAI` API or compatible gateway.
    OpenAi,
    /// Anthropic Messages API.
    Anthropic,
    /// Google Gemini / `GenAI`.
    Gemini,
    /// `DeepSeek` API.
    DeepSeek,
    /// Local Ollama runtime.
    Ollama,
    /// `OpenRouter` multi-provider proxy.
    OpenRouter,
    /// Cohere Embed / Rerank.
    Cohere,
    /// Jina Embed / Rerank.
    Jina,
    /// `HuggingFace` Text Embeddings Inference (`TEI`).
    Tei,
    /// `llama.cpp` / local GGUF server (including `opensecond-memory-4b-v1`).
    LlamaCpp,
    /// `Azure` `OpenAI` Service.
    AzureOpenAi,
    /// `LiteLLM` proxy.
    LiteLlm,
    /// Generic `OpenAI`-compatible custom provider.
    Custom,
}

/// Token & flat-call pricing in integer micro-units (`1_000_000` micros = 1.00 currency unit).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModelPricing {
    /// ISO currency code (`"USD"` or `"CNY"`).
    pub currency: String,
    /// Micro-units per 1M input tokens.
    pub input_per_million_micros: u64,
    /// Micro-units per 1M output tokens.
    pub output_per_million_micros: u64,
    /// Micro-units per 1M cache-read tokens.
    #[serde(default)]
    pub cache_read_per_million_micros: u64,
    /// Optional flat micro-units per API call (e.g. ASR / rerank calls).
    #[serde(default)]
    pub per_call_micros: u64,
}

impl ModelPricing {
    /// Estimates total cost in integer micro-units for a single call.
    #[must_use]
    pub fn compute_micros(&self, input_tokens: u64, output_tokens: u64, cache_read: u64) -> u64 {
        let inp = input_tokens.saturating_mul(self.input_per_million_micros) / 1_000_000;
        let out = output_tokens.saturating_mul(self.output_per_million_micros) / 1_000_000;
        let cache = cache_read.saturating_mul(self.cache_read_per_million_micros) / 1_000_000;
        self.per_call_micros
            .saturating_add(inp)
            .saturating_add(out)
            .saturating_add(cache)
    }
}

/// Registered workspace or built-in model entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDescriptor {
    /// Stable model record ID.
    pub id: String,
    /// Owning workspace ID (`None` for platform built-in models).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    /// Whether this model is platform-provided (visible to all workspaces, cannot be cloned).
    #[serde(default)]
    pub is_builtin: bool,
    /// Functional model type.
    pub model_type: ModelType,
    /// Provider slug.
    pub provider: ProviderSlug,
    /// Provider base URL.
    pub endpoint: String,
    /// Upstream model name / alias.
    pub model_name: String,
    /// Optional encrypted credential envelope (`enc:v1:...`), never serialized to list APIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credentials_ciphertext: Option<String>,
    /// Per-model background concurrency cap (never throttles interactive chat/recall).
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    /// Pricing table for `FinOps` cost metering.
    #[serde(default)]
    pub pricing: ModelPricing,
}

const fn default_max_concurrency() -> usize {
    32
}

/// Validates model endpoint & model name using [`opensecond_model_gateway`].
///
/// # Errors
///
/// Returns [`MemoryError::InvalidInput`] if either value fails validation.
pub fn validate_provider_endpoint(endpoint: &str, model_name: &str) -> Result<(), MemoryError> {
    validate_base_url(endpoint).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    validate_model_name(model_name).map_err(|e| MemoryError::InvalidInput(e.to_string()))?;
    Ok(())
}

/// Tracks active references to model IDs across Spaces, agents, and memory settings so a model
/// currently bound in production cannot be deleted while referenced.
#[derive(Debug, Default)]
pub struct ModelReferenceGuard {
    bindings: BTreeMap<String, BTreeSet<String>>,
}

impl ModelReferenceGuard {
    /// Creates an empty reference guard.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a binding (e.g. `"space:engineering:embedding"` -> `model_id`).
    pub fn bind(&mut self, model_id: &str, binding_ref: &str) {
        self.bindings
            .entry(model_id.to_owned())
            .or_default()
            .insert(binding_ref.to_owned());
    }

    /// Removes a binding.
    pub fn unbind(&mut self, model_id: &str, binding_ref: &str) {
        if let Some(set) = self.bindings.get_mut(model_id) {
            set.remove(binding_ref);
            if set.is_empty() {
                self.bindings.remove(model_id);
            }
        }
    }

    /// Rejects deletion if any Space, agent, or memory subsystem still references `model_id`.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] listing active bindings.
    pub fn assert_deletable(&self, model_id: &str) -> Result<(), MemoryError> {
        if let Some(refs) = self.bindings.get(model_id)
            && !refs.is_empty()
        {
            let list: Vec<&str> = refs.iter().map(String::as_str).collect();
            return Err(MemoryError::PermissionDenied(format!(
                "cannot delete model '{model_id}': still referenced by {list:?}"
            )));
        }
        Ok(())
    }
}

/// 3-layer hot-reloadable Model Catalog (embedded seed → file overlay → DB UI overlay) with
/// optimistic concurrency control (`revision`) and up to 20-revision rollback history.
#[derive(Debug, Default)]
pub struct ModelCatalog {
    revision: u64,
    seed: BTreeMap<String, ModelDescriptor>,
    file_overlay: BTreeMap<String, ModelDescriptor>,
    db_overlay: BTreeMap<String, ModelDescriptor>,
    history: Vec<(u64, BTreeMap<String, ModelDescriptor>)>,
}

impl ModelCatalog {
    /// Initializes the catalog with OpenSecond's built-in local cognitive defaults.
    #[must_use]
    pub fn with_defaults() -> Self {
        let mut seed = BTreeMap::new();
        for (id, mtype, name, endpoint) in [
            (
                "builtin-embed-gemma",
                ModelType::Embedding,
                "embeddinggemma-300m",
                "http://127.0.0.1:8795/v1",
            ),
            (
                "builtin-rerank-bge-m3",
                ModelType::Rerank,
                "bge-reranker-v2-m3",
                "http://127.0.0.1:18996/v1",
            ),
            (
                "builtin-memory-4b",
                ModelType::Chat,
                "opensecond-memory-4b-v1",
                "http://127.0.0.1:18997/v1",
            ),
        ] {
            seed.insert(
                id.to_owned(),
                ModelDescriptor {
                    id: id.to_owned(),
                    workspace_id: None,
                    is_builtin: true,
                    model_type: mtype,
                    provider: ProviderSlug::LlamaCpp,
                    endpoint: endpoint.to_owned(),
                    model_name: name.to_owned(),
                    credentials_ciphertext: None,
                    max_concurrency: 32,
                    pricing: ModelPricing {
                        currency: "USD".to_owned(),
                        ..ModelPricing::default()
                    },
                },
            );
        }
        Self {
            revision: 1,
            seed,
            file_overlay: BTreeMap::new(),
            db_overlay: BTreeMap::new(),
            history: Vec::new(),
        }
    }

    /// Returns current catalog revision for optimistic concurrency checks.
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Applies a deployment file overlay layer.
    pub fn set_file_overlay(&mut self, entries: Vec<ModelDescriptor>) {
        self.file_overlay = entries.into_iter().map(|m| (m.id.clone(), m)).collect();
    }

    /// Publishes a DB UI overlay with optimistic concurrency (`expected_revision`) and retains up
    /// to 20 snapshots for instant rollback.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] on revision mismatch or invalid endpoint/model name.
    pub fn publish_db_overlay(
        &mut self,
        expected_revision: u64,
        entries: Vec<ModelDescriptor>,
    ) -> Result<u64, MemoryError> {
        if expected_revision != self.revision {
            return Err(MemoryError::InvalidInput(format!(
                "catalog revision conflict: expected {expected_revision}, current {}",
                self.revision
            )));
        }
        for entry in &entries {
            validate_provider_endpoint(&entry.endpoint, &entry.model_name)?;
        }
        self.history.push((self.revision, self.db_overlay.clone()));
        if self.history.len() > 20 {
            self.history.remove(0);
        }
        self.db_overlay = entries.into_iter().map(|m| (m.id.clone(), m)).collect();
        self.revision += 1;
        Ok(self.revision)
    }

    /// Restores the DB overlay to a previous revision stored in history.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::NotFound`] if `target_revision` is not in history.
    pub fn rollback_db_overlay(&mut self, target_revision: u64) -> Result<u64, MemoryError> {
        let snap = self
            .history
            .iter()
            .rev()
            .find(|(rev, _)| *rev == target_revision)
            .map(|(_, map)| map.clone())
            .ok_or_else(|| {
                MemoryError::NotFound(format!("catalog revision {target_revision} not in history"))
            })?;
        self.db_overlay = snap;
        self.revision += 1;
        Ok(self.revision)
    }

    /// Resolves effective models visible to `workspace_id` (`is_builtin || workspace_id == ws`).
    #[must_use]
    pub fn list_for_workspace(&self, workspace_id: &str) -> Vec<ModelDescriptor> {
        let mut merged = self.seed.clone();
        merged.extend(self.file_overlay.clone());
        merged.extend(self.db_overlay.clone());
        merged
            .into_values()
            .filter(|m| m.is_builtin || m.workspace_id.as_deref() == Some(workspace_id))
            .collect()
    }

    /// Clones a workspace-owned model server-side (preserving encrypted credentials without
    /// returning plaintext secrets). Refuses cloning platform built-in models.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::PermissionDenied`] if the source model is built-in or belongs to
    /// another workspace.
    pub fn clone_workspace_model(
        &mut self,
        workspace_id: &str,
        source_id: &str,
        new_id: &str,
    ) -> Result<ModelDescriptor, MemoryError> {
        let all: BTreeMap<String, ModelDescriptor> = self
            .list_for_workspace(workspace_id)
            .into_iter()
            .map(|m| (m.id.clone(), m))
            .collect();
        let src = all
            .get(source_id)
            .ok_or_else(|| MemoryError::NotFound(format!("model '{source_id}' not found")))?;
        if src.is_builtin || src.workspace_id.as_deref() != Some(workspace_id) {
            return Err(MemoryError::PermissionDenied(
                "cannot clone built-in or foreign-workspace models".to_owned(),
            ));
        }
        let mut copy = src.clone();
        new_id.clone_into(&mut copy.id);
        self.db_overlay.insert(copy.id.clone(), copy.clone());
        self.revision += 1;
        Ok(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_three_layer_merge_occ_rollback_and_delete_guard() {
        let mut cat = ModelCatalog::with_defaults();
        assert_eq!(cat.list_for_workspace("ws1").len(), 3);

        let custom = ModelDescriptor {
            id: "ws1-gpt".to_owned(),
            workspace_id: Some("ws1".to_owned()),
            is_builtin: false,
            model_type: ModelType::Chat,
            provider: ProviderSlug::OpenAi,
            endpoint: "https://api.openai.com/v1".to_owned(),
            model_name: "gpt-4o-mini".to_owned(),
            credentials_ciphertext: Some("enc:v1:opaque".to_owned()),
            max_concurrency: 16,
            pricing: ModelPricing {
                currency: "USD".to_owned(),
                input_per_million_micros: 150_000,
                output_per_million_micros: 600_000,
                cache_read_per_million_micros: 75_000,
                per_call_micros: 0,
            },
        };

        assert!(cat.publish_db_overlay(999, vec![custom.clone()]).is_err());
        let r2 = cat.publish_db_overlay(1, vec![custom]).unwrap();
        assert_eq!(r2, 2);
        assert_eq!(cat.list_for_workspace("ws1").len(), 4);
        assert_eq!(cat.list_for_workspace("ws2").len(), 3);

        // Built-in clone rejected; workspace clone allowed
        assert!(
            cat.clone_workspace_model("ws1", "builtin-memory-4b", "c1")
                .is_err()
        );
        let cloned = cat
            .clone_workspace_model("ws1", "ws1-gpt", "ws1-gpt-copy")
            .unwrap();
        assert_eq!(
            cloned.credentials_ciphertext.as_deref(),
            Some("enc:v1:opaque")
        );

        // Rollback restores rev 1 overlay (empty)
        cat.rollback_db_overlay(1).unwrap();
        assert_eq!(cat.list_for_workspace("ws1").len(), 3);

        // Reference guard blocks deletion while bound
        let mut guard = ModelReferenceGuard::new();
        guard.bind("ws1-gpt", "space:eng:chat");
        assert!(guard.assert_deletable("ws1-gpt").is_err());
        guard.unbind("ws1-gpt", "space:eng:chat");
        assert!(guard.assert_deletable("ws1-gpt").is_ok());
    }
}
