//! `tether mcp` over stdio against a real daemon and the simulated phone: the MCP handshake, the
//! tool list, reading, and a text that Settings > Agents first refuses, then can't ask about, then
//! lets through; plus what happens with no service at all.
mod support;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use support::{start_daemon_configured, Daemon, WAIT};
use tether_core::sim::Result;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout},
};

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    next: u64,
}

impl Mcp {
    fn start(dir: &Path) -> Result<Self> {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tether"))
            .arg("mcp")
            .env("XDG_CONFIG_HOME", dir.join("cfg"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env_remove("FLATPAK_ID")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        Ok(Mcp {
            child,
            stdin,
            lines: BufReader::new(stdout).lines(),
            next: 1,
        })
    }

    async fn send(&mut self, msg: Value) -> Result<()> {
        self.stdin.write_all(format!("{msg}\n").as_bytes()).await?;
        Ok(())
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(line) = self.lines.next_line().await? {
                // Every line on stdout must be a JSON-RPC message.
                let v: Value = serde_json::from_str(&line)
                    .map_err(|e| format!("not JSON on stdout: {line}: {e}"))?;
                assert_eq!(v["jsonrpc"], "2.0", "{v}");
                if v["id"] == id {
                    return Ok(v);
                }
            }
            Err(format!("`tether mcp` closed while waiting for {method}").into())
        })
        .await
        .map_err(|_| format!("`tether mcp` didn't answer {method}"))?
    }

    /// A tool call's result (content, isError, structuredContent).
    async fn tool(&mut self, name: &str, args: Value) -> Result<Value> {
        let r = self
            .rpc("tools/call", json!({"name":name,"arguments":args}))
            .await?;
        assert!(r.get("error").is_none(), "{name}: {r}");
        let result = r["result"].clone();
        eprintln!("{name} -> {result}");
        Ok(result)
    }
}

fn error_text(r: &Value) -> String {
    assert_eq!(r["isError"], true, "expected a refusal: {r}");
    r["content"][0]["text"].as_str().unwrap_or("").to_string()
}

fn ok(r: &Value) -> &Value {
    assert_eq!(r["isError"], false, "expected success: {r}");
    &r["structuredContent"]
}

async fn set(d: &Daemon, changes: Value) -> Result<()> {
    d.call("settings_set", changes).await?;
    Ok(())
}

#[tokio::test]
async fn agents_reach_the_phone_only_as_settings_allow() -> Result<()> {
    // No session bus for the daemon: the Allow/Deny pop-up can't show, so asking means no.
    let no_bus = std::ffi::OsStr::new("unix:path=/nonexistent/tether-test-bus");
    // Clipboard sync on: off would leave the clipboard out of what the phone is told we take.
    let d = start_daemon_configured(
        false,
        &[("DBUS_SESSION_BUS_ADDRESS", no_bus)],
        json!({"clipboard_sync": true}),
    )
    .await?;
    let sim = d.paired().await?;
    let device = json!({"device": sim.identity().device_id});
    d.until("contacts", device.clone(), |v| {
        v.as_array().is_some_and(|a| !a.is_empty())
    })
    .await?;
    d.until("threads", device.clone(), |v| {
        v.as_array().is_some_and(|a| !a.is_empty())
    })
    .await?;

    let mut m = Mcp::start(&d.dir)?;
    let init = m
        .rpc(
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},
                "clientInfo":{"name":"claude-code","version":"9.9"}}),
        )
        .await?;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(init["result"]["serverInfo"]["name"], "tether");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    m.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await?;

    let list = m.rpc("tools/list", json!({})).await?;
    let tools = list["result"]["tools"].as_array().ok_or("no tools")?;
    let find = |n: &str| tools.iter().find(|t| t["name"] == n).cloned();
    let send = find("send_text").ok_or("no send_text")?;
    assert_eq!(send["annotations"]["readOnlyHint"], false);
    assert_eq!(send["annotations"]["openWorldHint"], true);
    assert_eq!(
        find("list_conversations").ok_or("no list_conversations")?["annotations"]["readOnlyHint"],
        true
    );
    for name in [
        "phone_status",
        "recent_notifications",
        "read_conversation",
        "find_contact",
        "get_phone_clipboard",
        "set_phone_clipboard",
        "send_file_to_phone",
        "send_link_to_phone",
        "ring_phone",
        "media_control",
        "list_phone_apps",
        "open_phone_app",
    ] {
        assert!(find(name).is_some(), "{name} missing");
    }

    // Off by default: even the phone's status is refused.
    let r = m.tool("phone_status", json!({})).await?;
    assert!(error_text(&r).contains("Agents are turned off"));

    set(&d, json!({"agents_enabled": true})).await?;
    let r = m.tool("phone_status", json!({})).await?;
    let phone = &ok(&r)["phones"][0];
    assert_eq!(phone["connected"], true);
    assert_eq!(phone["battery"]["percent"], 82);

    // Reading needs its own switch.
    let r = m.tool("list_conversations", json!({"limit": 5})).await?;
    assert!(error_text(&r).contains("Read messages and notifications"));
    set(&d, json!({"agents_read": true})).await?;
    let r = m.tool("list_conversations", json!({"limit": 5})).await?;
    let convs = ok(&r)["conversations"].as_array().ok_or("no list")?.clone();
    assert!(!convs.is_empty() && convs.len() <= 5);
    // The bank's sign-in code stays hidden from reading tools.
    let bank = convs
        .iter()
        .find(|c| c["with"][0]["number"] == "72045")
        .ok_or("no conversation with the bank")?;
    assert!(!bank["last_message"]["text"]
        .as_str()
        .is_some_and(|t| t.contains("482913")));
    let maya = convs
        .iter()
        .find(|c| c["with"][0]["name"] == "Maya Chen")
        .ok_or("no conversation with Maya")?;
    let r = m
        .tool("read_conversation", json!({"thread_id": maya["thread_id"]}))
        .await?;
    assert!(!ok(&r)["messages"]
        .as_array()
        .ok_or("no messages")?
        .is_empty());
    let r = m.tool("find_contact", json!({"query": "maya"})).await?;
    // Contacts keep numbers as digits only (plugins::contacts::normalize).
    assert_eq!(ok(&r)["contacts"][0]["number"], "15555550101");
    let r = m.tool("recent_notifications", json!({})).await?;
    assert!(ok(&r)["notifications"]
        .as_array()
        .is_some_and(|n| n.iter().any(|n| n["app"] == "WhatsApp")));

    // Sending: refused by the switch, then by the pop-up that can't show, then allowed.
    let text = json!({"to": ["Maya Chen"], "message": "agent says hi"});
    let before = sim.received().len();
    let r = m.tool("send_text", text.clone()).await?;
    assert!(error_text(&r).contains("\"Send texts\" is off"));
    set(&d, json!({"agents_send": true})).await?;
    let r = m.tool("send_text", text.clone()).await?;
    assert!(error_text(&r).contains("couldn't ask"), "{r}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !sim.received()[before..]
            .iter()
            .any(|p| p.packet.kind == "kdeconnect.sms.request"),
        "a refused text reached the phone"
    );
    set(&d, json!({"agents_confirm_send": false})).await?;
    let r = m.tool("send_text", text).await?;
    assert!(ok(&r)["message"]
        .as_str()
        .is_some_and(|s| s.contains("Maya Chen")));
    sim.wait_for(
        "kdeconnect.sms.request",
        json!({"messageBody": "agent says hi"}),
        before,
        WAIT,
    )
    .await?;

    // Files and clipboard: off until switched on.
    let r = m
        .tool("set_phone_clipboard", json!({"text": "from agent"}))
        .await?;
    assert!(error_text(&r).contains("Files and clipboard"));
    set(&d, json!({"agents_files": true})).await?;
    let after = sim.received().len();
    ok(&m
        .tool("set_phone_clipboard", json!({"text": "from agent"}))
        .await?);
    sim.wait_for(
        "kdeconnect.clipboard",
        json!({"content": "from agent"}),
        after,
        WAIT,
    )
    .await?;

    // The activity list names tools and outcomes, never what was sent.
    let st = d.call("agents_status", json!({})).await?;
    let activity = st["activity"].as_array().ok_or("no activity")?;
    assert_eq!(activity[0]["tool"], "set_phone_clipboard");
    assert_eq!(activity[0]["client"], "Claude Code");
    let sends: Vec<&str> = activity
        .iter()
        .filter(|e| e["tool"] == "send_text")
        .filter_map(|e| e["outcome"].as_str())
        .collect();
    assert_eq!(sends, ["allowed", "denied", "denied"]);
    assert!(st["setup"]["claude"]
        .as_str()
        .is_some_and(|s| s.starts_with("claude mcp add tether -- ") && s.ends_with(" mcp")));
    let saved = std::fs::read_to_string(d.dir.join("data/tether/agent-activity.json"))?;
    let log = std::fs::read_to_string(d.dir.join("daemon.log"))?;
    for kept in [saved, log] {
        assert!(!kept.contains("agent says hi") && !kept.contains("from agent"));
    }

    // A connection used by an agent can't reach the rest of the API.
    let mut raw = tokio::net::UnixStream::connect(d.dir.join("run/tether/tether.sock")).await?;
    raw.write_all(
        b"{\"id\":1,\"method\":\"agent_call\",\"params\":{\"tool\":\"phone_status\"}}\n{\"id\":2,\"method\":\"settings_set\",\"params\":{\"agents_confirm_send\":false}}\n",
    )
    .await?;
    let mut lines = BufReader::new(raw).lines();
    let refused = tokio::time::timeout(WAIT, async {
        while let Some(l) = lines.next_line().await? {
            let v: Value = serde_json::from_str(&l)?;
            if v["id"] == 2 {
                return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(v);
            }
        }
        Err("closed".into())
    })
    .await
    .map_err(|_| "no answer")??;
    assert!(refused["error"]
        .as_str()
        .is_some_and(|e| e.contains("agent")));

    drop(m.stdin);
    let status = tokio::time::timeout(WAIT, m.child.wait()).await??;
    assert!(
        status.success(),
        "`tether mcp` exits cleanly when stdin closes"
    );
    Ok(())
}

#[tokio::test]
async fn without_the_service_tools_say_so_at_once() -> Result<()> {
    let dir = std::path::PathBuf::from(format!(
        "/tmp/ts-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    std::fs::create_dir_all(dir.join("run"))?;
    let mut m = Mcp::start(&dir)?;
    m.rpc(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{}}),
    )
    .await?;
    let started = std::time::Instant::now();
    let r = m.tool("phone_status", json!({})).await?;
    assert!(error_text(&r).contains("Tether isn't running"));
    assert!(started.elapsed() < Duration::from_secs(5));
    // 2026-07-28 clients skip the handshake.
    let r = m
        .rpc(
            "server/discover",
            json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
                "io.modelcontextprotocol/clientCapabilities":{}}}),
        )
        .await?;
    assert_eq!(r["result"]["supportedVersions"][0], "2026-07-28");
    drop(m);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
