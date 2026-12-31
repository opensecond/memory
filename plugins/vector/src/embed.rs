//! Optional local HTTP embedding client for hybrid semantic retrieval.

use std::sync::Once;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use opensecond_memory_sdk::error::MemoryError;

static INSTALL_CRYPTO: Once = Once::new();

fn ensure_crypto_provider() {
    INSTALL_CRYPTO.call_once(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Configuration for an optional OpenAI-compatible or Ollama HTTP embedding endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedConfig {
    /// Full HTTP endpoint URL (e.g. `http://127.0.0.1:11434/v1/embeddings`).
    pub url: String,
    /// Model identifier sent in the JSON payload.
    pub model: String,
    /// Optional Bearer API key.
    pub api_key: Option<String>,
}

/// Lightweight HTTP client producing dense float embeddings when configured.
#[derive(Debug, Clone)]
pub struct EmbedClient {
    config: EmbedConfig,
    http: reqwest::Client,
}

#[derive(Serialize)]
struct EmbedPayload<'a> {
    model: &'a str,
    input: &'a str,
}

#[derive(Deserialize)]
struct OpenAiEmbedResponse {
    data: Vec<OpenAiEmbedItem>,
}

#[derive(Deserialize)]
struct OpenAiEmbedItem {
    embedding: Vec<f32>,
}

#[derive(Deserialize)]
struct OllamaEmbedResponse {
    embedding: Vec<f32>,
}

impl EmbedClient {
    /// Constructs a new [`EmbedClient`] with a 5-second request timeout.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] if the HTTP client fails to initialize.
    pub fn new(config: EmbedConfig) -> Result<Self, MemoryError> {
        ensure_crypto_provider();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|err| MemoryError::Embedding(err.to_string()))?;
        Ok(Self { config, http })
    }

    /// Returns the configured model identifier.
    pub fn model(&self) -> &str {
        &self.config.model
    }

    /// Returns the configured embedding endpoint URL.
    pub fn url(&self) -> &str {
        &self.config.url
    }

    /// Returns the optional Bearer API key, if configured.
    pub fn api_key(&self) -> Option<&str> {
        self.config.api_key.as_deref()
    }

    /// Requests an embedding vector for `text`.
    ///
    /// Supports both OpenAI-compatible (`{ "data": [{ "embedding": [...] }] }`) and Ollama
    /// (`{ "embedding": [...] }`) JSON responses.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::Embedding`] on network failure, non-success HTTP status,
    /// invalid JSON, empty vectors, or non-finite values.
    pub async fn embed(&self, text: &str) -> Result<Vec<f32>, MemoryError> {
        let mut req = self.http.post(&self.config.url).json(&EmbedPayload {
            model: &self.config.model,
            input: text,
        });
        if let Some(key) = self.config.api_key.as_deref().filter(|k| !k.is_empty()) {
            req = req.bearer_auth(key);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| MemoryError::Embedding(err.to_string()))?;
        if !resp.status().is_success() {
            return Err(MemoryError::Embedding(format!(
                "embedding endpoint returned HTTP {}",
                resp.status()
            )));
        }
        let body = resp
            .bytes()
            .await
            .map_err(|err| MemoryError::Embedding(err.to_string()))?;

        let vec = if let Ok(openai) = serde_json::from_slice::<OpenAiEmbedResponse>(&body) {
            openai
                .data
                .into_iter()
                .next()
                .map(|item| item.embedding)
                .ok_or_else(|| MemoryError::Embedding("empty embedding data array".to_owned()))?
        } else if let Ok(ollama) = serde_json::from_slice::<OllamaEmbedResponse>(&body) {
            ollama.embedding
        } else {
            return Err(MemoryError::Embedding(
                "unrecognized embedding response JSON format".to_owned(),
            ));
        };

        if vec.is_empty() || vec.iter().any(|x| !x.is_finite()) {
            return Err(MemoryError::Embedding(
                "embedding vector was empty or contained non-finite values".to_owned(),
            ));
        }
        Ok(vec)
    }
}

/// Serializes an `f32` vector into compact little-endian bytes for SQLite BLOB storage.
pub fn encode_vector(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for v in vec {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Decodes little-endian bytes back into an `f32` vector.
pub fn decode_vector(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        let arr: [u8; 4] = chunk.try_into().ok()?;
        let val = f32::from_le_bytes(arr);
        if !val.is_finite() {
            return None;
        }
        out.push(val);
    }
    Some(out)
}

/// Computes cosine similarity between two dense vectors (`0.0` on mismatch or zero norm).
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;
    for (x, y) in a.iter().zip(b.iter()) {
        let xf = f64::from(*x);
        let yf = f64::from(*y);
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom == 0.0 || !denom.is_finite() {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_roundtrip_and_cosine_work() {
        let v = vec![0.5_f32, -0.25, 1.0, 0.0];
        let enc = encode_vector(&v);
        let dec = decode_vector(&enc).unwrap();
        assert_eq!(v, dec);
        assert!((cosine_similarity(&v, &dec) - 1.0).abs() < 1e-6);
        assert!((cosine_similarity(&[1.0, 0.0], &[0.0, 1.0])).abs() < 1e-6);
        assert!(cosine_similarity(&[1.0], &[1.0, 0.0]).abs() < 1e-6);
        assert!(decode_vector(&[1, 2, 3]).is_none());
    }
}
