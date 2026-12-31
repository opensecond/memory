//! `opensecond-memory-plugin-web-search`:
//!
//! Pluggable web search configuration & URL filtering (`AuthorityTier::External`) supporting
//! Tavily, Brave, Exa, `SearXNG`, Google, and Bing providers, URL allow/deny domain rules, and
//! zero-dependency HTML-to-Markdown page extraction.

use opensecond_memory_sdk::traits::{MemoryPlugin, PipelineBuilder};
use serde::{Deserialize, Serialize};

/// Supported web-search providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebSearchProvider {
    /// Tavily Search API.
    Tavily,
    /// Brave Search API.
    Brave,
    /// Exa neural web search.
    Exa,
    /// Self-hosted `SearXNG` metasearch instance.
    Searxng,
    /// Google Custom Search JSON API.
    Google,
    /// Bing Web Search API.
    Bing,
}

/// Web search & fetch policy with URL allow/deny domain filtering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchPolicy {
    /// Active provider.
    pub provider: WebSearchProvider,
    /// Maximum results per query (default: 5).
    pub max_results: usize,
    /// Blocked domain suffixes (e.g. `"internal.local"`, `"badsite.example"`).
    #[serde(default)]
    pub blocked_domains: Vec<String>,
    /// Optional explicit domain allowlist (if non-empty, ONLY these domains pass).
    #[serde(default)]
    pub allowed_domains: Vec<String>,
}

impl Default for WebSearchPolicy {
    fn default() -> Self {
        Self {
            provider: WebSearchProvider::Searxng,
            max_results: 5,
            blocked_domains: Vec::new(),
            allowed_domains: Vec::new(),
        }
    }
}

impl WebSearchPolicy {
    /// Returns `true` if `url` passes the configured domain allow/deny rules.
    #[must_use]
    pub fn allows_url(&self, url: &str) -> bool {
        let host = extract_host(url);
        if host.is_empty() {
            return false;
        }
        if self.blocked_domains.iter().any(|d| host_matches(&host, d)) {
            return false;
        }
        if !self.allowed_domains.is_empty() {
            return self.allowed_domains.iter().any(|d| host_matches(&host, d));
        }
        true
    }
}

/// Normalized web-search snippet returned by any provider adapter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WebSearchHit {
    /// Result title.
    pub title: String,
    /// Canonical HTTPS URL.
    pub url: String,
    /// Concise snippet or extracted Markdown excerpt.
    pub snippet: String,
    /// Provider relevance score (`0.0..=1.0`).
    pub score: f64,
}

/// Filters raw web search results through `policy` and caps at `policy.max_results`.
#[must_use]
pub fn filter_web_hits(hits: Vec<WebSearchHit>, policy: &WebSearchPolicy) -> Vec<WebSearchHit> {
    hits.into_iter()
        .filter(|h| policy.allows_url(&h.url))
        .take(policy.max_results.max(1))
        .collect()
}

/// Extracts clean readable text/Markdown from raw HTML, stripping `<script>` and `<style>` blocks.
#[must_use]
pub fn html_to_markdown(html: &str) -> String {
    let mut cleaned = html.to_owned();
    for tag in ["script", "style", "nav", "footer"] {
        loop {
            let lower = cleaned.to_ascii_lowercase();
            let open = format!("<{tag}");
            let close = format!("</{tag}>");
            let Some(start) = lower.find(&open) else {
                break;
            };
            let end = lower[start..]
                .find(&close)
                .map_or(cleaned.len(), |off| start + off + close.len());
            cleaned.replace_range(start..end, "\n");
        }
    }
    let mut out = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    for ch in cleaned.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_host(url: &str) -> String {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or("");
    rest.split(['/', '?', '#', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn host_matches(host: &str, rule: &str) -> bool {
    let r = rule.trim().trim_start_matches('.').to_ascii_lowercase();
    !r.is_empty() && (host == r || host.ends_with(&format!(".{r}")))
}

/// Plug-and-play plugin descriptor for web search fallback.
#[derive(Debug, Clone, Default)]
pub struct WebSearchPlugin;

impl MemoryPlugin for WebSearchPlugin {
    fn id(&self) -> &'static str {
        "web_search"
    }

    fn description(&self) -> &'static str {
        "Pluggable web search fallback (Tavily, Brave, Exa, SearXNG, Google, Bing) with URL filtering"
    }

    fn register(&self, _builder: &mut PipelineBuilder) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_filter_and_html_extractor_work() {
        let policy = WebSearchPolicy {
            provider: WebSearchProvider::Brave,
            max_results: 3,
            blocked_domains: vec!["spam.example".into()],
            allowed_domains: vec!["docs.rs".into(), "rust-lang.org".into()],
        };
        assert!(policy.allows_url("https://docs.rs/axum/latest"));
        assert!(!policy.allows_url("https://spam.example/bad"));
        assert!(!policy.allows_url("https://unlisted.example/page"));

        let md = html_to_markdown(
            "<html><head><script>alert(1)</script></head><body><h1>Hello</h1><p>World</p></body></html>",
        );
        assert_eq!(md, "Hello World");
    }
}
