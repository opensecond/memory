# @opensecond/memory

Zero-install `npx` launcher for [`opensecond-memory`](https://github.com/opensecond/memory), a standalone local-first AI agent memory and MCP server.

Requires Node.js >= 18 and has zero runtime npm dependencies.

## Usage

```bash
npx -y @opensecond/memory mcp --space personal
```

On first run, it downloads the matching precompiled binary from the `v0.2.0` GitHub Release, verifies its SHA-256 against `SHA256SUMS.txt`, extracts and caches it under `~/.cache/opensecond-memory/bin/0.2.0/`, and executes it with `stdio: "inherit"`. All download diagnostics are written to `stderr` so MCP JSON-RPC framing over `stdout` stays clean.

## Environment Variables

- `OPENSECOND_MEMORY_CACHE_DIR`: Override the cache root directory (default: `~/.cache/opensecond-memory`).
- `OPENSECOND_MEMORY_BASE_URL`: Override the GitHub Releases download base URL.
- `OPENSECOND_MEMORY_BIN`: Skip downloading and run an existing local binary directly.

## Supported Platforms

- macOS Apple Silicon (`aarch64-apple-darwin`)
- macOS Intel (`x86_64-apple-darwin`)
- Linux x64 (`x86_64-unknown-linux-gnu`)
- Linux arm64 (`aarch64-unknown-linux-gnu`)
- Windows x64 (`x86_64-pc-windows-msvc`)

## License

Dual-licensed under MIT OR Apache-2.0.
