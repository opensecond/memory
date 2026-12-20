//! Newline-delimited JSON-RPC 2.0 stdio transport for local MCP clients.

use std::io;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::mcp::{McpOutcome, McpServer};

/// Runs the MCP server over standard input and output until EOF or `shutdown`.
///
/// Diagnostic logs are written exclusively to `stderr` so `stdout` stays clean JSON-RPC.
///
/// # Errors
///
/// Returns any underlying stdin/stdout I/O error.
pub async fn serve_stdio(server: &mut McpServer) -> io::Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        match server.handle_line(&line).await {
            McpOutcome::Response(resp) => {
                let encoded = serde_json::to_string(&resp).unwrap_or_else(|_| resp.to_string());
                stdout.write_all(encoded.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
            McpOutcome::NoResponse => {}
            McpOutcome::Shutdown(maybe_resp) => {
                if let Some(resp) = maybe_resp {
                    let encoded = serde_json::to_string(&resp).unwrap_or_else(|_| resp.to_string());
                    stdout.write_all(encoded.as_bytes()).await?;
                    stdout.write_all(b"\n").await?;
                    stdout.flush().await?;
                }
                break;
            }
        }
    }

    Ok(())
}
