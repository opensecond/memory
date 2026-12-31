# OpenSecond Memory Enterprise Guide

OpenSecond Memory scales smoothly from a **single static Rust binary** (Lite/Edge, zero Redis, zero Node) to a **multi-tenant Enterprise Knowledge & Cognitive Memory platform** backed by PostgreSQL 17 + `pgvector`, object storage (`Local` / `S3` / `MinIO` / `R2` / `GCS` / `OSS` / `COS`), optional external vector/graph indexes (`Qdrant`, `OpenSearch`, `Neo4j`), and optional heavy OCR/LibreOffice sidecar (`sidecars/docreader/`).

## Microkernel Workspace Architecture

- **`crates/memory-sdk`**: Zero-I/O domain types (`Principal`, `ClassificationTier`, `SourceLocator`, `DocumentRecord`, `DocumentChunk`, `DeploymentCapabilities`), storage & plugin traits.
- **`crates/memory-kernel`**: Zero-I/O, zero-plugin cognitive engine (AGM belief revision, FSRS-5, spreading activation, Space isolation). Always verified with 0 plugins via `tests/plugin_deletion.rs`.
- **Enterprise Foundation Crates (`crates/memory-*`)**:
  - `memory-security`: Exhaustive IPv4/IPv6/CGNAT/NAT64/metadata SSRF guard, DNS-pinned HTTP client, AAD-bound `opensecond-vault` encryption, sliding-window rate limiter & upload quotas.
  - `memory-auth`: Zanzibar ReBAC (`opensecond-rebac`), scoped API keys (`opensecond-capability`), external-user HS256 JWT, OIDC PKCE SSO, DIFC `TrustLattice` DLP (`opensecond-route`), fail-closed route policy manifest, and Ed25519-signed audit/unlearning receipts.
  - `memory-jobs`: Zero-Redis durable 5-pool job engine (`ingest`, `multimodal`, `enrichment`, `wiki`, `maintenance`) built on `opensecond-durable` with HMAC-signed envelopes, fencing tokens, checkpoints, and DLQ.
  - `memory-models`: Multi-provider BYOM catalog (`opensecond-model-gateway`) with 3-layer OCC hot-reload (20-rev rollback), 12-dimension FinOps budgets, failover circuit breakers, and background concurrency limiter.
  - `memory-telemetry`: Native Prometheus `GET /metrics` (`0.0.4`) + W3C `traceparent` + OTLP span batches (Langfuse v3 / Jaeger / Datadog / Tempo).
  - `memory-mcp`: Multi-endpoint scoped MCP server registry (`/mcp/:endpoint_id`) with Space allowlists, tool-group masks, token rotation, and client snippets.
- **Swappable Stores (`stores/*`)**: `sqlite` (Lite), `postgres` (Full Enterprise parity), `blobs`, plus optional `vector-qdrant`, `vector-opensearch`, and `graph-neo4j`.
- **Plug-and-Play Plugins (`plugins/*`)**: `lexical`, `vector`, `graph`, `rerank`, `model-4b`, `doc-ingest` (`ArchiveGuard` + pure-Rust parsers + Adaptive 3-tier/Parent-Child chunker + OCC chunk revisions), `multimodal` (`DecideOCR` + VLM + ASR), `faq-qa` (exact-match + negative-question filtering + batch CSV import/export), `wiki` (Map-Reduce, Hub Mode, backlinks, AGM conflict lint, rollback), `data-tables` (typed JSON DSL, zero raw SQL), `connector-bridge`, `privacy-redact`, `personalization`, `web-search`, `rag-chat` (MMR + verbatim citations + SSE + OpenAI `/v1/chat/completions`), `agentic-rag`, `eval-runner`, and `im-bridge`.

## Deployment Profiles

```bash
# Lite (single binary / Docker Lite)
docker compose -f deploy/docker/docker-compose.yml --profile lite up -d

# Enterprise (Postgres 17 + pgvector + MinIO, zero Redis!)
docker compose -f deploy/docker/docker-compose.yml --profile enterprise up -d

# Full (+ DocReader OCR/LibreOffice sidecar + Qdrant)
docker compose -f deploy/docker/docker-compose.yml --profile full up -d
```

Kubernetes Helm chart lives in `deploy/helm/opensecond-memory/` (`helm lint deploy/helm/opensecond-memory`).

## API & SDKs

- **OpenAPI 3.1.0 Spec:** `docs/openapi.json` (verified by `tests/openapi_contract.rs`)
- **TypeScript / React / Web Components / Launcher:** `@opensecond/memory-client`, `@opensecond/memory-ui`, `@opensecond/memory-ui/launcher`, `@opensecond/memory-admin`
- **Python SDK:** `sdks/python/`
- **Go SDK:** `sdks/go/`
