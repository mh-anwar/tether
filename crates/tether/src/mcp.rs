//! `tether mcp`: a Model Context Protocol server on standard input and output, so AI agents
//! (Claude Code, Codex, Claude Desktop, Cursor) can use the phone. JSON-RPC 2.0, one message per
//! line (MCP's stdio transport). It holds no rules of its own: each tool call goes to the running
//! service as `agent_call`, which checks Settings > Agents, asks the user when needed and keeps the
//! activity list (agents.rs).
//!
//! Both eras of the protocol are served from the same process: 2025-11-25 and earlier start with
//! `initialize`; 2026-07-28 drops the handshake and sends the version and client in each request's
//! `_meta` (modelcontextprotocol.io/specification/2026-07-28/basic/versioning).

use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
};

use crate::{agents, client::Client};

/// Newest first. The handshake-based versions answer `initialize`; the newest is per request.
const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Tether connects this computer to the user's Android phone (through KDE Connect). \
The tools read and act on that phone: its status, notifications, text messages, contacts, clipboard, files, media and apps, and debug_phone opens it to adb for app development. \
The user decides in the Tether window (Settings > Agents) what agents may do; when a tool says a switch is off, tell the user \
which one instead of retrying. Texts may need the user's approval in a pop-up on this computer; a denied text was not sent.";

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT: &str = "io.modelcontextprotocol/clientInfo";

pub async fn run() -> Result<()> {
    let (out, mut rx) = mpsc::unbounded_channel::<Value>();
    // Only whole JSON-RPC messages go to stdout; anything else would break the client's reader.
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(v) = rx.recv().await {
            let mut line = serde_json::to_vec(&v).unwrap_or_default();
            line.push(b'\n');
            if stdout.write_all(&line).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });
    let client = Arc::new(Mutex::new(None::<String>));
    let mut running = tokio::task::JoinSet::new();
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut line = Vec::new();
    loop {
        line.clear();
        // Bytes, not text: `lines()` fails for good on one line that isn't UTF-8.
        if stdin.read_until(b'\n', &mut line).await? == 0 {
            break;
        }
        if line.trim_ascii().is_empty() {
            continue;
        }
        let msg = match serde_json::from_slice::<Value>(&line) {
            Ok(Value::Object(m)) => Value::Object(m),
            Ok(_) => {
                let _ = out.send(error(
                    Value::Null,
                    -32600,
                    "Send one JSON-RPC object per line.",
                ));
                continue;
            }
            Err(_) => {
                let _ = out.send(error(Value::Null, -32700, "Not JSON."));
                continue;
            }
        };
        // A tool call can wait a minute on the user's answer; the rest keep flowing meanwhile.
        let (out, client) = (out.clone(), client.clone());
        running.spawn(async move {
            if let Some(reply) = handle(msg, &client).await {
                let _ = out.send(reply);
            }
        });
        while running.try_join_next().is_some() {}
    }
    // Input ended. A client that writes its requests and closes stdin (a script, `echo ... |`)
    // still reads the answers, so finish what's in flight, briefly.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while running.join_next().await.is_some() {}
    })
    .await;
    running.shutdown().await;
    drop(out);
    let _ = writer.await;
    Ok(())
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn reply(id: Value, mut result: Value) -> Value {
    // 2026-07-28 requires it on every result; older clients ignore unknown fields.
    result["resultType"] = json!("complete");
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Answers one message; `None` for notifications and anything that isn't a request.
async fn handle(msg: Value, client: &Mutex<Option<String>>) -> Option<Value> {
    let method = msg.get("method").and_then(Value::as_str)?;
    // No id: a notification (`notifications/initialized`, `notifications/cancelled`), no answer.
    let id = msg.get("id").cloned()?;
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let meta = &params["_meta"];
    if let Some(v) = meta.get(META_VERSION).and_then(Value::as_str) {
        if v != MODERN && !LEGACY.contains(&v) {
            let mut e = error(id, -32022, "Unsupported protocol version");
            e["error"]["data"] = json!({"supported": supported(), "requested": v});
            return Some(e);
        }
    }
    if let Some(info) = meta.get(META_CLIENT) {
        set_client(client, info);
    }
    Some(match method {
        "initialize" => {
            set_client(client, &params["clientInfo"]);
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = if LEGACY.contains(&asked) {
                asked
            } else {
                LEGACY[0]
            };
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": server_info(),
                    "instructions": INSTRUCTIONS,
                }),
            )
        }
        "server/discover" => reply(
            id,
            json!({
                "supportedVersions": supported(),
                "capabilities": {"tools": {"listChanged": false}},
                "instructions": INSTRUCTIONS,
                "ttlMs": LIST_TTL_MS,
                "cacheScope": "private",
                "_meta": {"io.modelcontextprotocol/serverInfo": server_info()},
            }),
        ),
        // Removed in 2026-07-28, still sent by older clients.
        "ping" => reply(id, json!({})),
        "tools/list" => reply(
            id,
            json!({
                "tools": agents::tools().iter().map(agents::Tool::listing).collect::<Vec<_>>(),
                "ttlMs": LIST_TTL_MS,
                "cacheScope": "private",
            }),
        ),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Some(error(id, -32602, "Missing the tool's name."));
            };
            let Some(tool) = agents::tool(name) else {
                return Some(error(id, -32602, &format!("Unknown tool: {name}")));
            };
            let args = match &params["arguments"] {
                Value::Null => json!({}),
                a @ Value::Object(_) => a.clone(),
                _ => return Some(error(id, -32602, "The arguments must be an object.")),
            };
            let who = client.lock().unwrap_or_else(|e| e.into_inner()).clone();
            // Failures are tool results the model reads (isError), not protocol errors.
            let result = match call(&tool, args, who).await {
                Ok(v) => {
                    let mut r = json!({
                        "content": [{"type": "text", "text": v.to_string()}],
                        "isError": false,
                    });
                    if v.is_object() {
                        r["structuredContent"] = v;
                    }
                    r
                }
                Err(e) => json!({
                    "content": [{"type": "text", "text": format!("{e:#}")}],
                    "isError": true,
                }),
            };
            reply(id, result)
        }
        _ => error(id, -32601, &format!("Method not found: {method}")),
    })
}

/// The tool list only changes with a new Tether; an hour is plenty.
const LIST_TTL_MS: u64 = 3_600_000;

fn supported() -> Vec<&'static str> {
    std::iter::once(MODERN).chain(LEGACY).collect()
}

fn server_info() -> Value {
    json!({
        "name": "tether",
        "title": "Tether",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Your Android phone from this computer: texts, notifications, clipboard, files, media and apps.",
        "websiteUrl": "https://github.com/mh-anwar/tether",
    })
}

/// Remembers who the agent is, for the approval pop-up and the activity list.
fn set_client(client: &Mutex<Option<String>>, info: &Value) {
    let name = info["title"]
        .as_str()
        .or(info["name"].as_str())
        .map(friendly_name);
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        *client.lock().unwrap_or_else(|e| e.into_inner()) = Some(n);
    }
}

/// Some clients only give a program name; show the product people know.
fn friendly_name(n: &str) -> String {
    match n {
        "claude-code" => "Claude Code",
        "claude-ai" => "Claude",
        "codex-mcp-client" | "codex" => "Codex",
        "cursor-vscode" | "cursor" => "Cursor",
        other => other,
    }
    .to_string()
}

async fn call(tool: &agents::Tool, arguments: Value, client: Option<String>) -> Result<Value> {
    let mut c = Client::connect().await.map_err(|_| {
        anyhow!("Tether isn't running on this computer. The user can open the Tether app, or run `tether daemon`, then try again.")
    })?;
    let params = json!({"tool": tool.name, "arguments": arguments, "client": client});
    // The service answers each tool within its own limits; this only stops a hung service from
    // hanging the agent.
    let limit = tool.wait + std::time::Duration::from_secs(10);
    tokio::time::timeout(limit, c.call_slow("agent_call", params))
        .await
        .map_err(|_| anyhow!("Tether didn't answer within {} seconds.", limit.as_secs()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(msg: Value) -> Option<Value> {
        handle(msg, &Mutex::new(None)).await
    }

    #[tokio::test]
    async fn handshake_both_eras_and_errors() {
        let r = ask(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}))
        .await
        .unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["serverInfo"]["name"], "tether");
        let r = ask(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}))
            .await
            .unwrap();
        assert_eq!(r["result"]["protocolVersion"], LEGACY[0]);
        assert!(
            ask(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .await
                .is_none()
        );
        let r = ask(
            json!({"jsonrpc":"2.0","id":3,"method":"server/discover","params":{"_meta":{
            META_VERSION: MODERN, "io.modelcontextprotocol/clientCapabilities": {}}}}),
        )
        .await
        .unwrap();
        assert_eq!(r["result"]["supportedVersions"][0], MODERN);
        assert_eq!(r["result"]["resultType"], "complete");
        let r = ask(json!({"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":{META_VERSION:"2030-01-01"}}}))
            .await
            .unwrap();
        assert_eq!(r["error"]["code"], -32022);
        let r = ask(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"nope"}}))
            .await
            .unwrap();
        assert_eq!(r["error"]["code"], -32602);
        let r = ask(json!({"jsonrpc":"2.0","id":6,"method":"resources/list"}))
            .await
            .unwrap();
        assert_eq!(r["error"]["code"], -32601);
        assert_eq!(friendly_name("claude-code"), "Claude Code");
    }
}
