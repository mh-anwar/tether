//! `tether mcp`: a Model Context Protocol server on standard input and output, so AI agents
//! (Claude Code, Codex, Claude Desktop, Cursor) can use the phone. JSON-RPC 2.0, one message per
//! line (MCP's stdio transport). It holds no rules of its own: each tool call goes to the running
//! service as `agent_call`, which checks Settings > Agents, asks the user when needed and keeps the
//! activity list (agents/mod.rs).
//!
//! Both eras of the protocol are served from the same process: 2025-11-25 and earlier start with
//! `initialize`; 2026-07-28 drops the handshake and sends the version and client in each request's
//! `_meta` (modelcontextprotocol.io/specification/2026-07-28/basic/versioning).

use std::{collections::HashMap, os::fd::AsRawFd, time::Duration};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::AbortHandle,
};

use crate::{agents, client::Client};

/// Newest first. The handshake-based versions answer `initialize`; the newest is per request.
const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Tether connects this computer to the user's Android phone (through KDE Connect). \
The tools read and act on that phone: its status, notifications, text messages, contacts, clipboard, files, media and apps, and debug_phone opens it to adb for app development. \
The user decides in the Tether window (Settings > Agents) what agents may do; when a tool says a switch is off, tell the user \
which one instead of retrying. Do not retry a cancelled request unless the user asks. Texts may need the user's approval in a pop-up on this computer; a denied text was not sent.";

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
    let mut client = None;
    let mut running = tokio::task::JoinSet::new();
    let mut calls = HashMap::<Value, AbortHandle>::new();
    let mut stdin = BufReader::new(tokio::io::stdin());
    let mut line = Vec::new();
    loop {
        line.clear();
        // Bytes, not text: `lines()` fails for good on one line that isn't UTF-8.
        tokio::select! {
            _ = out.closed() => break,
            read = stdin.read_until(b'\n', &mut line) => if read? == 0 { break },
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
        while running.try_join_next().is_some() {}
        calls.retain(|_, task| !task.is_finished());
        if cancel(&msg, &mut calls) {
            continue;
        }
        // Process the handshake before attributing a call from the next line. Only tools
        // wait on the service, so keep those concurrent and snapshot the client's name.
        if msg["method"] != "tools/call" {
            if let Some(reply) = handle(msg, &mut client).await {
                let _ = out.send(reply);
            }
            continue;
        }
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        if !id.is_string() && !id.is_i64() && !id.is_u64() {
            let _ = out.send(error(
                Value::Null,
                -32600,
                "Use a string or integer request id.",
            ));
            continue;
        }
        let std::collections::hash_map::Entry::Vacant(entry) = calls.entry(id) else {
            let _ = out.send(error(
                Value::Null,
                -32600,
                "That request id is already in use.",
            ));
            continue;
        };
        // Register before reading another line. A cancellation can arrive even before
        // the request gets its first poll.
        let (out, mut client) = (out.clone(), client.clone());
        entry.insert(running.spawn(async move {
            if let Some(reply) = handle(msg, &mut client).await {
                let _ = out.send(reply);
            }
        }));
    }
    // Input ended. A client that writes its requests and closes stdin (a script, `echo ... |`)
    // still reads the answers, so finish what's in flight, briefly.
    tokio::select! {
        _ = out.closed() => (),
        _ = output_grace() => (),
        _ = async { while running.join_next().await.is_some() {} } => (),
    }
    running.shutdown().await;
    drop(out);
    let _ = writer.await;
    Ok(())
}

/// EOF on stdin alone is normal for scripts. If stdout lost its reader too, cancel
/// immediately, even when no tool has answered yet to trigger a broken pipe on write.
async fn output_grace() {
    let output = std::io::stdout();
    // Only during the ten-second grace period, while there are outstanding calls.
    for _ in 0..40 {
        if reader_gone(&output) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn reader_gone(output: &impl AsRawFd) -> bool {
    // With no requested events, poll reports only errors and hangups.
    let mut fd = libc::pollfd {
        fd: output.as_raw_fd(),
        events: 0,
        revents: 0,
    };
    // SAFETY: one valid pollfd, still owned by output. A zero timeout never blocks.
    unsafe { libc::poll(&mut fd, 1, 0) > 0 }
}

/// A cancellation notification has no reply. Dropping the tool future closes its dedicated
/// connection to the daemon, including when it was waiting for approval.
fn cancel(msg: &Value, calls: &mut HashMap<Value, AbortHandle>) -> bool {
    if msg.get("id").is_some() || msg["method"] != "notifications/cancelled" {
        return false;
    }
    if let Some(task) = msg["params"]
        .get("requestId")
        .and_then(|id| calls.remove(id))
    {
        task.abort();
    }
    true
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
async fn handle(msg: Value, client: &mut Option<String>) -> Option<Value> {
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
            let who = client.clone();
            // Failures are tool results the model reads (isError), not protocol errors.
            let result = match call(&tool, args, who).await {
                Ok(mut v) if tool.name == "phone_screenshot" && v["jpeg"].is_string() => json!({
                    "content": [{"type":"image","mimeType":"image/jpeg","data":v["jpeg"].take()}],
                    "isError": false,
                }),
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
fn set_client(client: &mut Option<String>, info: &Value) {
    let name = info["title"]
        .as_str()
        .or(info["name"].as_str())
        .map(friendly_name);
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        *client = Some(n);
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
    // Keep the socket inside the timeout so cancellation and timeouts both disconnect the
    // service, even if it stopped accepting connections.
    let limit = tool.wait + Duration::from_secs(10);
    tokio::time::timeout(limit, async {
        let mut c = Client::connect().await.map_err(|_| {
            anyhow!("Tether isn't running on this computer. The user can open the Tether app, or run `tether daemon`, then try again.")
        })?;
        let params = json!({"tool": tool.name, "arguments": arguments, "client": client});
        c.call_slow("agent_call", params).await
    })
    .await
    .map_err(|_| anyhow!("Tether didn't answer within {} seconds. Check the phone before retrying.", limit.as_secs()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(msg: Value) -> Option<Value> {
        handle(msg, &mut None).await
    }

    #[test]
    fn only_a_live_reader_gets_the_grace_period() {
        let (reader, writer) = std::io::pipe().unwrap();
        assert!(!reader_gone(&writer));
        drop(reader);
        assert!(reader_gone(&writer));
    }

    #[tokio::test]
    async fn cancellation_targets_only_the_matching_tool() {
        let mut running = tokio::task::JoinSet::new();
        let mut calls = HashMap::from([
            (json!("1"), running.spawn(std::future::pending::<()>())),
            (json!(1), running.spawn(std::future::pending::<()>())),
        ]);
        let mut msg = json!({"jsonrpc":"2.0", "method":"notifications/cancelled", "params":{"requestId":"1"}});
        assert!(cancel(&msg, &mut calls));
        let cancelled = tokio::time::timeout(Duration::from_secs(1), running.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(cancelled.is_cancelled());
        assert!(cancel(&msg, &mut calls), "late duplicate is harmless");
        assert_eq!(calls.len(), 1);
        assert!(!calls[&json!(1)].is_finished());
        msg["params"]["requestId"] = json!(1);
        msg["id"] = json!(2);
        assert!(!cancel(&msg, &mut calls), "a request is not a notification");
        assert_eq!(calls.len(), 1);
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
