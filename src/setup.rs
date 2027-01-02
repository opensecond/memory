//! Ready-to-paste MCP configuration generators for supported coding agent clients.

use clap::ValueEnum;
use serde_json::{Value, json};

/// Supported MCP client targets for `opensecond-memory setup <client>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SetupClient {
    /// T3 Code (`~/.t3/userdata/settings.json`).
    T3code,
    /// Claude Code (`.mcp.json` or `~/.claude.json`).
    Claude,
    /// Cursor (`.cursor/mcp.json` or `~/.cursor/mcp.json`).
    Cursor,
    /// Antigravity (`~/.gemini/antigravity/mcp_config.json`).
    Agy,
    /// Zed (`~/.config/zed/settings.json`).
    Zed,
    /// Codex (`~/.codex/config.toml`).
    Codex,
}

/// How generated HTTP snippets identify the client to the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HttpAuth {
    /// Send the token found in `OPENSECOND_MEMORY_TOKEN`.
    #[default]
    Bearer,
    /// Send nothing, for a server that runs without `--token`.
    Open,
}

/// Options customizing generated MCP configuration snippets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SetupOptions {
    /// Binary path or command name (defaults to `"opensecond-memory"`).
    pub binary: String,
    /// Emit an `npx -y @opensecond/memory` command instead of a local binary path.
    pub npx: bool,
    /// Optional explicit SQLite database path (`--db`).
    pub db: Option<String>,
    /// Optional allowlisted Spaces (`--space`).
    pub spaces: Vec<String>,
    /// Optional cross-project readable Spaces (`--read-spaces`).
    pub read_spaces: Vec<String>,
    /// Optional default write Space (`--write-space`).
    pub write_space: Option<String>,
    /// Whether to enforce `--readonly`.
    pub readonly: bool,
    /// Optional local HTTP embedding endpoint (`--embed-url`).
    pub embed_url: Option<String>,
    /// Optional embedding model identifier (`--embed-model`, forwarded when `embed_url` is set).
    pub embed_model: Option<String>,
    /// Optional local HTTP Stage-2 reranker endpoint (`--rerank-url`).
    pub rerank_url: Option<String>,
    /// Optional reranker model identifier (`--rerank-model`, forwarded when `rerank_url` is set).
    pub rerank_model: Option<String>,
    /// Optional local cognitive memory model endpoint (`--memory-model-url`).
    pub memory_model_url: Option<String>,
    /// Optional cognitive memory model alias (`--memory-model`, forwarded when `memory_model_url` is set).
    pub memory_model: Option<String>,
    /// Optional write-time HTTP fact extractor endpoint (`--extract-url`).
    pub extract_url: Option<String>,
    /// Optional write-time fact extractor model (`--extract-model`, forwarded when `extract_url` is set).
    pub extract_model: Option<String>,
    /// Optional pipeline preset (`default` or `sota`).
    pub pipeline: Option<String>,
    /// Optional Streamable HTTP server URL (generates HTTP transport snippet instead of stdio).
    pub http_url: Option<String>,
    /// Whether HTTP snippets carry the bearer token.
    pub http_auth: HttpAuth,
    /// When true on supported clients (e.g. Claude Code), include lifecycle hooks config.
    pub hooks: bool,
}

/// Rendered configuration snippet and human-readable target-file hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupOutput {
    /// Valid JSON or TOML snippet suitable for stdout piping.
    pub snippet: String,
    /// Concise hint printed to stderr pointing at the target configuration file.
    pub hint: String,
}

/// Builds the stdio `mcp` argument list honoring policy and storage flags.
pub fn build_mcp_args(opts: &SetupOptions) -> Vec<String> {
    let mut args = vec!["mcp".to_owned()];
    if let Some(db) = opts.db.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--db".to_owned());
        args.push(db.trim().to_owned());
    }
    for sp in &opts.spaces {
        let trimmed = sp.trim();
        if !trimmed.is_empty() {
            args.push("--space".to_owned());
            args.push(trimmed.to_owned());
        }
    }
    for sp in &opts.read_spaces {
        let trimmed = sp.trim();
        if !trimmed.is_empty() {
            args.push("--read-spaces".to_owned());
            args.push(trimmed.to_owned());
        }
    }
    if let Some(ws) = opts.write_space.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--write-space".to_owned());
        args.push(ws.trim().to_owned());
    }
    if opts.readonly {
        args.push("--readonly".to_owned());
    }
    if let Some(url) = opts.embed_url.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--embed-url".to_owned());
        args.push(url.trim().to_owned());
        if let Some(model) = opts.embed_model.as_deref().filter(|s| !s.trim().is_empty()) {
            args.push("--embed-model".to_owned());
            args.push(model.trim().to_owned());
        }
    }
    if let Some(url) = opts.rerank_url.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--rerank-url".to_owned());
        args.push(url.trim().to_owned());
        if let Some(model) = opts
            .rerank_model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("--rerank-model".to_owned());
            args.push(model.trim().to_owned());
        }
    }
    if let Some(url) = opts
        .memory_model_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        args.push("--memory-model-url".to_owned());
        args.push(url.trim().to_owned());
        if let Some(model) = opts
            .memory_model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("--memory-model".to_owned());
            args.push(model.trim().to_owned());
        }
    }
    if let Some(url) = opts.extract_url.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--extract-url".to_owned());
        args.push(url.trim().to_owned());
        if let Some(model) = opts
            .extract_model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("--extract-model".to_owned());
            args.push(model.trim().to_owned());
        }
    }
    if let Some(p) = opts.pipeline.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--pipeline".to_owned());
        args.push(p.trim().to_owned());
    }
    args
}

/// The program and arguments an app starts for a stdio connection of its own.
fn stdio_launch(opts: &SetupOptions) -> (&str, Vec<String>) {
    let mcp_args = build_mcp_args(opts);
    if opts.npx {
        let mut npx_args = vec!["-y".to_owned(), "@opensecond/memory".to_owned()];
        npx_args.extend(mcp_args);
        return ("npx", npx_args);
    }
    let binary = opts.binary.trim();
    let binary = if binary.is_empty() {
        "opensecond-memory"
    } else {
        binary
    };
    (binary, mcp_args)
}

/// The stdio server as one line for a terminal, for apps without a snippet of their own.
pub fn stdio_command_line(opts: &SetupOptions) -> String {
    let (command, args) = stdio_launch(opts);
    std::iter::once(command)
        .chain(args.iter().map(String::as_str))
        .map(shell_word)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Quotes what a shell would split or expand: a path with a space, or the `*` of `--read-spaces`.
fn shell_word(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("\"{}\"", word.replace('"', "\\\""))
    }
}

/// Generates a ready-to-paste MCP configuration snippet for `client`.
#[allow(clippy::too_many_lines)]
pub fn render_setup(client: SetupClient, opts: &SetupOptions) -> SetupOutput {
    let (command, args) = stdio_launch(opts);
    let http_url = opts
        .http_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match client {
        SetupClient::T3code => {
            let entry = http_url.map_or_else(
                || json!({ "command": command, "args": args }),
                |url| http_entry("url", url, opts.http_auth),
            );
            let doc = json!({ "mcpServers": { "opensecond-memory": entry } });
            SetupOutput {
                snippet: pretty_json(&doc),
                hint: "Paste into ~/.t3/userdata/settings.json under \"mcpServers\".".to_owned(),
            }
        }
        SetupClient::Claude => {
            let entry = http_url.map_or_else(
                || json!({ "type": "stdio", "command": command, "args": args }),
                |url| {
                    let mut entry = http_entry("url", url, opts.http_auth);
                    entry["type"] = json!("http");
                    entry
                },
            );
            let doc = if opts.hooks {
                let hook_bin = if opts.binary.trim().is_empty() {
                    "opensecond-memory"
                } else {
                    opts.binary.trim()
                };
                json!({
                    "mcpServers": { "opensecond-memory": entry },
                    "hooks": {
                        "SessionStart": [{
                            "hooks": [{
                                "type": "command",
                                "command": format!("{hook_bin} hook session-start --format claude")
                            }]
                        }],
                        "UserPromptSubmit": [{
                            "hooks": [{
                                "type": "command",
                                "command": format!("{hook_bin} hook user-prompt --format claude")
                            }]
                        }]
                    }
                })
            } else {
                json!({ "mcpServers": { "opensecond-memory": entry } })
            };
            // Without `--scope user` Claude Code adds it to the folder the terminal is in, and
            // every other project goes without.
            let run = http_url.map_or_else(
                || format!("opensecond-memory -- {}", stdio_command_line(opts)),
                |url| {
                    let token = match opts.http_auth {
                        HttpAuth::Bearer => {
                            " --header \"Authorization: Bearer $OPENSECOND_MEMORY_TOKEN\""
                        }
                        HttpAuth::Open => "",
                    };
                    format!("--transport http opensecond-memory {url}{token}")
                },
            );
            SetupOutput {
                snippet: pretty_json(&doc),
                hint: format!(
                    "Paste into .mcp.json or ~/.claude.json. Or run: claude mcp add --scope user {run}"
                ),
            }
        }
        SetupClient::Cursor => {
            let entry = http_url.map_or_else(
                || json!({ "command": command, "args": args }),
                |url| http_entry("url", url, opts.http_auth),
            );
            let doc = json!({ "mcpServers": { "opensecond-memory": entry } });
            SetupOutput {
                snippet: pretty_json(&doc),
                hint: "Paste into .cursor/mcp.json or ~/.cursor/mcp.json.".to_owned(),
            }
        }
        SetupClient::Agy => {
            let entry = http_url.map_or_else(
                || json!({ "command": command, "args": args }),
                |url| http_entry("serverUrl", url, opts.http_auth),
            );
            let doc = json!({ "mcpServers": { "opensecond-memory": entry } });
            SetupOutput {
                snippet: pretty_json(&doc),
                hint: "Paste into ~/.gemini/antigravity/mcp_config.json.".to_owned(),
            }
        }
        SetupClient::Zed => {
            let entry = http_url.map_or_else(
                || {
                    json!({
                        "command": {
                            "path": command,
                            "args": args
                        }
                    })
                },
                |url| http_entry("url", url, opts.http_auth),
            );
            let doc = json!({ "context_servers": { "opensecond-memory": entry } });
            SetupOutput {
                snippet: pretty_json(&doc),
                hint: "Paste into ~/.config/zed/settings.json under \"context_servers\"."
                    .to_owned(),
            }
        }
        SetupClient::Codex => {
            let snippet = http_url.map_or_else(
                || {
                    let quoted_args: Vec<String> = args
                        .iter()
                        .map(|a| format!("\"{}\"", escape_toml(a)))
                        .collect();
                    format!(
                        "[mcp_servers.opensecond_memory]\ncommand = \"{}\"\nargs = [{}]\n",
                        escape_toml(command),
                        quoted_args.join(", ")
                    )
                },
                |url| {
                    let token = match opts.http_auth {
                        HttpAuth::Bearer => "bearer_token_env_var = \"OPENSECOND_MEMORY_TOKEN\"\n",
                        HttpAuth::Open => "",
                    };
                    format!(
                        "[mcp_servers.opensecond_memory]\nurl = \"{}\"\n{token}",
                        escape_toml(url)
                    )
                },
            );
            let run = http_url.map_or_else(
                || format!("-- {}", stdio_command_line(opts)),
                |url| {
                    let token = match opts.http_auth {
                        HttpAuth::Bearer => " --bearer-token-env-var OPENSECOND_MEMORY_TOKEN",
                        HttpAuth::Open => "",
                    };
                    format!("--url {url}{token}")
                },
            );
            SetupOutput {
                snippet,
                hint: format!(
                    "Paste into ~/.codex/config.toml. Or run: codex mcp add opensecond-memory {run}"
                ),
            }
        }
    }
}

/// One HTTP server entry, carrying the token header unless the server needs none. Clients refuse
/// a config that names an unset variable, so the header must not be there "just in case".
fn http_entry(url_key: &str, url: &str, auth: HttpAuth) -> Value {
    let mut entry = json!({ (url_key): url });
    if auth == HttpAuth::Bearer {
        entry["headers"] = json!({ "Authorization": "Bearer ${OPENSECOND_MEMORY_TOKEN}" });
    }
    entry
}

fn pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn escape_toml(input: &str) -> String {
    input.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_snippets_include_space_and_readonly() {
        let opts = SetupOptions {
            binary: "opensecond-memory".to_owned(),
            spaces: vec!["personal".to_owned(), "repo:demo".to_owned()],
            readonly: true,
            ..SetupOptions::default()
        };
        for client in [
            SetupClient::T3code,
            SetupClient::Claude,
            SetupClient::Cursor,
            SetupClient::Agy,
            SetupClient::Zed,
        ] {
            let out = render_setup(client, &opts);
            let parsed: Value = serde_json::from_str(&out.snippet).unwrap();
            assert!(parsed.is_object());
            assert!(out.snippet.contains("--space"));
            assert!(out.snippet.contains("personal"));
            assert!(out.snippet.contains("repo:demo"));
            assert!(out.snippet.contains("--readonly"));
        }

        let codex = render_setup(SetupClient::Codex, &opts);
        assert!(codex.snippet.contains("[mcp_servers.opensecond_memory]"));
        assert!(codex.snippet.contains("--readonly"));
        assert!(codex.snippet.contains("repo:demo"));
    }

    #[test]
    fn setup_forwards_model_and_extractor_flags() {
        let opts = SetupOptions {
            binary: "opensecond-memory".to_owned(),
            embed_url: Some("http://127.0.0.1:8795/v1/embeddings".to_owned()),
            embed_model: Some("embeddinggemma-300M".to_owned()),
            rerank_url: Some("http://127.0.0.1:18996".to_owned()),
            rerank_model: Some("bge-reranker-v2-m3".to_owned()),
            memory_model_url: Some("http://127.0.0.1:18997".to_owned()),
            memory_model: Some("opensecond-memory-4b-v1".to_owned()),
            extract_url: Some("http://127.0.0.1:18998".to_owned()),
            extract_model: Some("qwen2.5-3b-instruct".to_owned()),
            ..SetupOptions::default()
        };
        let args = build_mcp_args(&opts);
        for pair in [
            ("--embed-url", "http://127.0.0.1:8795/v1/embeddings"),
            ("--embed-model", "embeddinggemma-300M"),
            ("--rerank-url", "http://127.0.0.1:18996"),
            ("--rerank-model", "bge-reranker-v2-m3"),
            ("--memory-model-url", "http://127.0.0.1:18997"),
            ("--memory-model", "opensecond-memory-4b-v1"),
            ("--extract-url", "http://127.0.0.1:18998"),
            ("--extract-model", "qwen2.5-3b-instruct"),
        ] {
            let pos = args
                .iter()
                .position(|a| a == pair.0)
                .unwrap_or_else(|| panic!("missing flag {}", pair.0));
            assert_eq!(args.get(pos + 1).map(String::as_str), Some(pair.1));
        }
    }

    #[test]
    fn setup_npx_snippets_use_npx_wrapper() {
        let opts = SetupOptions {
            binary: "opensecond-memory".to_owned(),
            npx: true,
            spaces: vec!["personal".to_owned()],
            ..SetupOptions::default()
        };
        let expected_args = json!(["-y", "@opensecond/memory", "mcp", "--space", "personal"]);
        for client in [
            SetupClient::T3code,
            SetupClient::Claude,
            SetupClient::Cursor,
            SetupClient::Agy,
        ] {
            let out = render_setup(client, &opts);
            let parsed: Value = serde_json::from_str(&out.snippet).unwrap();
            let entry = &parsed["mcpServers"]["opensecond-memory"];
            assert_eq!(entry["command"], "npx");
            assert_eq!(entry["args"], expected_args);
        }

        let claude = render_setup(SetupClient::Claude, &opts);
        assert!(claude.hint.contains(
            "claude mcp add --scope user opensecond-memory -- npx -y @opensecond/memory mcp"
        ));

        let zed = render_setup(SetupClient::Zed, &opts);
        let zed_parsed: Value = serde_json::from_str(&zed.snippet).unwrap();
        let zed_cmd = &zed_parsed["context_servers"]["opensecond-memory"]["command"];
        assert_eq!(zed_cmd["path"], "npx");
        assert_eq!(zed_cmd["args"], expected_args);

        let codex = render_setup(SetupClient::Codex, &opts);
        assert!(codex.snippet.contains("command = \"npx\""));
        assert!(codex.snippet.contains(
            "args = [\"-y\", \"@opensecond/memory\", \"mcp\", \"--space\", \"personal\"]"
        ));
    }

    #[test]
    fn terminal_lines_are_the_ones_from_the_readme() {
        let opts = SetupOptions {
            spaces: vec!["personal".to_owned()],
            ..SetupOptions::default()
        };
        let readme = include_str!("../README.md");
        for client in [SetupClient::Claude, SetupClient::Codex] {
            let hint = render_setup(client, &opts).hint;
            let (_, line) = hint.split_once(". Or run: ").unwrap();
            assert!(
                readme.contains(&format!("\n{line}\n")),
                "the README has no {line}"
            );
        }
        assert!(readme.contains(&format!("`{}`", stdio_command_line(&opts))));
    }

    #[test]
    fn terminal_lines_survive_the_shell() {
        let opts = SetupOptions {
            db: Some("/home/me/my memories/memory.db".to_owned()),
            read_spaces: vec!["*".to_owned()],
            write_space: Some("personal".to_owned()),
            ..SetupOptions::default()
        };
        assert_eq!(
            stdio_command_line(&opts),
            "opensecond-memory mcp --db \"/home/me/my memories/memory.db\" --read-spaces \"*\" \
             --write-space personal"
        );
    }

    #[test]
    fn http_terminal_lines_bring_the_token_along() {
        let line = |client, http_auth| {
            let opts = SetupOptions {
                http_url: Some("http://127.0.0.1:8742/mcp".to_owned()),
                http_auth,
                ..SetupOptions::default()
            };
            let hint = render_setup(client, &opts).hint;
            hint.split_once(". Or run: ").unwrap().1.to_owned()
        };
        assert_eq!(
            line(SetupClient::Claude, HttpAuth::Open),
            "claude mcp add --scope user --transport http opensecond-memory http://127.0.0.1:8742/mcp"
        );
        assert_eq!(
            line(SetupClient::Codex, HttpAuth::Open),
            "codex mcp add opensecond-memory --url http://127.0.0.1:8742/mcp"
        );
        for client in [SetupClient::Claude, SetupClient::Codex] {
            assert!(line(client, HttpAuth::Bearer).contains("OPENSECOND_MEMORY_TOKEN"));
        }
    }

    #[test]
    fn http_snippets_name_a_token_only_when_the_server_wants_one() {
        for http_auth in [HttpAuth::Bearer, HttpAuth::Open] {
            let opts = SetupOptions {
                http_url: Some("http://127.0.0.1:8742/mcp".to_owned()),
                http_auth,
                ..SetupOptions::default()
            };
            for client in [
                SetupClient::T3code,
                SetupClient::Claude,
                SetupClient::Codex,
                SetupClient::Cursor,
                SetupClient::Agy,
                SetupClient::Zed,
            ] {
                let snippet = render_setup(client, &opts).snippet;
                assert!(snippet.contains("http://127.0.0.1:8742/mcp"));
                assert_eq!(
                    snippet.contains("OPENSECOND_MEMORY_TOKEN"),
                    http_auth == HttpAuth::Bearer
                );
            }
        }
    }
}
