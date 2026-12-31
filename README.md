<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/hero-dark.svg">
    <img src="docs/readme/hero-light.svg" width="1000" alt="OpenSecond Memory. Memory that changes its mind.">
  </picture>
</p>

<p align="center">
  Long-term memory for AI agents. It revises what it believes when the facts change, keeps your word above its own guesses, and lets what nobody uses fade.<br>
  <b>One Rust binary, one file on your disk, any MCP client.</b>
</p>

<p align="center">
  <a href="#quickstart"><b>Quickstart</b></a> &nbsp;·&nbsp;
  <a href="#results"><b>Results</b></a> &nbsp;·&nbsp;
  <a href="#local-models"><b>4B local model</b></a> &nbsp;·&nbsp;
  <a href="#memory-studio"><b>Studio</b></a> &nbsp;·&nbsp;
  <a href="#ui-kit"><b>UI kit</b></a> &nbsp;·&nbsp;
  <a href="#architecture"><b>Architecture</b></a>
</p>

<p align="center">
  <a href="https://github.com/opensecond/memory/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/opensecond/memory/ci.yml?branch=main&style=flat-square&label=CI&labelColor=3a342c"></a>
  <a href="#license"><img alt="License: MIT or Apache-2.0" src="https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-6b6257?style=flat-square&labelColor=3a342c"></a>
  <a href="Cargo.toml"><img alt="Rust 1.85 or newer" src="https://img.shields.io/badge/rust-1.85%2B-6b6257?style=flat-square&labelColor=3a342c"></a>
  <a href="#mcp-tools"><img alt="MCP over stdio and HTTP" src="https://img.shields.io/badge/MCP-stdio%20%2B%20HTTP-6b6257?style=flat-square&labelColor=3a342c"></a>
  <a href="#ui-kit"><img alt="UI kit for React, Preact and web components" src="https://img.shields.io/badge/UI%20kit-React%20%2B%20web%20components-6b6257?style=flat-square&labelColor=3a342c"></a>
  <a href="https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF"><img alt="opensecond-memory-4b-v1 on Hugging Face" src="https://img.shields.io/badge/%F0%9F%A4%97%20model-4B%20GGUF-6b6257?style=flat-square&labelColor=3a342c"></a>
</p>

<p align="center">
  <picture>
    <!-- "scheme:dark" without a space is on purpose. With the space, GitHub drops the rest of the condition for readers who fixed their theme. -->
    <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme:dark)" srcset="docs/readme/studio-still-dark.webp">
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/readme/studio-still-light.webp">
    <source media="(prefers-color-scheme: dark)" srcset="docs/studio-dark.webp">
    <img src="docs/studio-light.webp" width="870" alt="Memory Studio. A question box sits above a map where every Space is an island in its own color and every memory a point on it. Someone asks: same booking on two phones? The map flies to the two memories that answer.">
  </picture>
  <br>
  <sub>Memory Studio, inside the same binary. The memories in it are made up.</sub>
</p>

## Quickstart

On macOS or Linux, with Claude Code:

```bash
curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
claude mcp add --scope user opensecond-memory -- opensecond-memory mcp --space personal
opensecond-memory ui
```

That installs it, connects it to Claude Code in every project, and opens the Studio. If the installer mentions your `PATH`, do what it says before the second line. Other apps take [one command too](#connect-your-app), and [five rules in your `CLAUDE.md`](#teach-your-agent-when-to-use-it) turn it into a habit.

**Or let your agent do it.** Paste this into Claude Code, Cursor, Codex, T3 Code, Zed, Antigravity, or any other agent that speaks MCP:

```text
Install opensecond-memory and connect it to the app you are running in.

1. Install the binary, then check it with `opensecond-memory --version`.
   macOS and Linux:
   curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh | sh
   Windows (PowerShell):
   irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex
   Not on PATH? Use the full path from here on: ~/.local/bin/opensecond-memory, or
   %LOCALAPPDATA%\opensecond-memory\bin\opensecond-memory.exe on Windows.

2. Get the config entry: opensecond-memory setup <client> --space personal
   <client> is claude, cursor, codex, t3code, zed or agy (Antigravity). This only prints
   the entry and the file it belongs in. Add --binary <full path> if you need it.
   In any other app, add a stdio MCP server: opensecond-memory mcp --space personal

3. Back up that config file, then merge in this one server. Leave everything else alone.

4. Prove that it works: start the server, send `initialize`, store a test fact with
   memory_remember, find it with memory_recall, then remove it with memory_forget.

5. Tell me the version, the file you changed, where the backup is, and whether I need to
   restart you. Then ask if I also want search by meaning, which runs on my own machine:
   https://github.com/opensecond/memory#local-models
```

<details>
<summary><b>Windows, Homebrew, Cargo, updates</b></summary>

<br>

```powershell
irm https://raw.githubusercontent.com/opensecond/memory/main/install.ps1 | iex
```

```bash
brew install opensecond/tap/opensecond-memory
```

```bash
cargo install --git https://github.com/opensecond/memory
```

The installer also keeps itself current:

```bash
installer=https://raw.githubusercontent.com/opensecond/memory/main/install.sh
curl -fsSL $installer | sh -s -- --check-update   # is there a newer one?
curl -fsSL $installer | sh -s -- --update         # fetch it
```

```powershell
$installer = 'https://raw.githubusercontent.com/opensecond/memory/main/install.ps1'
$install = [scriptblock]::Create((irm $installer))
& $install -CheckUpdate
& $install -Update
```

`--version 0.2.1` and `--install-dir /usr/local/bin` pin a release and choose a folder.

</details>

## Why not a Markdown file, or a vector store?

Left alone, both only ever add. On Monday you say billing runs on SQLite, on Thursday it moves to Postgres, and now they hold both. The next session gets whichever line it happens to match. And a guess the assistant wrote down last week looks just like something you said.

OpenSecond Memory keeps one belief per subject and attribute, and weighs every new claim against it:

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="docs/readme/belief-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="docs/readme/belief-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/belief-dark.svg">
    <img src="docs/readme/belief-light.svg" width="1000" alt="One question over a week. Monday you say billing runs on SQLite, and it is believed. Thursday you say Postgres 17, which replaces SQLite and moves it to the history. Friday the assistant guesses MySQL, and the guess is kept out because it cannot overrule you. Asked today, the only answer is Postgres 17.">
  </picture>
</p>

<details>
<summary><b>Run that week yourself</b></summary>

<br>

```bash
export OPENSECOND_MEMORY_DB=$(mktemp -d)/try.db   # a memory to throw away

opensecond-memory remember "Billing runs on SQLite" \
  --subject billing --attribute database
# [expanded]
opensecond-memory remember "Billing runs on Postgres 17" \
  --subject billing --attribute database
# [superseded]
opensecond-memory remember "Billing runs on MySQL" \
  --subject billing --attribute database --authority assistant
# [rejected_by_entrenchment]

opensecond-memory recall "what database does billing use?"
# Billing runs on Postgres 17
opensecond-memory stats --history
# every step above, and the reason for it

unset OPENSECOND_MEMORY_DB                        # back to your own
```

</details>

| When… | a Markdown file or a vector store | opensecond-memory |
| --- | --- | --- |
| a fact changes | keeps both versions, and either can come back | lets the new one take over and moves the old one to the history |
| the assistant guesses | puts the guess next to your word | marks it as a guess, which can't replace what you said |
| nothing fits the question | hands over the whole file, or the nearest chunks | can say that nothing does |
| you work on two projects | mixes them, unless you keep them apart by hand | keeps a Space for each, checked on every call |
| nobody uses a fact | gives it the same weight forever | lets it fade, then asks whether it still holds |
| you correct the agent | adds one more line to the pile | puts the lesson on trial until you make it a rule |
| you want to move on | copies easily as a file, less so from a vendor's cloud | is one SQLite file on your disk |

Does it all fit on one screen? Then keep the Markdown file, it's hard to beat. When it no longer does, bring it along: `opensecond-memory import ./memory/ --space engineering` (add `--dry-run` to look first).

## Results

We gave one model the same questions twice: once with the passages opensecond-memory found, once with those from plain keyword search (BM25). Over ten public memory exams and 280 questions, it got **206 right with opensecond-memory and 161 with keyword search**.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="docs/readme/results-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="docs/readme/results-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/results-dark.svg">
    <img src="docs/readme/results-light.svg" width="1000" alt="Answers judged right, opensecond-memory against BM25, on ten exams. A clear lead on LongMemEval-M, LongMemEval-S and LoCoMo. Ahead on few questions on BEAM-100K, PersonaMem-v2, AMA-Bench, HaluMem, EverMemBench and BABILong 16K. A tie on MemoryAgentBench. All numbers are in the table below.">
  </picture>
</p>

We ran this ourselves, on December 30, 2026, with the embedding model and the reranker on and before the 4B model joined. We asked 20 to 40 questions from each exam. Three of the leads are unlikely to be luck (p < 0.02); read the others as hints. The [full report](https://opensecond.github.io/eval/) has every run and how it was graded.

<details>
<summary><b>The numbers, and how they were measured</b></summary>

<br>

| Exam | Questions | opensecond-memory | BM25 | Won / lost | p |
| --- | ---: | ---: | ---: | ---: | ---: |
| LongMemEval-M (1.5M tokens per question) | 20 | **80.0%** | 45.0% | 7 / 0 | 0.016 |
| LongMemEval-S | 40 | **87.5%** | 57.5% | 13 / 1 | 0.002 |
| LoCoMo, categories 1 to 4 | 40 | **92.5%** | 70.0% | 9 / 0 | 0.004 |
| BEAM-100K | 20 | **30.0%** | 10.0% | 5 / 1 | 0.22 |
| PersonaMem-v2 | 40 | **72.5%** | 57.5% | 8 / 2 | 0.11 |
| AMA-Bench | 20 | **65.0%** | 55.0% | 3 / 1 | 0.63 |
| HaluMem, medium | 40 | **90.0%** | 82.5% | 3 / 0 | 0.25 |
| EverMemBench | 20 | **50.0%** | 45.0% | 1 / 0 | 1 |
| BABILong 16K | 20 | **80.0%** | 75.0% | 1 / 0 | 1 |
| MemoryAgentBench | 20 | 40.0% | 40.0% | 0 / 0 | 1 |

- *Won / lost* counts the questions that only one of the two got right. *p* is an exact two-sided sign test on those, not corrected for looking at ten exams.
- Both sides used the same reader model, GPT-6.3 Astra. A separate thread of the same model graded the answers without knowing which side wrote them.
- opensecond-memory passed the reader as much text as BM25 or less on every exam but one.
- On PersonaMem-v2, a local 3B model also pulled out traits that people only hint at.
- It was our tenth run on these exams, with improvements in between, so a fresh exam may be less kind.
- The report also covers two exams of our own making, left out here. Measured at commit `b834ba2`.

</details>

## Local models

It works with no model at all: words and links need none. Three small models make it sharper, and all three run on your machine.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="docs/readme/recall-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="docs/readme/recall-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/recall-dark.svg">
    <img src="docs/readme/recall-light.svg" width="1000" alt="How a question is answered. Words and meaning search the memory, and links lead on from what they found. The 4B model asks whether that is enough and may look once more. The reranker reads every hit again beside the question. Out comes what fits, with its source, or no matches.">
  </picture>
</p>

| Model | What it adds | Size |
| --- | --- | ---: |
| [embeddinggemma-300M](https://huggingface.co/ggml-org/embeddinggemma-300M-GGUF) | Finds what was said in other words, or in another language | 318&nbsp;MiB |
| [bge-reranker-v2-m3](https://huggingface.co/gpustack/bge-reranker-v2-m3-GGUF) | Reads every hit next to your question, sorts them again, and can conclude that nothing fits | 606&nbsp;MiB |
| [**opensecond-memory-4b-v1**](https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF) | Our own fine-tune of Qwen3-4B, for English, Arabic, and code. Looks once more when the first hits miss something, and keeps living cards | 2.33&nbsp;GiB |

With the first one on, "when does the boat sail in the evening?" finds *The night ferry leaves at 21:40*. So does the same question in Arabic. Without it, you get "No matches".

The 4B model was trained for three jobs: `[OBSERVE]` turns a session into dated events, `[REFLECT]` folds them into living cards that leave contradictions visible, and `[RECALL_GATE]` decides in about 220 ms on an RTX 4070 whether a question needs one more hop. Its [model card](https://huggingface.co/opensecond/opensecond-memory-4b-v1-GGUF) has the scores.

**Get all three** (3.23 GiB, checked by SHA-256, saved in `~/.opensecond-memory/models`):

```bash
curl -fsSL https://raw.githubusercontent.com/opensecond/memory/main/install.sh |
  sh -s -- --models all
```

<details>
<summary><b>Start them, and point the memory at them</b></summary>

<br>

You need `llama-server` from [llama.cpp](https://github.com/ggml-org/llama.cpp). Start one per model:

```bash
# 1. Meaning
llama-server -m ~/.opensecond-memory/models/embeddinggemma-300M-Q8_0.gguf \
  --embedding --pooling mean -c 8192 -b 2048 -ub 2048 --port 8795

# 2. Reading again
llama-server -m ~/.opensecond-memory/models/bge-reranker-v2-m3-Q8_0.gguf \
  --alias bge-reranker-v2-m3 --reranking --pooling rank -c 8192 -b 4096 -ub 4096 --port 18996

# 3. The 4B model, about 3.2 GiB of VRAM
llama-server -m ~/.opensecond-memory/models/opensecond-memory-4b-v1-Q4_K_M.gguf \
  --alias opensecond-memory-4b-v1 -ngl 99 -c 8192 -fa on -ctk q8_0 -ctv q8_0 \
  --jinja --port 18997
```

Together they take about 4.5 GiB of VRAM. They also run without a graphics card, only slower.

Then run one memory server for all your apps:

```bash
opensecond-memory serve --read-spaces '*' --write-space personal \
  --embed-url http://127.0.0.1:8795/v1/embeddings --embed-model embeddinggemma-300M \
  --rerank-url http://127.0.0.1:18996 --rerank-model bge-reranker-v2-m3 \
  --memory-model-url http://127.0.0.1:18997 --memory-model opensecond-memory-4b-v1
```

The Studio is now at `http://127.0.0.1:8742`, and your apps connect to `http://127.0.0.1:8742/mcp`:

```bash
claude mcp add --scope user --transport http opensecond-memory http://127.0.0.1:8742/mcp
opensecond-memory setup cursor --http http://127.0.0.1:8742/mcp
```

- **Start with the embedding model.** A memory gets its vector when it's saved. Each time `serve` or `ui` starts, it also gives up to 500 older ones theirs. For more, or if your app runs `mcp` directly, use `opensecond-memory backfill-embeddings` with the same two `--embed` flags.
- On Windows, download with `& $install -Models all`, where `$install` is the script block from [Quickstart](#quickstart).
- `--models embeddings`, `reranker` or `memory-4b` fetches just one, and `--update --models all` brings everything up to date.
- Any server with the same OpenAI-style endpoints works in their place, and Ollama does for embeddings.

</details>

The Studio shows how many of the three are up (`3/3 models`), and for each one that isn't, how to fetch and start it. Scripts get the same report from `GET /api/models/health`.

## Memory Studio

A page for the person whose memory it is. The binary serves it with no Node, no CDN, and no account, and the layout fits a phone.

```bash
opensecond-memory --pipeline sota --read-spaces '*' ui   # every Space, every stage
```

- **Ask** in your own words. Each answer shows the passage that fits and why it came up: words, meaning, or links.
- **Look around.** Every Space is an island, every memory a point on it. Drag one onto another to link them.
- **Settle things.** Two claims can't both be true, a rule is on trial, a memory is fading: it asks, you pick.
- **Write, edit, pin, forget.** Old versions stay in the history, and forgetting comes with an undo.
- **See inside.** Which models are up, what each stage of the search does, and every change so far.

## UI kit

Everything in the Studio is also a component. Drop the whole page into your app or just one widget, and give it your own fonts and colors.

<p align="center">
  <picture>
    <source media="(max-width: 600px)" srcset="docs/readme/widgets-phone.webp">
    <img src="docs/readme/widgets.webp" width="1000" alt="Three widgets in three made-up apps. A notebook with the memory map, a blue help desk that answers what does it cost, and a green console that asks which of two claims about a boat show is true.">
  </picture>
</p>

```jsx
import '@opensecond/memory-ui/fonts.css';
import '@opensecond/memory-ui/styles.css';
import { MemoryAsk, MemoryMap, MemoryProvider } from '@opensecond/memory-ui/react';

export const Notebook = () => (
  <MemoryProvider baseUrl="http://127.0.0.1:8742" theme="auto">
    <MemoryAsk placeholder="Ask your workspace memory" />
    <MemoryMap height={420} onSelect={(memory) => console.log(memory.id)} />
  </MemoryProvider>
);
```

- **Sixteen widgets**, from `<MemoryStudio />`, the whole page, to `<MemoryAsk />`, `<MemoryMap />`, `<MemoryReader />`, `<MemoryAttention />` and `<MemoryModelsPanel />`.
- **For React 18 and 19, Preact, or plain HTML.** Every other framework can use the web components, such as `<opensecond-memory-map>`.
- **It keeps to itself.** The styles live in `@layer opensecond-memory` under `.osm-root`, and you theme them with `--osm-*` variables.
- **Bring your own transport.** `@opensecond/memory-client` talks to the server, or to whatever you put in its place.

The [guide](docs/EMBEDDING_UI.md) covers all of it, and [`examples/react-host`](examples/react-host/) is a working React and Tailwind app.

<details>
<summary><b>Install it from a checkout</b></summary>

<br>

The packages aren't on npm yet. Until they are, pack them yourself:

```bash
git clone https://github.com/opensecond/memory && cd memory
pnpm install
mkdir -p ~/osm-packages
pnpm -r --filter './packages/*' pack --pack-destination ~/osm-packages

cd ~/your-app
npm install ~/osm-packages/*.tgz
```

If your app runs on another origin, let it in: `opensecond-memory serve --allow-origin http://localhost:5173`.

</details>

## Architecture

Ten crates. The kernel decides what to believe and never touches a disk, a socket, or a model. That's the job of plugins and stores, and they may import `memory-sdk` and nothing else from the workspace.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="docs/readme/architecture-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="docs/readme/architecture-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/architecture-dark.svg">
    <img src="docs/readme/architecture-light.svg" width="1000" alt="Ten crates as a plug board. On top the binary opensecond-memory with its CLI, MCP, Studio and hooks. Below it memory-kernel, which grounds, revises, links and forgets. Both rest on memory-sdk. Into its sockets go five plugins, lexical, vector, graph, rerank and model-4b, and two stores, sqlite and postgres. The rerank plugin is drawn pulled out.">
  </picture>
</p>

Two tests hold that line in CI. [`workspace_boundaries.rs`](tests/workspace_boundaries.rs) reads every manifest, and [`plugin_deletion.rs`](tests/plugin_deletion.rs) runs the kernel end to end with no plugins at all. In shadow, a stage runs and gets measured without changing an answer.

The rules themselves are small crates of their own, from [opensecond/cognition](https://github.com/opensecond/cognition):

| The&nbsp;kernel | How | Crate |
| --- | --- | --- |
| **Grounds** | Ties every claim to one subject and one attribute, with its source and evidence | [`ground`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-ground) |
| **Revises** | AGM belief revision. `owner` outranks `owner_confirmed`, then `assistant`, then `external`; at equal rank, the newer claim wins. If time can't settle it, both stay open as a conflict until you pick one | [`revision`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-revision) |
| **Links** | A concept graph for each Space. Recall follows `requires`, `solves`, `part_of`, `extends` and `contrasts_with`, up to three hops | [`mnemonic`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-mnemonic) |
| **Forgets** | FSRS-5, the spaced repetition Anki made popular. Being recalled makes a memory stronger, and the unused ones sink | [`mnemonic`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-mnemonic) |
| **Keeps&nbsp;apart** | `--space` and `--readonly` are checked by the server on every call, whatever the client asks for | [`scope`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-scope) |

<details>
<summary><b>The ten crates</b></summary>

<br>

| Crate | Job |
| --- | --- |
| [`opensecond-memory`](src) | The binary and the library: CLI, MCP over stdio and HTTP, hooks, Studio |
| [`opensecond-memory-kernel`](crates/memory-kernel) | Beliefs, and the order of a recall. No I/O |
| [`opensecond-memory-sdk`](crates/memory-sdk) | The shared types, `MemoryStore`, `MemoryPlugin`, and the stage traits. No I/O |
| [`opensecond-memory-sqlite`](stores/sqlite) | One SQLite file, with WAL and FTS5 |
| [`opensecond-memory-postgres`](stores/postgres) | PostgreSQL and `pgvector` for many tenants, when you use the library in your own server |
| [`opensecond-memory-plugin-lexical`](plugins/lexical) | BM25 and full-text search |
| [`opensecond-memory-plugin-vector`](plugins/vector) | Embeddings and cosine similarity |
| [`opensecond-memory-plugin-graph`](plugins/graph) | Links, and the entities that bridge two facts |
| [`opensecond-memory-plugin-rerank`](plugins/rerank) | Fusion, the cross-encoder, and the gate that can say "nothing fits" |
| [`opensecond-memory-plugin-model-4b`](plugins/model-4b) | The 4B model: observing, reflecting, one more look |

</details>

<details>
<summary><b>Write a plugin</b></summary>

<br>

Implement the stages you need, then register them. Forgetting is part of the contract: a plugin that keeps a copy hears about every memory that goes.

```rust
use std::sync::Arc;

use opensecond_memory_sdk::context::{ForgetEvent, IngestEvent};
use opensecond_memory_sdk::error::MemoryError;
use opensecond_memory_sdk::traits::{IngestStage, MemoryPlugin, PipelineBuilder};

/// Keeps an index of your own in step with the memory.
#[derive(Debug)]
struct Mirror;

impl IngestStage for Mirror {
    fn id(&self) -> &str { "mirror" }
    fn description(&self) -> &str { "Copies every memory to our own index" }

    fn on_remember(&self, event: &IngestEvent<'_>) -> Result<(), MemoryError> {
        println!("put {}", event.fact.value);
        Ok(())
    }
    fn on_forget(&self, event: &ForgetEvent<'_>) -> Result<(), MemoryError> {
        println!("delete {}", event.fact_id);
        Ok(())
    }
}

impl MemoryPlugin for Mirror {
    fn id(&self) -> &'static str { "mirror" }
    fn description(&self) -> &'static str { "Copies every memory to our own index" }
    fn register(&self, pipeline: &mut PipelineBuilder) {
        pipeline.add_ingest_stage(Arc::new(Mirror));
    }
}
```

```rust
let pipeline = MemoryPipeline::default_standard().with_plugin(&Mirror);
let memory = MemoryEngine::open("memory.db", AccessPolicy::unrestricted(false), None)?
    .with_pipeline(pipeline);
```

</details>

## Connect your app

Claude Code only needs the `claude mcp add` line from the [Quickstart](#quickstart). For the others, `setup` prints the entry to paste. It never touches a file itself.

```bash
opensecond-memory setup cursor --space personal
```

| App | Name | The entry goes in |
| --- | --- | --- |
| Cursor | `cursor` | `~/.cursor/mcp.json` |
| Codex | `codex` | `~/.codex/config.toml` |
| T3 Code | `t3code` | `~/.t3/userdata/settings.json` |
| Zed | `zed` | `~/.config/zed/settings.json` |
| Antigravity | `agy` | `~/.gemini/antigravity/mcp_config.json` |
| Claude Code | `claude` | `~/.claude.json`, or `.mcp.json` in a project |

In any other MCP client, add `opensecond-memory mcp --space personal` as a stdio server. All of them can share one memory at the same time.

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

### Teach your agent when to use it

Tools alone don't make a habit. Put this in your `CLAUDE.md` or `AGENTS.md`:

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

## Reference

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
```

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

## Privacy and security

- **It doesn't phone home.** No telemetry, no account, and it only calls the model servers you name. What your agent recalls does become part of its prompt, so it goes wherever that agent's model runs. `--space` limits what the agent can see.
- **The server is closed by default.** It listens on `127.0.0.1` only, checks `Host` and `Origin` on every request, and asks for a token once you set one.
- **Forgetting is thorough, and on the record.** A forgotten memory leaves the index, vectors, links, and cards at once. Its text stays in the history of your own database file, so that you can see what went and why.

## Enterprise

Need multi-tenant workspaces, Zanzibar ReBAC, OIDC SSO, FinOps model governance, multi-format document ingestion, curated FAQ/Q&A, Living Wiki, safe typed DataTables, enterprise SaaS connectors, grounded SSE / OpenAI `/v1/chat/completions`, multi-endpoint `/mcp/:endpoint_id`, embeddable launcher widgets, Prometheus `/metrics`, OpenAPI 3.1 SDKs (TypeScript, Python, Go), Docker Compose profiles, or Kubernetes Helm charts? See **[docs/ENTERPRISE.md](docs/ENTERPRISE.md)** and `docs/openapi.json` (`opensecond-memory schema` / `opensecond-memory doctor`).

## Development

```bash
cargo test --workspace --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo fmt --all -- --check
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked

pnpm install && pnpm --filter './packages/*' test
node scripts/sync-standalone-ui.mjs   # after a change to the UI: puts it into the binary
```

Found a wrong answer? [Open an issue](https://github.com/opensecond/memory/issues) with a few made-up facts that show it. Issues are public, so leave your own memories out.

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever suits you. The models keep their own: the [Gemma terms](https://ai.google.dev/gemma/terms) for embeddinggemma, Apache-2.0 for the other two.
