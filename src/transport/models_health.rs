//! Live model health probing for `GET /api/models/health`.
//!
//! Probes every configured local model endpoint concurrently (without holding the engine mutex)
//! and checks whether the recommended GGUF weights exist in the local models directory, so that
//! people who use the models see what is ready, loading, unreachable, downloaded, or missing. The
//! memory works without any of them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::store::{MemoryEngine, now_unix_secs};

/// Timeout for each lightweight health probe against a local or remote model endpoint.
const PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Default installer command for fetching all recommended local models.
const INSTALL_ALL_COMMAND: &str = "curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models all";

/// Default command for checking and applying binary + model updates.
const UPDATE_COMMAND: &str = "curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --update --models all";

/// Live health status of one model slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelHealthStatus {
    /// Configured and responded healthy to a live HTTP probe.
    Ready,
    /// Configured and server responded HTTP 503 while loading weights into memory.
    Loading,
    /// Configured, but the HTTP endpoint did not answer or returned an error.
    Unreachable,
    /// Not configured via CLI flags yet, but the recommended GGUF file is already on disk.
    Downloaded,
    /// Neither configured nor present in the local models directory yet.
    Missing,
}

/// Live health snapshot for one model required or supported by `opensecond-memory`.
#[derive(Debug, Clone, Serialize)]
pub struct ModelHealthItem {
    /// Stable slot identifier (`embeddings`, `reranker`, `memory_model`, or `extractor`).
    pub id: &'static str,
    /// Human-readable display title.
    pub label: &'static str,
    /// Plain-language explanation of what this model powers.
    pub role: &'static str,
    /// Whether this model is part of the full-capability local stack.
    pub required: bool,
    /// Current live health status.
    pub status: ModelHealthStatus,
    /// Whether the server was launched with an endpoint URL for this model.
    pub configured: bool,
    /// Whether the recommended GGUF file already exists in the local models directory.
    pub downloaded: bool,
    /// Model identifier currently configured on the server (if configured).
    pub configured_model: Option<String>,
    /// Recommended open-weight local model name.
    pub recommended_model: &'static str,
    /// Recommended GGUF filename stored under the local models directory.
    pub filename: &'static str,
    /// Approximate download size label for UI display.
    pub size_label: &'static str,
    /// Sanitized endpoint URL (never includes embedded credentials or query strings).
    pub endpoint: Option<String>,
    /// Measured health-probe latency in milliseconds when reachable.
    pub latency_ms: Option<u64>,
    /// Direct Hugging Face GGUF download URL.
    pub download_url: &'static str,
    /// Public Hugging Face model card repository URL.
    pub repo_url: &'static str,
    /// One-line installer command to download just this model with SHA-256 verification.
    pub install_command: &'static str,
    /// Example local `llama-server` launch command.
    pub run_command: &'static str,
    /// CLI flags to connect `opensecond-memory` to this model server.
    pub cli_flag: &'static str,
    /// Human-readable status summary or probe diagnostic.
    pub detail: String,
}

/// Aggregate model health report returned by `GET /api/models/health`.
#[derive(Debug, Clone, Serialize)]
pub struct ModelsHealthReport {
    /// Unix timestamp (seconds) when the probe completed.
    pub checked_at: i64,
    /// `true` when every required model slot is currently `ready`.
    pub all_ready: bool,
    /// Number of required models currently `ready`.
    pub ready_count: usize,
    /// Total number of required models in the full local stack.
    pub required_count: usize,
    /// Display path of the local models directory (`~/.opensecond-memory/models` by default).
    pub models_dir: String,
    /// One-line command to download all required local models.
    pub install_all_command: &'static str,
    /// One-line command to fetch binary and model updates.
    pub update_command: &'static str,
    /// Ordered per-model health statuses.
    pub models: Vec<ModelHealthItem>,
}

/// Snapshot of configured endpoints extracted while briefly holding the engine lock.
#[derive(Debug, Clone)]
pub(crate) struct ConfiguredModelsSnapshot {
    embed: Option<EndpointSpec>,
    rerank: Option<EndpointSpec>,
    memory_model: Option<EndpointSpec>,
    extractor: Option<EndpointSpec>,
    models_dir: PathBuf,
    models_dir_display: String,
}

#[derive(Debug, Clone)]
struct EndpointSpec {
    url: String,
    model: Option<String>,
    api_key: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct ModelCatalogEntry {
    id: &'static str,
    label: &'static str,
    role: &'static str,
    required: bool,
    recommended_model: &'static str,
    filename: &'static str,
    size_label: &'static str,
    download_url: &'static str,
    repo_url: &'static str,
    install_command: &'static str,
    run_command: &'static str,
    cli_flag: &'static str,
}

const EMBEDDINGS_CATALOG: ModelCatalogEntry = ModelCatalogEntry {
    id: "embeddings",
    label: "Meaning",
    role: "Finds what was said in other words, or in another language.",
    required: true,
    recommended_model: "embeddinggemma-300M",
    filename: "embeddinggemma-300M-Q8_0.gguf",
    size_label: "318 MiB",
    download_url: "https://huggingface.co/ggml-org/embeddinggemma-300M-GGUF/resolve/main/embeddinggemma-300M-Q8_0.gguf",
    repo_url: "https://huggingface.co/ggml-org/embeddinggemma-300M-GGUF",
    install_command: "curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models embeddings",
    run_command: "llama-server -m ~/.opensecond-memory/models/embeddinggemma-300M-Q8_0.gguf --embedding --pooling mean -c 8192 -b 2048 -ub 2048 --parallel 4 --host 127.0.0.1 --port 8795",
    cli_flag: "--embed-url http://127.0.0.1:8795/v1/embeddings --embed-model embeddinggemma-300M",
};

const RERANKER_CATALOG: ModelCatalogEntry = ModelCatalogEntry {
    id: "reranker",
    label: "Second look",
    role: "Reads every hit next to your question, sorts them again, and can conclude that nothing fits.",
    required: true,
    recommended_model: "bge-reranker-v2-m3",
    filename: "bge-reranker-v2-m3-Q8_0.gguf",
    size_label: "606 MiB",
    download_url: "https://huggingface.co/gpustack/bge-reranker-v2-m3-GGUF/resolve/main/bge-reranker-v2-m3-Q8_0.gguf",
    repo_url: "https://huggingface.co/gpustack/bge-reranker-v2-m3-GGUF",
    install_command: "curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models reranker",
    run_command: "llama-server -m ~/.opensecond-memory/models/bge-reranker-v2-m3-Q8_0.gguf --alias bge-reranker-v2-m3 --reranking --pooling rank -ngl 99 -c 16384 -b 4096 -ub 4096 --parallel 4 --no-webui --host 127.0.0.1 --port 18996",
    cli_flag: "--rerank-url http://127.0.0.1:18996 --rerank-model bge-reranker-v2-m3",
};

const MEMORY_MODEL_CATALOG: ModelCatalogEntry = ModelCatalogEntry {
    id: "memory_model",
    label: "Our own 4B model",
    role: "Looks once more when the first hits miss something, and sums up what belongs together.",
    required: true,
    recommended_model: "opensecond-memory-4b-v1",
    filename: "opensecond-memory-4b-v1-Q4_K_M.gguf",
    size_label: "2.33 GiB",
    download_url: "https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF/resolve/main/opensecond-memory-4b-v1-Q4_K_M.gguf",
    repo_url: "https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF",
    install_command: "curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models memory-4b",
    run_command: "llama-server -m ~/.opensecond-memory/models/opensecond-memory-4b-v1-Q4_K_M.gguf --alias opensecond-memory-4b-v1 -ngl 99 -c 8192 -fa on -ctk q8_0 -ctv q8_0 -np 1 --no-webui --jinja --host 127.0.0.1 --port 18997",
    cli_flag: "--memory-model-url http://127.0.0.1:18997 --memory-model opensecond-memory-4b-v1",
};

const EXTRACTOR_CATALOG: ModelCatalogEntry = ModelCatalogEntry {
    id: "extractor",
    label: "Fact extractor",
    role: "Takes single facts out of longer texts while they are saved.",
    required: false,
    recommended_model: "opensecond-memory-4b-v1",
    filename: "opensecond-memory-4b-v1-Q4_K_M.gguf",
    size_label: "2.33 GiB",
    download_url: "https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF/resolve/main/opensecond-memory-4b-v1-Q4_K_M.gguf",
    repo_url: "https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF",
    install_command: "curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh -s -- --models memory-4b",
    run_command: "llama-server -m ~/.opensecond-memory/models/opensecond-memory-4b-v1-Q4_K_M.gguf --alias opensecond-memory-4b-v1 -ngl 99 -c 8192 -fa on -ctk q8_0 -ctv q8_0 -np 1 --no-webui --jinja --host 127.0.0.1 --port 18997",
    cli_flag: "--extract-url http://127.0.0.1:18997 --extract-model opensecond-memory-4b-v1",
};

impl ConfiguredModelsSnapshot {
    /// Captures all configured model endpoints from `engine` without performing any network I/O.
    pub(crate) fn from_engine(engine: &MemoryEngine) -> Self {
        let (models_dir, models_dir_display) = resolve_models_dir();
        Self {
            embed: engine.embed_client().map(|c| EndpointSpec {
                url: c.url().to_owned(),
                model: Some(c.model().to_owned()),
                api_key: c.api_key().map(str::to_owned),
            }),
            rerank: engine.http_reranker().map(|c| EndpointSpec {
                url: c.endpoint().to_owned(),
                model: c.model().map(str::to_owned),
                api_key: c.api_key().map(str::to_owned),
            }),
            memory_model: engine.memory_model().map(|c| EndpointSpec {
                url: c.endpoint_url().to_owned(),
                model: Some(c.model_name().to_owned()),
                api_key: c.api_key().map(str::to_owned),
            }),
            extractor: engine.http_extractor().map(|c| EndpointSpec {
                url: c.endpoint().to_owned(),
                model: Some(c.model().to_owned()),
                api_key: c.api_key().map(str::to_owned),
            }),
            models_dir,
            models_dir_display,
        }
    }

    /// Runs live HTTP health probes concurrently across all configured models and builds a
    /// [`ModelsHealthReport`].
    pub(crate) async fn probe(self) -> ModelsHealthReport {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .timeout(PROBE_TIMEOUT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let (embed_item, rerank_item, memory_item, extractor_item) = tokio::join!(
            probe_slot(
                &client,
                EMBEDDINGS_CATALOG,
                self.embed.as_ref(),
                &self.models_dir
            ),
            probe_slot(
                &client,
                RERANKER_CATALOG,
                self.rerank.as_ref(),
                &self.models_dir
            ),
            probe_slot(
                &client,
                MEMORY_MODEL_CATALOG,
                self.memory_model.as_ref(),
                &self.models_dir
            ),
            async {
                match self.extractor.as_ref() {
                    Some(spec) => Some(
                        probe_slot(&client, EXTRACTOR_CATALOG, Some(spec), &self.models_dir).await,
                    ),
                    None => None,
                }
            }
        );

        let mut models = vec![embed_item, rerank_item, memory_item];
        if let Some(ext) = extractor_item {
            models.push(ext);
        }

        let required_count = models.iter().filter(|m| m.required).count();
        let ready_count = models
            .iter()
            .filter(|m| m.required && m.status == ModelHealthStatus::Ready)
            .count();

        ModelsHealthReport {
            checked_at: now_unix_secs(),
            all_ready: required_count > 0 && ready_count == required_count,
            ready_count,
            required_count,
            models_dir: self.models_dir_display,
            install_all_command: INSTALL_ALL_COMMAND,
            update_command: UPDATE_COMMAND,
            models,
        }
    }
}

fn resolve_models_dir() -> (PathBuf, String) {
    if let Ok(explicit) = std::env::var("OPENSECOND_MEMORY_MODELS_DIR") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return (PathBuf::from(trimmed), trimmed.to_owned());
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok()
        .filter(|h| !h.trim().is_empty());
    match home {
        Some(h) => (
            PathBuf::from(h).join(".opensecond-memory").join("models"),
            "~/.opensecond-memory/models".to_owned(),
        ),
        None => (
            PathBuf::from(".opensecond-memory").join("models"),
            ".opensecond-memory/models".to_owned(),
        ),
    }
}

fn is_model_downloaded(models_dir: &Path, filename: &str) -> bool {
    let candidate = models_dir.join(filename);
    std::fs::metadata(&candidate).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

async fn probe_slot(
    client: &reqwest::Client,
    entry: ModelCatalogEntry,
    configured: Option<&EndpointSpec>,
    models_dir: &Path,
) -> ModelHealthItem {
    let downloaded = is_model_downloaded(models_dir, entry.filename);
    let Some(spec) = configured else {
        let (status, detail) = if downloaded {
            (
                ModelHealthStatus::Downloaded,
                format!(
                    "Downloaded ({}), start llama-server and pass {} to connect.",
                    entry.filename, entry.cli_flag
                ),
            )
        } else {
            (
                ModelHealthStatus::Missing,
                format!(
                    "Not downloaded ({}, {}). Download and start to enable.",
                    entry.recommended_model, entry.size_label
                ),
            )
        };
        return ModelHealthItem {
            id: entry.id,
            label: entry.label,
            role: entry.role,
            required: entry.required,
            status,
            configured: false,
            downloaded,
            configured_model: None,
            recommended_model: entry.recommended_model,
            filename: entry.filename,
            size_label: entry.size_label,
            endpoint: None,
            latency_ms: None,
            download_url: entry.download_url,
            repo_url: entry.repo_url,
            install_command: entry.install_command,
            run_command: entry.run_command,
            cli_flag: entry.cli_flag,
            detail,
        };
    };

    let endpoint = sanitize_endpoint(&spec.url);
    let probe = probe_http_endpoint(client, &spec.url, spec.api_key.as_deref()).await;

    ModelHealthItem {
        id: entry.id,
        label: entry.label,
        role: entry.role,
        required: entry.required,
        status: probe.status,
        configured: true,
        downloaded,
        configured_model: spec.model.clone(),
        recommended_model: entry.recommended_model,
        filename: entry.filename,
        size_label: entry.size_label,
        endpoint: Some(endpoint),
        latency_ms: probe.latency_ms,
        download_url: entry.download_url,
        repo_url: entry.repo_url,
        install_command: entry.install_command,
        run_command: entry.run_command,
        cli_flag: entry.cli_flag,
        detail: probe.detail,
    }
}

struct ProbeOutcome {
    status: ModelHealthStatus,
    latency_ms: Option<u64>,
    detail: String,
}

async fn probe_http_endpoint(
    client: &reqwest::Client,
    raw_url: &str,
    api_key: Option<&str>,
) -> ProbeOutcome {
    let Some(origin) = extract_origin(raw_url) else {
        return ProbeOutcome {
            status: ModelHealthStatus::Unreachable,
            latency_ms: None,
            detail: "Invalid endpoint URL".to_owned(),
        };
    };

    let candidates = [
        format!("{origin}/health"),
        format!("{origin}/v1/models"),
        format!("{origin}/api/tags"),
    ];

    let mut last_error = "Endpoint did not respond".to_owned();
    for probe_url in candidates {
        let start = Instant::now();
        let mut req = client.get(&probe_url);
        if let Some(key) = api_key.filter(|k| !k.trim().is_empty()) {
            req = req.bearer_auth(key);
        }
        match req.send().await {
            Ok(resp) => {
                let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                let code = resp.status();
                if code.is_success() {
                    return ProbeOutcome {
                        status: ModelHealthStatus::Ready,
                        latency_ms: Some(elapsed_ms),
                        detail: format!("Healthy ({elapsed_ms} ms)"),
                    };
                }
                if code.as_u16() == 503 {
                    return ProbeOutcome {
                        status: ModelHealthStatus::Loading,
                        latency_ms: Some(elapsed_ms),
                        detail: "Model server is starting up (HTTP 503)".to_owned(),
                    };
                }
                if code.as_u16() == 404 || code.as_u16() == 405 {
                    last_error = format!("Probe returned HTTP {}", code.as_u16());
                    continue;
                }
                return ProbeOutcome {
                    status: ModelHealthStatus::Unreachable,
                    latency_ms: Some(elapsed_ms),
                    detail: format!("Endpoint returned HTTP {}", code.as_u16()),
                };
            }
            Err(err) => {
                let msg = if err.is_timeout() {
                    "Timed out after 1.5s"
                } else if err.is_connect() {
                    "Connection refused (server not running)"
                } else {
                    "Could not reach model server"
                };
                msg.clone_into(&mut last_error);
                // Connection/timeout applies to the entire origin; no point trying other paths.
                break;
            }
        }
    }

    ProbeOutcome {
        status: ModelHealthStatus::Unreachable,
        latency_ms: None,
        detail: last_error,
    }
}

/// Extracts `scheme://host[:port]` from a configured HTTP/HTTPS URL, stripping any path, query,
/// fragment, or userinfo.
fn extract_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
        ("http", r)
    } else {
        ("https", trimmed.strip_prefix("https://")?)
    };
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    let host_port = authority.rsplit('@').next().unwrap_or(authority).trim();
    if host_port.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{host_port}"))
}

/// Sanitizes an endpoint URL for UI display by removing userinfo, query parameters, and fragments.
pub(crate) fn sanitize_endpoint(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(origin) = extract_origin(trimmed) else {
        return trimmed.to_owned();
    };
    let after_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or("");
    let path_only = after_scheme
        .find('/')
        .map_or("", |idx| &after_scheme[idx..])
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    if path_only.is_empty() || path_only == "/" {
        origin
    } else {
        format!("{origin}{path_only}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_credentials_and_query_params() {
        assert_eq!(
            sanitize_endpoint("http://user:secret@127.0.0.1:8795/v1/embeddings?key=abc#frag"),
            "http://127.0.0.1:8795/v1/embeddings"
        );
        assert_eq!(
            sanitize_endpoint("http://127.0.0.1:18997/"),
            "http://127.0.0.1:18997"
        );
    }

    #[test]
    fn extract_origin_handles_base_and_full_paths() {
        assert_eq!(
            extract_origin("http://127.0.0.1:18996/v1/rerank").as_deref(),
            Some("http://127.0.0.1:18996")
        );
        assert_eq!(
            extract_origin("https://models.example.com:8443/v1/chat/completions").as_deref(),
            Some("https://models.example.com:8443")
        );
        assert_eq!(extract_origin("not-a-url"), None);
    }
}
