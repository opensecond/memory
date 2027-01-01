[← Back to the start](../README.md)

# How it decides what to believe

A file of notes, or a store that searches by similarity, only ever adds. Last month you said that billing runs on SQLite, on Monday it moved to Postgres, and now they hold both. The next chat gets whichever line it happens to match, and a guess the AI wrote down last week looks just like something you said.

OpenSecond Memory keeps one answer for each thing and weighs every new claim against it:

| When… | a Markdown file or a vector store | opensecond-memory |
| --- | --- | --- |
| a fact changes | keeps both versions, and either can come back | lets the new one take over and moves the old one to the history |
| the assistant guesses | puts the guess next to your word | marks it as a guess, which can't replace what you said |
| nothing fits the question | hands over the whole file, or the nearest chunks | can say that nothing does |
| you work on two projects | mixes them, unless you keep them apart by hand | keeps a Space for each, checked on every call |
| nobody uses a fact | gives it the same weight forever | lets it fade, then asks whether it still holds |
| you correct the agent | adds one more line to the pile | puts the lesson on trial until you make it a rule |
| you want to move on | copies easily as a file, less so from a vendor's cloud | is one SQLite file on your disk |

## The parts

Ten crates make up the core. The kernel decides what to believe and never touches a disk, a socket, or a model. That's the job of plugins and stores, and they may import `memory-sdk` and nothing else from the workspace.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="readme/architecture-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="readme/architecture-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="readme/architecture-dark.svg">
    <img src="readme/architecture-light.svg" width="1000" alt="Ten crates as a plug board. On top the binary opensecond-memory with its CLI, MCP, Studio and hooks. Below it memory-kernel, which grounds, revises, links and forgets. Both rest on memory-sdk. Into its sockets go five plugins, lexical, vector, graph, rerank and model-4b, and two stores, sqlite and postgres. The rerank plugin is drawn pulled out.">
  </picture>
</p>

Two tests hold that line in CI. [`workspace_boundaries.rs`](../tests/workspace_boundaries.rs) reads every manifest, and [`plugin_deletion.rs`](../tests/plugin_deletion.rs) runs the kernel end to end with no plugins at all. In shadow, a stage runs and gets measured without changing an answer.

The rules themselves are small crates of their own, from [opensecond/cognition](https://github.com/opensecond/cognition):

| The&nbsp;kernel | How | Crate |
| --- | --- | --- |
| **Grounds** | Ties every claim to one subject and one attribute, with its source and evidence | [`ground`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-ground) |
| **Revises** | AGM belief revision. `owner` outranks `owner_confirmed`, then `assistant`, then `external`; at equal rank, the newer claim wins. If time can't settle it, both stay open as a conflict until you pick one | [`revision`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-revision) |
| **Links** | A concept graph for each Space. Recall follows `requires`, `solves`, `part_of`, `extends` and `contrasts_with`, up to three hops | [`mnemonic`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-mnemonic) |
| **Forgets** | FSRS-5, the spaced repetition Anki made popular. Being recalled makes a memory stronger, and the unused ones sink | [`mnemonic`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-mnemonic) |
| **Keeps&nbsp;apart** | `--space` and `--readonly` are checked by the server on every call, whatever the client asks for | [`scope`](https://github.com/opensecond/cognition/tree/main/crates/opensecond-scope) |

<details>
<summary><b>The ten core crates</b></summary>

<br>

| Crate | Job |
| --- | --- |
| [`opensecond-memory`](../src) | The binary and the library: CLI, MCP over stdio and HTTP, hooks, Studio |
| [`opensecond-memory-kernel`](../crates/memory-kernel) | Beliefs, and the order of a recall. No I/O |
| [`opensecond-memory-sdk`](../crates/memory-sdk) | The shared types, `MemoryStore`, `MemoryPlugin`, and the stage traits. No I/O |
| [`opensecond-memory-sqlite`](../stores/sqlite) | One SQLite file, with WAL and FTS5 |
| [`opensecond-memory-postgres`](../stores/postgres) | PostgreSQL and `pgvector` for many tenants, when you use the library in your own server |
| [`opensecond-memory-plugin-lexical`](../plugins/lexical) | BM25 and full-text search |
| [`opensecond-memory-plugin-vector`](../plugins/vector) | Embeddings and cosine similarity |
| [`opensecond-memory-plugin-graph`](../plugins/graph) | Links, and the entities that bridge two facts |
| [`opensecond-memory-plugin-rerank`](../plugins/rerank) | Fusion, the cross-encoder, and the gate that can say "nothing fits" |
| [`opensecond-memory-plugin-model-4b`](../plugins/model-4b) | The 4B model: observing, reflecting, one more look |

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
