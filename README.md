# opensecond-memory

[![CI](https://github.com/opensecond/memory/actions/workflows/ci.yml/badge.svg)](https://github.com/opensecond/memory/actions/workflows/ci.yml)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)

Standalone local-first AI agent memory and MCP server (stdio + Streamable HTTP) and CLI, built directly on top of [`opensecond/cognition`](https://github.com/opensecond/cognition) and local SQLite (WAL + FTS5).

Drop it into **T3 Code**, **Claude Code**, **Cursor**, **Antigravity**, **Zed**, or **Codex** in 30 seconds — no external database, cloud account, or full OpenSecond server required.

---

## Install with Your AI Agent (Copy & Paste)

Paste this prompt into **Claude Code**, **Cursor**, **T3 Code**, **Antigravity**, **Codex**, **OpenCode**, **Windsurf**, **Zed**, **Cline**, or any other MCP-capable AI coding agent:

```text
Install and configure the `opensecond-memory` MCP server for me in this AI client:

1. Detect my OS and install the prebuilt `opensecond-memory` binary:
   - macOS / Linux: run `curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh` (or `brew install opensecond/tap/opensecond-memory` if Homebrew is preferred).
   - Windows (PowerShell): run `irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex`.
2. Verify the binary is runnable with `opensecond-memory --version`. If `opensecond-memory` is not on `PATH` yet in this shell, locate the installed binary (`~/.local/bin/opensecond-memory` on macOS/Linux or `%LOCALAPPDATA%\opensecond-memory\bin\opensecond-memory.exe` on Windows) and use that absolute path for all remaining steps and the MCP config.
3. Detect which AI client/harness you are running inside, back up its existing MCP config file if present (e.g., `<config>.bak`), and merge the `opensecond-memory` stdio MCP entry (`mcp --space personal`) without overwriting any existing MCP servers (creating the config file if it does not exist yet):
   - For built-in clients (`claude`, `cursor`, `t3code`, `agy`, `zed`, `codex`), run `opensecond-memory setup <client> --space personal` (add `--binary "<abs-path>"` if not on `PATH`) to get the exact entry format and target config path, then merge only the `opensecond-memory` server into that config.
   - For any other MCP client (such as OpenCode, Windsurf, or Cline), add a standard stdio MCP server entry running `opensecond-memory` (or its absolute path) with args `["mcp", "--space", "personal"]` in that client's JSON or TOML config format.
4. Verify the local store and MCP server work cleanly: run `opensecond-memory stats --space personal` (using the resolved binary path) and confirm `opensecond-memory mcp --space personal` responds cleanly to a JSON-RPC `initialize` request over stdio.
5. Report back: the installed version and binary path, which config file you updated, the backup file you created (if any), and whether I need to restart or reload the client to pick up the new MCP tools.
```

---

## OpenSecond Memory Studio

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/studio-dark.webp">
  <img src="docs/studio-light.webp" alt="The Studio's home page: a box to ask a question above a map. Every Space is an island in its own colour, every memory a point on it, and linked memories are joined by lines.">
</picture>

A page for the person whose memory it is, served by the same binary. It needs no Node, CDN, or account, and works on a phone too. The picture shows example data.

```bash
opensecond-memory --pipeline sota --read-spaces '*' ui
```

- **Ask** in your own words. Every answer shows the passage that fits and why it came up: words, meaning, or links.
- **Look around the map.** Solid lines are saved links, faint ones join memories that are close in meaning. Drag one memory onto another to link them, and watch a memory's moon wane when nobody uses it.
- **Answer a question now and then:** two apps said different things, a rule is on trial, or a memory is fading.
- **Write, edit, pin, or forget.** New wording keeps the old versions, and forgetting comes with an undo.
- **Settings** hold the rest: one snippet to connect each app, the pipeline's stages (`Off`, `Shadow`, `Active`), and the history of every change.

---

## Architecture

```mermaid
flowchart LR
    Clients["Clients<br/>T3 Code, Claude Code, Cursor,<br/>Antigravity, Zed, Codex"]
    MCP["Dual MCP Transports<br/>stdio (mcp) · HTTP (serve /mcp, /health)"]
    Policy["AccessPolicy<br/>opensecond-scope<br/>Space allowlist & readonly"]
    Ground["opensecond-ground<br/>entity & predicate grounding"]
    Rev["opensecond-revision<br/>AGM belief revision & conflicts"]
    Mnem["opensecond-mnemonic<br/>ConceptGraph & FSRS-5 DSR"]
    DB[("SQLite WAL + FTS5<br/>~/.opensecond-memory/memory.db")]
    Embed["Optional Local Embeddings<br/>--embed-url (OpenAI / Ollama)"]

    Clients --> MCP --> Policy
    Policy --> Ground
    Policy --> Rev
    Policy --> Mnem
    Ground --> DB
    Rev --> DB
    Mnem --> DB
    Embed -. optional fusion .-> DB
```

```text
Clients (T3 Code / Claude Code / Cursor / Antigravity / Zed / Codex)
        │
        ▼  JSON-RPC 2.0 (stdio `mcp` or Streamable HTTP `serve /mcp`)
AccessPolicy (opensecond-scope: strict Space isolation + --readonly gate)
        │
        ├── opensecond-ground   (entity/predicate grounding & provenance)
        ├── opensecond-revision (AGM belief revision, entrenchment, conflicts)
        ├── opensecond-mnemonic (ConceptGraph spreading activation & FSRS-5)
        └── Lessons / Corrections (trial -> standing -> dropped rules)
        │
        ▼
Local SQLite (WAL + FTS5 BM25)  <--- optional --->  Local HTTP Embedder
~/.opensecond-memory/memory.db                      (--embed-url)
```

All core grounding, belief-revision, concept-graph, FSRS-5, and Scope-isolation algorithms come directly from [`opensecond/cognition`](https://github.com/opensecond/cognition) — zero duplicated math.

### Multi-Crate Microkernel Workspace (`MemoryPlugin`)

The Rust codebase is structured as a strict microkernel workspace with compile-time boundary guards (`tests/workspace_boundaries.rs` and `tests/plugin_deletion.rs`):

| Crate | Path | Responsibility |
| --- | --- | --- |
| `opensecond-memory-sdk` | `crates/memory-sdk/` | Zero-I/O canonical types, `MemoryStore`, `MemoryPlugin`, `RollupProvider`, and pipeline stage traits |
| `opensecond-memory-kernel` | `crates/memory-kernel/` | Pure zero-I/O `MemoryPipeline` orchestrator, `MemoryPluginRegistry`, `ModuleMode` (`Off` / `Shadow` / `Active`), and `on_forget` tombstone broadcasting |
| `opensecond-memory-sqlite` | `stores/sqlite/` | Local SQLite WAL + FTS5 storage backend |
| `opensecond-memory-postgres` | `stores/postgres/` | Multi-tenant PostgreSQL + `pgvector` storage adapter contract |
| `opensecond-memory-plugin-lexical` | `plugins/lexical/` | BM25 FTS5 lexical retriever plugin |
| `opensecond-memory-plugin-vector` | `plugins/vector/` | Dense cosine embedding retriever plugin |
| `opensecond-memory-plugin-graph` | `plugins/graph/` | Space-isolated concept graph & 2-hop bridge-entity plugin |
| `opensecond-memory-plugin-rerank` | `plugins/rerank/` | Stage-2 cross-encoder reranker & calibrated abstention plugin |
| `opensecond-memory-plugin-model-4b` | `plugins/model-4b/` | Local 4B cognitive model extraction, verification & consolidation plugin |
| `opensecond-memory` | `.` (root) | Backward-compatible facade, CLI, stdio/HTTP MCP server, and embedded Studio UI |

### Embeddable UI Component SDK (`@opensecond/memory-client` & `@opensecond/memory-ui`)

Embed either the complete `<MemoryStudio />` or individual composable widgets (`<MemoryAsk />`, `<MemoryMap />`, `<MemoryReader />`, `<MemoryList />`, `<MemoryComposer />`, `<MemoryEnginePanel />`) inside any **React 18/19**, **Preact**, **Vue**, **Svelte**, or plain **HTML** application with zero global CSS leakage (`@layer opensecond-memory` + `.osm-root` + `--osm-*` brand tokens) and pluggable `MemoryTransport`:

```tsx
import '@opensecond/memory-ui/styles.css';
import { MemoryAsk, MemoryMap, MemoryProvider, MemoryStudio } from '@opensecond/memory-ui/react';
```

See [`docs/EMBEDDING_UI.md`](docs/EMBEDDING_UI.md) for the full integration guide and [`examples/react-host/`](examples/react-host/) for a working Vite + React 19 + Tailwind CSS v4 host app.

---

## Why This vs Flat Markdown Memory?

| Capability | Flat Markdown (`MEMORY.md`) | `opensecond-memory` |
| --- | --- | --- |
| Outdated facts & contradictions | Accumulates stale lines; LLM guesses | AGM belief revision auto-supersedes stale facts and tracks open conflicts |
| Source provenance & authority | None or ad-hoc comments | Structured source/evidence + entrenchment (`owner > owner_confirmed > assistant > external`) |
| Multi-project / client isolation | Single file leaks context | Strict Space isolation enforced at server boundary (`--space`) |
| Associative recall | Substring / grep | Hybrid FTS5 BM25 + concept-graph spreading activation + optional local embeddings |
| Memory decay & reinforcement | Never forgets or prioritizes | FSRS-5 DSR retrievability decay, automatic recall reinforcement, manual boost/review |
| Corrections & standing rules | Mixed into prose | First-class lessons lifecycle (`trial` -> `standing` -> `dropped`) |
| Read-only agent access | File permission hacks | Built-in `--readonly` enforcement across MCP tools, resources, and recall |
| Client integration | Copy-paste prompts | Native stdio + Streamable HTTP MCP server & `setup <client>` generators |

---

## 30-Second Quickstart

### 1. Install (No Rust/Cargo Needed)

**macOS / Linux (one-line installer):**

```bash
curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
```

Optional overrides: `OPENSECOND_MEMORY_VERSION=0.1.0` and `OPENSECOND_MEMORY_INSTALL_DIR=/usr/local/bin`.

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex
```

**Homebrew (macOS & Linux):**

```bash
brew install opensecond/tap/opensecond-memory
```

**Zero-install with `npx` (Node >= 18):**

```bash
npx -y @opensecond/memory mcp --space personal
```

Generate a zero-install client snippet with `opensecond-memory setup t3code --npx --space personal`.

### 2. Generate Your Client Config

Run `opensecond-memory setup <client>` (supports `--npx`, `--space`, `--readonly`, `--db`, `--embed-url`, `--http`):

```bash
opensecond-memory setup t3code --space personal
opensecond-memory setup t3code --npx --space personal
opensecond-memory setup claude --space personal
opensecond-memory setup cursor --space personal
opensecond-memory setup agy --space personal
opensecond-memory setup zed --space personal
opensecond-memory setup codex --space personal
```

---

## Client Setup Snippets

### T3 Code (`~/.t3/userdata/settings.json`)

```json
{
  "mcpServers": {
    "opensecond-memory": {
      "command": "opensecond-memory",
      "args": ["mcp", "--space", "personal"]
    }
  }
}
```

### Claude Code (`.mcp.json` or `~/.claude.json`)

```json
{
  "mcpServers": {
    "opensecond-memory": {
      "type": "stdio",
      "command": "opensecond-memory",
      "args": ["mcp", "--space", "personal"]
    }
  }
}
```

Or via CLI:

```bash
claude mcp add opensecond-memory -- opensecond-memory mcp --space personal
```

### Cursor (`.cursor/mcp.json` or `~/.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "opensecond-memory": {
      "command": "opensecond-memory",
      "args": ["mcp", "--space", "personal"]
    }
  }
}
```

### Antigravity (`~/.gemini/antigravity/mcp_config.json`)

```json
{
  "mcpServers": {
    "opensecond-memory": {
      "command": "opensecond-memory",
      "args": ["mcp", "--space", "personal"]
    }
  }
}
```

### Zed (`~/.config/zed/settings.json`)

```json
{
  "context_servers": {
    "opensecond-memory": {
      "command": {
        "path": "opensecond-memory",
        "args": ["mcp", "--space", "personal"]
      }
    }
  }
}
```

### Codex (`~/.codex/config.toml`)

```toml
[mcp_servers.opensecond_memory]
command = "opensecond-memory"
args = ["mcp", "--space", "personal"]
```

### Streamable HTTP Server Mode

Run a shared local daemon with optional Bearer token authentication:

```bash
opensecond-memory serve \
  --listen 127.0.0.1:8742 \
  --token "$OPENSECOND_MEMORY_TOKEN" \
  --space personal
```

Endpoints:
- `GET /` — [OpenSecond Memory Studio](#opensecond-memory-studio), embedded in the binary. Its JSON API under `/api/*` follows the same `--token`, `--space`, and `--readonly` rules as `/mcp`.
- `POST /mcp` — JSON-RPC 2.0 Streamable HTTP endpoint (supports single messages & batch arrays; emits `Mcp-Session-Id`).
- `GET /health` — Unauthenticated liveness & policy snapshot (`status`, `service`, `version`, `readonly`, `allowed_spaces`).
- `DELETE /mcp` — Ends a client session (`204 No Content`).

Generate an HTTP client snippet with:

```bash
opensecond-memory setup t3code --http http://127.0.0.1:8742/mcp
```

---

## MCP Tools & Resources

### Tools (9)

| Tool | Description | Mutates? |
| --- | --- | --- |
| `memory_profile` | Synthesize a token-budgeted Markdown profile (active facts, lessons, conflicts, decaying memories). | No |
| `memory_remember` | Store a fact with grounding, AGM belief revision, auto-supersession, optional graph links, and FSRS-5 initialization. | Yes |
| `memory_recall` | Hybrid cognitive retrieval (FTS5 BM25 + Okapi BM25 + 2-hop bridge-entity & concept-graph spreading + optional embeddings + optional Stage-2 cross-encoder reranking + calibrated abstention + FSRS-5). Supports cross-project multi-Space recall (`space: "*"` or `spaces: [...]`) with optional `active_space` soft boost. | Yes (when reinforcing) |
| `memory_forget` | Retract a fact with an auditable tombstone entry in revision history and purge active index/graph/retention rows. | Yes |
| `memory_graph` | Actions: `inspect`, `link`, `unlink`, `upsert` on Space-partitioned concepts and weighted edges (`requires`, `solves`, `contrasts_with`, `part_of`, `extends`). | `link`/`unlink`/`upsert` |
| `memory_lesson` | Actions: `list`, `log`, `promote`, `drop` for trial and standing correction rules. | `log`/`promote`/`drop` |
| `memory_spaces` | List Spaces permitted by the policy with fact, concept, lesson, conflict, due-review counts, and active pipeline capabilities. | No |
| `memory_ingest` | Distill raw session text/notes into atomic facts & implicit traits (optional HTTP extractor or deterministic fallback), guarded by the semantic write-gate (`ADD \| NOOP \| UPDATE \| SUPERSEDE`). | Yes (unless `dry_run`) |
| `memory_modules` | Inspect the active plug-and-play `MemoryPipeline` manifest (ingest stages, primary/expansion retrievers, fusion, reranker, abstention gate, `Off \| Shadow \| Active` modes). | No |

### Resources (2 templates)

- `memory://profile/{space}` — Token-budgeted Markdown profile for `{space}`
- `memory://lessons/{space}` — Active standing and trial lessons for `{space}`

Server boundary flags (`--space` allowlist and `--readonly`) are enforced unconditionally on every tool call and resource read — clients cannot escape their allowed Space(s) via tool arguments.

---

## CLI Reference

```bash
opensecond-memory remember "uses Rust edition 2024" --title "Toolchain" --subject repo --attribute edition --pinned
opensecond-memory recall "Rust edition" --limit 5
opensecond-memory profile --max-tokens 1200
opensecond-memory spaces
opensecond-memory graph inspect --hops 2
opensecond-memory graph link <from-id> <to-id> --kind requires --weight 1.4
opensecond-memory lessons log "Always run cargo fmt before committing"
opensecond-memory lessons promote 1
opensecond-memory lessons drop 1
opensecond-memory stats --history
opensecond-memory stats --conflicts
opensecond-memory stats --manifest
opensecond-memory stats --review <item-id> --outcome boost
opensecond-memory ingest "Decided to use Rust edition 2024 across all services."
opensecond-memory import ./docs/memory/ --space engineering
opensecond-memory --pipeline sota --read-spaces '*' recall "deployment gateway" --active-space proj:alpha
opensecond-memory --pipeline sota --read-spaces '*' hook user-prompt --query "what port is the gateway on?" --format claude
opensecond-memory setup claude --pipeline sota --read-spaces '*' --write-space personal --hooks
```

---

## Environment Variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `OPENSECOND_MEMORY_DB` | `~/.opensecond-memory/memory.db` | SQLite database file path |
| `OPENSECOND_MEMORY_SPACES` | *(unrestricted)* | Comma-separated Space allowlist |
| `OPENSECOND_MEMORY_READ_SPACES` | *(none)* | Comma-separated cross-project Spaces searched by default (`*` = all permitted Spaces) |
| `OPENSECOND_MEMORY_WRITE_SPACE` | *(first Space / `personal`)* | Default Space for writes when omitted |
| `OPENSECOND_MEMORY_READONLY` | `false` | Refuse mutations and skip recall reinforcement |
| `OPENSECOND_MEMORY_PIPELINE` | `default` (`sota` with reranker) | Pipeline preset (`default` or `sota`) |
| `OPENSECOND_MEMORY_LISTEN` | `127.0.0.1:8742` | Bind address for `serve` |
| `OPENSECOND_MEMORY_TOKEN` | *(none)* | Bearer auth token required on `/mcp` |
| `OPENSECOND_MEMORY_EMBED_URL` | *(none)* | Optional local HTTP embedding endpoint (OpenAI-compatible or Ollama) |
| `OPENSECOND_MEMORY_EMBED_MODEL` | `nomic-embed-text` | Embedding model identifier |
| `OPENSECOND_MEMORY_EMBED_API_KEY` | *(none)* | Optional Bearer key for the embedding endpoint |
| `OPENSECOND_MEMORY_RERANK_URL` | *(none)* | Optional Stage-2 HTTP cross-encoder reranker endpoint (`/v1/rerank`) |
| `OPENSECOND_MEMORY_RERANK_MODEL` | *(none)* | Optional reranker model identifier |
| `OPENSECOND_MEMORY_RERANK_API_KEY` | *(none)* | Optional Bearer key for the reranker endpoint |
| `OPENSECOND_MEMORY_EXTRACT_URL` | *(none)* | Optional write-time HTTP fact extractor endpoint (`/v1/chat/completions`) |
| `OPENSECOND_MEMORY_EXTRACT_MODEL` | `qwen2.5-3b-instruct` | Fact extractor model identifier |
| `OPENSECOND_MEMORY_EXTRACT_API_KEY` | *(none)* | Optional Bearer key for the fact extractor endpoint |

Works 100% offline with zero external services when `OPENSECOND_MEMORY_EMBED_URL` is unset.

---

## Build from Source (Cargo Fallback)

If you prefer compiling from source instead of using a prebuilt binary:

```bash
cargo install --git https://github.com/opensecond/memory
```

Or from a local checkout:

```bash
git clone https://github.com/opensecond/memory
cd memory
cargo build --release --locked
install -m 755 target/release/opensecond-memory ~/.local/bin/opensecond-memory
```

---

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked
cargo test --all-features --locked
```

---

## License

Dual-licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.
