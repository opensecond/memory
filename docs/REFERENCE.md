[← Back to the start](../README.md)

# Every command, tool and setting

<details>
<summary><b>Spaces: who sees what</b></summary>

<br>

A Space is a room of its own, such as `personal`, `work` or `proj:harbor`. `--space` is the lock on the door: the server refuses every other room, whatever the client asks for.

```bash
# This agent sees work and one project, and nothing else
opensecond-memory mcp --space work --space proj:harbor

# This one may look around in work, but never change anything
opensecond-memory mcp --space work --readonly

# No lock: it searches everywhere, and writes here unless it names another Space
opensecond-memory mcp --read-spaces '*' --write-space proj:harbor
```

</details>

<details>
<summary><b>One server for everything, over HTTP</b></summary>

<br>

```bash
export OPENSECOND_MEMORY_TOKEN=$(openssl rand -hex 32)   # optional
opensecond-memory serve --space personal                 # keep this one running

opensecond-memory setup t3code --http http://127.0.0.1:8742/mcp   # in a second terminal
```

If you set a token, put it in the entry's `Authorization` header.

| Endpoint | What it does |
| --- | --- |
| `GET /` | Memory Studio. Its JSON API under `/api/*` follows the same `--token`, `--space` and `--readonly` rules |
| `POST /mcp` | Streamable HTTP, single messages or batches. Returns an `Mcp-Session-Id` |
| `DELETE /mcp` | Ends a session |
| `GET /health` | Version and policy, without a token |
| `GET /api/models/health` | Which local models are up, and how to start the others |

</details>

<a name="mcp-tools"></a>
<details>
<summary><b>MCP tools and resources</b></summary>

<br>

| Tool | What it does | Writes |
| --- | --- | :---: |
| `memory_recall` | Finds memories by words, meaning, and links. `space: "*"` searches every Space it may read | strengthens what it finds |
| `memory_remember` | Stores a claim and revises what is believed about that subject and attribute | ✓ |
| `memory_profile` | A short Markdown page about a Space, within a token budget: facts, rules, open conflicts, fading memories | |
| `memory_forget` | Takes a memory back, with a reason, and clears it from the index, vectors, links, and cards | ✓ |
| `memory_lesson` | Rules learned from corrections: `list`, `log`, `promote`, `drop` | ✓ |
| `memory_graph` | Concepts and links: `inspect`, `link`, `unlink`, `upsert` | ✓ |
| `memory_ingest` | Distills a conversation or a note into single facts. `dry_run` shows them first | ✓ |
| `memory_consolidate` | Folds a Space's facts into living cards | ✓ |
| `memory_spaces` | The Spaces it may see, with counts | |
| `memory_modules` | The stages of a recall, and which are off, in shadow, or active | |

Two resources: `memory://profile/{space}` and `memory://lessons/{space}`.

</details>

<details>
<summary><b>Command line</b></summary>

<br>

```bash
# Remember and recall
opensecond-memory remember "uses Rust 2024" --subject repo --attribute edition --pinned
opensecond-memory recall "Rust edition" --limit 5
opensecond-memory --read-spaces '*' recall "deployment gateway" --active-space proj:alpha
opensecond-memory profile --max-tokens 1200
opensecond-memory spaces

# Links and lessons
opensecond-memory graph inspect --hops 2
opensecond-memory graph link <from-id> <to-id> --kind requires --weight 1.4
opensecond-memory lessons log "Always run cargo fmt before committing"
opensecond-memory lessons promote 1

# Bring things in, and fold them together
opensecond-memory import ./docs/memory/ --space engineering --dry-run
opensecond-memory ingest "Decided to use Rust edition 2024 across all services."
opensecond-memory consolidate --all-spaces --dry-run

# Look inside
opensecond-memory stats --history
opensecond-memory stats --conflicts
opensecond-memory stats --manifest
opensecond-memory stats --review <item-id> --outcome good

# Switch the memory off in every app, and on again
opensecond-memory off
opensecond-memory on
```

While it's off, every app that asks is told so, and hooks stay silent. The UI still opens, so you can look, correct and delete. In a chat that was already open, tell your AI when the memory is on again.

Every command takes `--help`.

</details>

<details>
<summary><b>Environment variables</b></summary>

<br>

Each one has a flag of the same meaning, and the flag wins.

| Variable | Default | What it sets |
| --- | --- | --- |
| `OPENSECOND_MEMORY_DB` | `~/.opensecond-memory/memory.db` | The database file |
| `OPENSECOND_MEMORY_SPACES` | all | Spaces it may use, separated by commas |
| `OPENSECOND_MEMORY_READ_SPACES` | | Spaces searched by default. `*` means all it may use |
| `OPENSECOND_MEMORY_WRITE_SPACE` | the first Space, or `personal` | Where new memories go when the call names no Space |
| `OPENSECOND_MEMORY_READONLY` | `false` | Refuses every change |
| `OPENSECOND_MEMORY_PIPELINE` | `default`, or `sota` with a reranker or the 4B model | How much of the pipeline runs |
| `OPENSECOND_MEMORY_LISTEN` | `127.0.0.1:8742` | Address of `serve` and `ui` |
| `OPENSECOND_MEMORY_TOKEN` | | Bearer token for `/mcp` and `/api/*` |
| `OPENSECOND_MEMORY_ALLOW_ORIGINS` | | More browser origins to let in |
| `OPENSECOND_MEMORY_ALLOW_HOSTS` | | More host names to answer to |
| `OPENSECOND_MEMORY_EMBED_URL`, `_EMBED_MODEL`, `_EMBED_API_KEY` | model `nomic-embed-text` | The embedding server |
| `OPENSECOND_MEMORY_RERANK_URL`, `_RERANK_MODEL`, `_RERANK_API_KEY` | | The reranker |
| `OPENSECOND_MEMORY_MODEL_URL`, `_MODEL_NAME`, `_MODEL_API_KEY` | model `opensecond-memory-4b-v1` | The 4B model |
| `OPENSECOND_MEMORY_EXTRACT_URL`, `_EXTRACT_MODEL`, `_EXTRACT_API_KEY` | model `qwen2.5-3b-instruct` | A model that distills facts for `ingest` |

The installer reads `OPENSECOND_MEMORY_VERSION`, `OPENSECOND_MEMORY_INSTALL_DIR` and `OPENSECOND_MEMORY_MODELS_DIR`.

</details>

<details>
<summary><b>The entries, ready to copy</b></summary>

<br>

**Cursor, T3 Code, Antigravity**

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

**Claude Code** (`.mcp.json` in a project, or `~/.claude.json`)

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

**Codex**

```toml
[mcp_servers.opensecond_memory]
command = "opensecond-memory"
args = ["mcp", "--space", "personal"]
```

**Zed**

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

</details>

## If your AI doesn't use it by itself

Every app gets a short introduction when it connects: what this memory is, when to look something up, and when to save. Not every AI follows it. If yours doesn't, put this in your `CLAUDE.md` or `AGENTS.md`:

```md
## Memory

- Before you guess about a person, a project, or a past decision, call `memory_recall`.
- When I decide, prefer, or correct something, call `memory_remember` with a `subject`, an
  `attribute`, and `authority: "owner"`. A later change then replaces it.
- Mark what you worked out yourself with `authority: "assistant"`. A guess can't replace
  my word.
- When I correct how you work, log it with `memory_lesson`.
- Never store passwords, keys, or tokens.
```

<details>
<summary><b>Claude Code hooks: recall without being asked</b></summary>

<br>

```bash
opensecond-memory setup claude --space personal --hooks
```

This prints two parts. The `hooks` go in `~/.claude/settings.json`, the server in `~/.claude.json`. From then on, every session starts with a short profile of what matters, and every prompt brings along the memories that fit it.

</details>
