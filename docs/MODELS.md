[← Back to the start](../README.md)

# Sharper search with small local models

It works with no model at all: words and links need none. Three small models make it sharper, and all three run on your machine.

<p align="center">
  <picture>
    <source media="(max-width: 600px) and (prefers-color-scheme:dark)" srcset="readme/recall-dark-phone.svg">
    <source media="(max-width: 600px)" srcset="readme/recall-light-phone.svg">
    <source media="(prefers-color-scheme: dark)" srcset="readme/recall-dark.svg">
    <img src="readme/recall-light.svg" width="1000" alt="How a question is answered. Words and meaning search the memory, and links lead on from what they found. The 4B model asks whether that is enough and may look once more. The reranker reads every hit again beside the question. Out comes what fits, with its source, or no matches.">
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

# 2. Second look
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
- On Windows, download with `& $install -Models all`, where `$install` is the script block from [Install](../README.md#install).
- `--models embeddings`, `reranker` or `memory-4b` fetches just one, and `--update --models all` brings everything up to date.
- Any server with the same OpenAI-style endpoints works in their place, and Ollama does for embeddings.

</details>

Once you have one of them, the Studio shows how many of the three are up (`3/3 models`), and for each one that isn't, how to fetch and start it. Scripts get the same report from `GET /api/models/health`.
