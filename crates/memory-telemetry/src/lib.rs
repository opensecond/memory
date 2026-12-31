//! Enterprise observability for `opensecond-memory`:
//!
//! - [`MetricsRegistry`]: Lock-free atomic Prometheus text-format (`0.0.4`) exporter powering
//!   `GET /metrics` (recall latencies, remember/forget/recall counters, token spend, ingest queue
//!   depth, and open circuit breakers).
//! - [`TraceContext`] & [`OtlpSpanBatch`]: W3C `traceparent` parser/propagator and OTLP/HTTP JSON
//!   span batch builder compatible with Langfuse v3 (`/api/public/otel/v1/traces`), Jaeger,
//!   Datadog, and Grafana Tempo.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use opensecond_memory_sdk::MemoryError;
use serde::{Deserialize, Serialize};

/// Lock-free atomic metrics registry rendered in Prometheus exposition format `0.0.4`.
#[derive(Debug, Default)]
pub struct MetricsRegistry {
    recalls_total: AtomicU64,
    remembers_total: AtomicU64,
    forgets_total: AtomicU64,
    http_errors_total: AtomicU64,
    model_tokens_total: AtomicU64,
    model_cost_micros_total: AtomicU64,
    recall_le_10ms: AtomicU64,
    recall_le_50ms: AtomicU64,
    recall_le_250ms: AtomicU64,
    recall_le_1000ms: AtomicU64,
    recall_latency_sum_ms: AtomicU64,
    open_circuits_gauge: AtomicU64,
    pending_jobs_gauge: AtomicU64,
}

impl MetricsRegistry {
    /// Creates a zeroed metrics registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a completed recall operation with latency in milliseconds.
    pub fn observe_recall(&self, latency_ms: u64) {
        self.recalls_total.fetch_add(1, Ordering::Relaxed);
        self.recall_latency_sum_ms
            .fetch_add(latency_ms, Ordering::Relaxed);
        if latency_ms <= 10 {
            self.recall_le_10ms.fetch_add(1, Ordering::Relaxed);
        }
        if latency_ms <= 50 {
            self.recall_le_50ms.fetch_add(1, Ordering::Relaxed);
        }
        if latency_ms <= 250 {
            self.recall_le_250ms.fetch_add(1, Ordering::Relaxed);
        }
        if latency_ms <= 1_000 {
            self.recall_le_1000ms.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Increments the remember counter.
    pub fn inc_remember(&self) {
        self.remembers_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Increments the forget counter.
    pub fn inc_forget(&self) {
        self.forgets_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Increments HTTP error counter.
    pub fn inc_http_error(&self) {
        self.http_errors_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Adds settled model token & cost telemetry.
    pub fn add_model_usage(&self, tokens: u64, cost_micros: u64) {
        self.model_tokens_total.fetch_add(tokens, Ordering::Relaxed);
        self.model_cost_micros_total
            .fetch_add(cost_micros, Ordering::Relaxed);
    }

    /// Sets live gauge values for runtime ops queues & circuit breakers.
    pub fn set_runtime_gauges(&self, pending_jobs: u64, open_circuits: u64) {
        self.pending_jobs_gauge
            .store(pending_jobs, Ordering::Relaxed);
        self.open_circuits_gauge
            .store(open_circuits, Ordering::Relaxed);
    }

    /// Renders all metrics in standard Prometheus `text/plain; version=0.0.4` format.
    #[must_use]
    #[allow(clippy::similar_names)]
    pub fn render_prometheus(&self) -> String {
        let recalls = self.recalls_total.load(Ordering::Relaxed);
        let remembers = self.remembers_total.load(Ordering::Relaxed);
        let forgets = self.forgets_total.load(Ordering::Relaxed);
        let errors = self.http_errors_total.load(Ordering::Relaxed);
        let tokens = self.model_tokens_total.load(Ordering::Relaxed);
        let micros = self.model_cost_micros_total.load(Ordering::Relaxed);
        let le_10 = self.recall_le_10ms.load(Ordering::Relaxed);
        let le_50 = self.recall_le_50ms.load(Ordering::Relaxed);
        let le_250 = self.recall_le_250ms.load(Ordering::Relaxed);
        let le_1000 = self.recall_le_1000ms.load(Ordering::Relaxed);
        let sum_ms = self.recall_latency_sum_ms.load(Ordering::Relaxed);
        let pending = self.pending_jobs_gauge.load(Ordering::Relaxed);
        let circuits = self.open_circuits_gauge.load(Ordering::Relaxed);

        let mut out = String::with_capacity(1024);
        let _ = writeln!(
            out,
            "# HELP opensecond_memory_recalls_total Total recall queries executed.\n\
             # TYPE opensecond_memory_recalls_total counter\n\
             opensecond_memory_recalls_total {recalls}\n\
             # HELP opensecond_memory_remembers_total Total remember writes executed.\n\
             # TYPE opensecond_memory_remembers_total counter\n\
             opensecond_memory_remembers_total {remembers}\n\
             # HELP opensecond_memory_forgets_total Total forget unlearning cascades.\n\
             # TYPE opensecond_memory_forgets_total counter\n\
             opensecond_memory_forgets_total {forgets}\n\
             # HELP opensecond_memory_http_errors_total Total HTTP 4xx/5xx responses.\n\
             # TYPE opensecond_memory_http_errors_total counter\n\
             opensecond_memory_http_errors_total {errors}\n\
             # HELP opensecond_memory_model_tokens_total Total metered model tokens.\n\
             # TYPE opensecond_memory_model_tokens_total counter\n\
             opensecond_memory_model_tokens_total {tokens}\n\
             # HELP opensecond_memory_model_cost_micros_total Total metered model cost in micro-units.\n\
             # TYPE opensecond_memory_model_cost_micros_total counter\n\
             opensecond_memory_model_cost_micros_total {micros}\n\
             # HELP opensecond_memory_recall_latency_ms Recall latency distribution in milliseconds.\n\
             # TYPE opensecond_memory_recall_latency_ms histogram\n\
             opensecond_memory_recall_latency_ms_bucket{{le=\"10\"}} {le_10}\n\
             opensecond_memory_recall_latency_ms_bucket{{le=\"50\"}} {le_50}\n\
             opensecond_memory_recall_latency_ms_bucket{{le=\"250\"}} {le_250}\n\
             opensecond_memory_recall_latency_ms_bucket{{le=\"1000\"}} {le_1000}\n\
             opensecond_memory_recall_latency_ms_bucket{{le=\"+Inf\"}} {recalls}\n\
             opensecond_memory_recall_latency_ms_sum {sum_ms}\n\
             opensecond_memory_recall_latency_ms_count {recalls}\n\
             # HELP opensecond_memory_durable_jobs_pending Pending durable background jobs.\n\
             # TYPE opensecond_memory_durable_jobs_pending gauge\n\
             opensecond_memory_durable_jobs_pending {pending}\n\
             # HELP opensecond_memory_model_circuits_open Currently open failover circuit breakers.\n\
             # TYPE opensecond_memory_model_circuits_open gauge\n\
             opensecond_memory_model_circuits_open {circuits}"
        );
        out
    }
}

/// W3C Trace Context (`traceparent: 00-<32-hex-trace-id>-<16-hex-span-id>-<2-hex-flags>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceContext {
    /// 32-char lowercase hex trace ID.
    pub trace_id: String,
    /// 16-char lowercase hex span ID.
    pub span_id: String,
    /// Whether this trace is sampled (`flags & 0x01 == 1`).
    pub sampled: bool,
}

impl TraceContext {
    /// Parses a W3C `traceparent` header value.
    ///
    /// # Errors
    ///
    /// Returns [`MemoryError::InvalidInput`] if header syntax or hex lengths are invalid.
    pub fn parse_traceparent(raw: &str) -> Result<Self, MemoryError> {
        let parts: Vec<&str> = raw.trim().split('-').collect();
        if parts.len() != 4
            || parts[0] != "00"
            || parts[1].len() != 32
            || parts[2].len() != 16
            || parts[3].len() != 2
        {
            return Err(MemoryError::InvalidInput(format!(
                "invalid W3C traceparent '{raw}'"
            )));
        }
        if !parts[1].bytes().all(|b| b.is_ascii_hexdigit())
            || !parts[2].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(MemoryError::InvalidInput(
                "traceparent IDs must be valid hex".to_owned(),
            ));
        }
        let flags = u8::from_str_radix(parts[3], 16)
            .map_err(|_| MemoryError::InvalidInput("invalid traceparent flags".to_owned()))?;
        Ok(Self {
            trace_id: parts[1].to_ascii_lowercase(),
            span_id: parts[2].to_ascii_lowercase(),
            sampled: (flags & 0x01) == 1,
        })
    }

    /// Formats this context as a canonical W3C `traceparent` header string.
    #[must_use]
    pub fn to_traceparent(&self) -> String {
        let flags = if self.sampled { "01" } else { "00" };
        format!("00-{}-{}-{flags}", self.trace_id, self.span_id)
    }
}

/// Single OpenTelemetry span record serialized into OTLP/HTTP JSON (`v1/traces`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetrySpan {
    /// 32-hex trace ID.
    pub trace_id: String,
    /// 16-hex span ID.
    pub span_id: String,
    /// Optional parent 16-hex span ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    /// Operation name (e.g. `"memory.recall"`, `"model.rerank"`, `"job.document_parse"`).
    pub name: String,
    /// Start timestamp in Unix nanoseconds.
    pub start_time_unix_nano: u64,
    /// End timestamp in Unix nanoseconds.
    pub end_time_unix_nano: u64,
    /// Flat string attributes (Langfuse/OTel semantic conventions).
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
}

/// OTLP/HTTP JSON exporter payload builder (Langfuse v3 / Jaeger / Datadog / Tempo compatible).
#[derive(Debug, Clone, Default)]
pub struct OtlpSpanBatch {
    service_name: String,
    environment: String,
    spans: Vec<TelemetrySpan>,
}

impl OtlpSpanBatch {
    /// Creates an empty batch tagged with `service_name` and `environment`.
    #[must_use]
    pub fn new(service_name: impl Into<String>, environment: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
            environment: environment.into(),
            spans: Vec::new(),
        }
    }

    /// Appends a completed span to the batch.
    pub fn push(&mut self, span: TelemetrySpan) {
        self.spans.push(span);
    }

    /// Number of queued spans.
    #[must_use]
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// Returns `true` if no spans are queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Serializes the batch into standard OTLP/HTTP JSON (`resourceSpans`) ready for
    /// `POST /api/public/otel/v1/traces` (Langfuse) or `POST /v1/traces` (`OTel` Collector).
    #[must_use]
    pub fn to_otlp_json(&self) -> serde_json::Value {
        let spans_json: Vec<serde_json::Value> = self
            .spans
            .iter()
            .map(|s| {
                let attrs: Vec<serde_json::Value> = s
                    .attributes
                    .iter()
                    .map(|(k, v)| {
                        serde_json::json!({
                            "key": k,
                            "value": { "stringValue": v }
                        })
                    })
                    .collect();
                serde_json::json!({
                    "traceId": s.trace_id,
                    "spanId": s.span_id,
                    "parentSpanId": s.parent_span_id.as_deref().unwrap_or(""),
                    "name": s.name,
                    "startTimeUnixNano": s.start_time_unix_nano.to_string(),
                    "endTimeUnixNano": s.end_time_unix_nano.to_string(),
                    "attributes": attrs,
                })
            })
            .collect();

        serde_json::json!({
            "resourceSpans": [{
                "resource": {
                    "attributes": [
                        { "key": "service.name", "value": { "stringValue": self.service_name } },
                        { "key": "deployment.environment", "value": { "stringValue": self.environment } }
                    ]
                },
                "scopeSpans": [{
                    "scope": { "name": "opensecond-memory-telemetry" },
                    "spans": spans_json
                }]
            }]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prometheus_exposition_renders_counters_histogram_and_gauges() {
        let reg = MetricsRegistry::new();
        reg.observe_recall(8);
        reg.observe_recall(42);
        reg.inc_remember();
        reg.inc_forget();
        reg.add_model_usage(1200, 450);
        reg.set_runtime_gauges(3, 1);

        let text = reg.render_prometheus();
        assert!(text.contains("opensecond_memory_recalls_total 2"));
        assert!(text.contains("opensecond_memory_recall_latency_ms_bucket{le=\"10\"} 1"));
        assert!(text.contains("opensecond_memory_recall_latency_ms_bucket{le=\"50\"} 2"));
        assert!(text.contains("opensecond_memory_durable_jobs_pending 3"));
        assert!(text.contains("opensecond_memory_model_circuits_open 1"));
    }

    #[test]
    fn traceparent_and_otlp_batch_serialize_cleanly() {
        let raw = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let ctx = TraceContext::parse_traceparent(raw).unwrap();
        assert!(ctx.sampled);
        assert_eq!(ctx.to_traceparent(), raw);

        let mut batch = OtlpSpanBatch::new("opensecond-memory", "prod");
        batch.push(TelemetrySpan {
            trace_id: ctx.trace_id,
            span_id: ctx.span_id,
            parent_span_id: None,
            name: "memory.recall".to_owned(),
            start_time_unix_nano: 1_000,
            end_time_unix_nano: 2_500,
            attributes: BTreeMap::from([("space".to_owned(), "engineering".to_owned())]),
        });
        let otlp = batch.to_otlp_json();
        assert_eq!(
            otlp["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["name"],
            "memory.recall"
        );
    }
}
