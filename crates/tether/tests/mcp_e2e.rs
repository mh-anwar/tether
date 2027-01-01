//! `tether mcp` over stdio against a real daemon and the simulated phone: the MCP handshake, the
//! tool list, reading, and a text that Settings > Agents first refuses, then can't ask about, then
//! lets through; two-factor codes behind their own switch and the phone's yes; plus what happens
//! with no service at all.
mod support;
use serde_json::{json, Value};
use std::{path::Path, process::Stdio, time::Duration};
use support::{start_daemon_configured, start_daemon_with, Daemon, Desktop, Notifier, WAIT};
use tether_core::sim::{
    screen::{Consent, FakeScreen},
    Result, Simulator,
};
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
        eprintln!("{name} -> isError={}", result["isError"]);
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
        "get_two_factor_code",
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
    // Sign-in codes in texts are readable like any other text (the owner's call, 2026-12-12).
    let bank = convs
        .iter()
        .find(|c| c["with"][0]["number"] == "72045")
        .ok_or("no conversation with the bank")?;
    assert!(bank["last_message"]["text"]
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

    // Chats from other apps: read, found by search next to texts, and answered through the phone.
    let r = m.tool("list_chats", json!({"app": "WhatsApp"})).await?;
    let chat = ok(&r)["chats"][0].clone();
    assert_eq!(
        (&chat["with"], &chat["can_reply"]),
        (&json!("Leo Park"), &json!(true))
    );
    let id = &chat["chat_id"];
    let r = m.tool("read_chat", json!({"chat_id": id})).await?;
    assert_eq!(ok(&r)["messages"][0]["from_me"], false);
    let r = m
        .tool("search_messages", json!({"query": "GAME tonight"}))
        .await?;
    assert_eq!(ok(&r)["messages"][0]["app"], "WhatsApp", "{r}");
    let before = sim.received().len();
    let r = m
        .tool(
            "reply_in_chat",
            json!({"chat_id": id, "message": "On my way"}),
        )
        .await?;
    ok(&r);
    sim.wait_for(
        "kdeconnect.notification.reply",
        json!({"requestReplyId": "reply-leo", "message": "On my way"}),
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

/// MCP's handshake, as a client opens it.
async fn initialize(m: &mut Mcp) -> Result<()> {
    m.rpc(
        "initialize",
        json!({"protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"claude-code","version":"9.9"}}),
    )
    .await?;
    m.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await
}

#[tokio::test]
async fn agents_get_two_factor_codes_only_with_their_switch_and_the_phones_yes() -> Result<()> {
    use tether_core::otp;
    let screen = FakeScreen::start("127.0.0.1:0".parse()?).await?;
    let addr = screen.addr().to_string();
    let none = std::path::Path::new("/nonexistent");
    let d = start_daemon_with(
        false,
        &[
            ("TETHER_SCREEN_ADDR", addr.as_ref()),
            ("TETHER_ADB", none.as_os_str()),
        ],
    )
    .await?;
    let sim = d.paired().await?;
    d.call("screen_pair", json!({"device": sim.identity().device_id}))
        .await?;
    let link = sim
        .wait_for("kdeconnect.share.request", json!({}), 0, WAIT)
        .await?;
    assert!(screen.accept_link(link.packet.body["url"].as_str().unwrap_or("")));
    d.until("codes_status", json!({}), |v| v["connected"] == true)
        .await?;
    let account = |uri: &str| otp::parse_otpauth(uri);
    screen.add_code(account(
        "otpauth://totp/GitHub:octo?secret=JBSWY3DPEHPK3PXP&issuer=GitHub",
    )?);
    screen.add_code(account(
        "otpauth://totp/GitLab:octo?secret=KRSXG5CTMVRXEZLU&issuer=GitLab",
    )?);

    let mut m = Mcp::start(&d.dir)?;
    initialize(&mut m).await?;
    let list = m.rpc("tools/list", json!({})).await?;
    let tool = list["result"]["tools"]
        .as_array()
        .and_then(|t| t.iter().find(|t| t["name"] == "get_two_factor_code"))
        .cloned()
        .ok_or("no get_two_factor_code")?;
    assert_eq!(tool["annotations"]["idempotentHint"], false);
    // Codes come from the one phone with the Tether app; there is no phone to choose.
    assert!(tool["inputSchema"]["properties"].get("phone").is_none());

    // Its own switch, which can be turned off with everything else on.
    set(
        &d,
        json!({"agents_enabled": true, "agents_read": true, "agents_files": true, "agents_codes": false}),
    )
    .await?;
    let github = json!({"account": "github"});
    let r = m.tool("get_two_factor_code", github.clone()).await?;
    assert!(
        error_text(&r).contains("\"Two-factor codes\" is off"),
        "{r}"
    );
    assert!(screen.code_requests().is_empty(), "asked the phone anyway");

    // "Ask on my phone before an agent gets a code": the phone asks; no means no code.
    set(
        &d,
        json!({"agents_codes": true, "agents_codes_confirm": true}),
    )
    .await?;
    screen.set_confirm_answer(false);
    let r = m.tool("get_two_factor_code", github.clone()).await?;
    assert!(error_text(&r).contains("didn't allow this code"), "{r}");
    assert_eq!(screen.code_requests(), ["agent"]);

    // By default (owner's decision, 2026-12-12) the phone doesn't ask: the code comes though the
    // person would have said no.
    set(&d, json!({"agents_codes_confirm": false})).await?;
    let r = m.tool("get_two_factor_code", github).await?;
    let got = ok(&r).clone();
    assert_eq!(got["account"], "GitHub (octo)");
    let code = got["code"].as_str().ok_or("no code")?.to_string();
    assert!(
        code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()),
        "{got}"
    );
    assert!(got["valid_for_seconds"]
        .as_u64()
        .is_some_and(|l| (1..=30).contains(&l)));
    assert!(got.get("next").is_none(), "{got}");
    assert_eq!(screen.code_requests(), ["agent", "agent"]);

    // Unclear names list the accounts instead of guessing.
    let r = m
        .tool("get_two_factor_code", json!({"account": "git"}))
        .await?;
    let e = error_text(&r);
    assert!(
        e.contains("Several accounts match") && e.contains("GitLab (octo)"),
        "{e}"
    );
    let r = m
        .tool("get_two_factor_code", json!({"account": "bank"}))
        .await?;
    assert!(error_text(&r).contains("The accounts: GitHub (octo), GitLab (octo)."));
    assert_eq!(screen.code_requests().len(), 2, "a guess reached the phone");

    // The activity list says a code was given or refused, never which; nothing keeps the code.
    let st = d.call("agents_status", json!({})).await?;
    let outcomes: Vec<&str> = st["activity"]
        .as_array()
        .ok_or("no activity")?
        .iter()
        .filter(|e| e["tool"] == "get_two_factor_code")
        .filter_map(|e| e["outcome"].as_str())
        .collect();
    assert_eq!(
        outcomes,
        ["failed", "failed", "allowed", "denied", "denied"]
    );
    let saved = std::fs::read_to_string(d.dir.join("data/tether/agent-activity.json"))?;
    assert!(
        !saved.contains("octo") && !saved.contains("bank"),
        "the activity file names accounts: {saved}"
    );
    let log = std::fs::read_to_string(d.dir.join("daemon.log"))?;
    // As a number of its own: the same six digits can turn up inside a timestamp.
    let shows = |text: &str| {
        text.match_indices(&code).any(|(i, _)| {
            let digit = |b: Option<&u8>| b.is_some_and(u8::is_ascii_digit);
            !digit(i.checked_sub(1).and_then(|j| text.as_bytes().get(j)))
                && !digit(text.as_bytes().get(i + code.len()))
        })
    };
    assert!(!shows(&saved) && !shows(&log));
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

fn stand_in(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testing/apps")
        .join(name)
}

/// `tether-adb` as an agent on the server would run it: whether it worked, and all it printed.
async fn on_server(fake: &std::path::Path) -> Result<(bool, String)> {
    let home = fake.join("server");
    let out = tokio::process::Command::new(home.join(".local/bin/tether-adb"))
        .arg("devices")
        .env("HOME", &home)
        .env("FAKE_APPS_DIR", fake)
        .env(
            "PATH",
            format!("{}:{}", stand_in("").display(), std::env::var("PATH")?),
        )
        .output()
        .await?;
    let text = [out.stdout, out.stderr].concat();
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    ))
}

#[tokio::test]
async fn agents_debug_the_phone_here_and_from_a_server() -> Result<()> {
    let dir = tempfile_dir()?;
    let (adb, ssh) = (stand_in("adb"), stand_in("ssh"));
    let d = start_daemon_with(
        false,
        &[
            ("FAKE_APPS_DIR", dir.as_os_str()),
            ("TETHER_ADB", adb.as_os_str()),
            ("TETHER_SSH", ssh.as_os_str()),
        ],
    )
    .await?;
    let mut m = Mcp::start(&d.dir)?;
    initialize(&mut m).await?;

    // Its own switch: everything else on doesn't open it.
    set(
        &d,
        json!({"agents_enabled": true, "agents_read": true, "agents_send": true, "agents_files": true}),
    )
    .await?;
    let r = m.tool("debug_phone", json!({})).await?;
    assert!(error_text(&r).contains("\"Debug my phone\" is off"), "{r}");
    set(&d, json!({"agents_debug": true})).await?;
    let r = m.tool("debug_phone", json!({})).await?;
    assert!(error_text(&r).contains("isn't paired for wireless debugging"));

    d.call(
        "apps_pair_code",
        json!({"address": "127.0.0.1:41234", "code": "123456"}),
    )
    .await?;
    d.until("apps_status", json!({}), |s| !s["device"].is_null())
        .await?;
    let r = m.tool("debug_phone", json!({})).await?;
    let got = ok(&r);
    assert_eq!(got["serial"], "127.0.0.1:37199");
    assert_eq!(got["android"], "15");
    assert_eq!(got["adb"], json!(adb));

    // A server's name can't smuggle in an ssh option, and nothing connects until one is given.
    assert!(d
        .call("settings_set", json!({"debug_server": "-oProxyCommand=x"}))
        .await
        .is_err());
    assert!(!dir.join("ssh.log").exists());
    set(&d, json!({"debug_server": "me@server"})).await?;
    d.until("agents_status", json!({}), |s| s["debug"]["phone"] == true)
        .await?;
    let (worked, said) = on_server(&dir).await?;
    assert!(worked && said.contains("127.0.0.1:37199"), "{said}");

    // Turning the switch off cuts the server off at once, and it is told why.
    set(&d, json!({"agents_debug": false})).await?;
    let mut last = String::new();
    for _ in 0..50 {
        let (worked, said) = on_server(&dir).await?;
        last = said;
        if !worked {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(last.contains("no link to the computer"), "{last}");
    let st = d.call("agents_status", json!({})).await?;
    assert_eq!(st["debug"]["state"], "off");

    // A refused key reads as a sentence.
    std::fs::write(
        dir.join("sshfail"),
        "me@server: Permission denied (publickey).\n",
    )?;
    set(&d, json!({"agents_debug": true})).await?;
    let st = d
        .until("agents_status", json!({}), |s| {
            s["debug"]["state"] == "failed"
        })
        .await?;
    assert_eq!(
        st["debug"]["error"],
        "me@server didn't accept this computer's SSH key."
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

fn tempfile_dir() -> Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("tether-debug-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn screen_agent(
    consent: Consent,
) -> Result<(Daemon, Mcp, FakeScreen, Simulator, std::path::PathBuf)> {
    let screen = FakeScreen::start("127.0.0.1:0".parse()?).await?;
    screen.set_consent(consent);
    let addr = screen.addr().to_string();
    let window = tempfile_dir()?;
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/screen/window");
    let d = start_daemon_configured(
        false,
        &[
            ("TETHER_SCREEN_ADDR", addr.as_ref()),
            ("TETHER_TEST_SCREEN_POKE_MS", "100".as_ref()),
            ("TETHER_APP_BIN", bin.as_os_str()),
            ("FAKE_WINDOW_DIR", window.as_os_str()),
            ("TETHER_ADB", "/nonexistent".as_ref()),
            ("TETHER_SCRCPY", "/nonexistent".as_ref()),
        ],
        json!({"agents_enabled": true}),
    )
    .await?;
    let sim = d.paired().await?;
    d.call("screen_pair", json!({"device": sim.identity().device_id}))
        .await?;
    let link = sim
        .wait_for("kdeconnect.share.request", json!({}), 0, WAIT)
        .await?;
    assert!(screen.accept_link(link.packet.body["url"].as_str().unwrap_or("")));
    d.until("apps_status", json!({}), |s| {
        s["screen"]["connected"] == true
    })
    .await?;
    let mut m = Mcp::start(&d.dir)?;
    initialize(&mut m).await?;
    Ok((d, m, screen, sim, window))
}

#[tokio::test]
async fn screen_tools_wait_for_consent_and_never_replay_input() -> Result<()> {
    let (d, mut m, screen, _sim, window) = screen_agent(Consent::Wait).await?;
    set(&d, json!({"agents_screen":true})).await?;
    let shot = "phone_screenshot";
    assert_eq!(ok(&m.tool(shot, json!({})).await?)["waiting"], true);
    d.until("apps_status", json!({}), |s| {
        s["screen"]["sharing"] == "asking"
    })
    .await?;
    let tap = json!({"x":0.1,"y":0.2});
    assert!(error_text(&m.tool("phone_tap", tap.clone()).await?).contains("is off"));
    set(&d, json!({"agents_input":true})).await?;
    assert_eq!(
        ok(&m.tool("phone_tap", tap.clone()).await?)["waiting"],
        true
    );
    screen.grant();
    let image = tokio::time::timeout(WAIT, async {
        loop {
            let r = m.tool(shot, json!({})).await?;
            if ok(&r)["waiting"] != true {
                break Result::Ok(r);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await??;
    assert!(image.get("structuredContent").is_none());
    let part = &image["content"][0];
    assert_eq!(part["type"], "image");
    assert_eq!(part["mimeType"], "image/jpeg");
    let data = part["data"].as_str().ok_or("missing image")?;
    assert!(data.starts_with("/9j/"));
    assert!(screen.input().is_empty());
    // The window accepts other keys too, but this tool only offers Back and Home.
    assert!(
        error_text(&m.tool("phone_key", json!({"key":"enter"})).await?).contains("back or home")
    );
    for (tool, args) in [
        ("phone_tap", tap.clone()),
        ("phone_swipe", json!({"x1":0.2,"y1":0.3,"x2":0.4,"y2":0.5})),
        ("phone_type", json!({"text":"sample draft"})),
        ("phone_key", json!({"key":"back"})),
        ("phone_key", json!({"key":"home"})),
    ] {
        assert_eq!(ok(&m.tool(tool, args).await?)["sent"], true);
    }
    tokio::time::timeout(WAIT, async {
        while screen.input().len() < 5 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert_eq!(
        screen.input(),
        [
            json!({"type":"tap","x":0.1,"y":0.2}),
            json!({"type":"swipe","x1":0.2,"y1":0.3,"x2":0.4,"y2":0.5,"ms":300}),
            json!({"type":"text","text":"sample draft"}),
            json!({"type":"key","key":"back"}),
            json!({"type":"key","key":"home"}),
        ]
    );
    let saved = std::fs::read_to_string(d.dir.join("data/tether/agent-activity.json"))?;
    assert!(!saved.contains("sample draft") && !saved.contains(data));
    set(&d, json!({"agents_input":false})).await?;
    assert!(error_text(&m.tool("phone_tap", tap).await?).contains("is off"));
    screen.stop_sharing();
    d.until("apps_status", json!({}), |s| {
        s["screen"]["sharing"] == "stopped"
    })
    .await?;
    assert!(error_text(&m.tool(shot, json!({})).await?).contains("stopped"));
    drop(d);
    std::fs::remove_dir_all(window)?;
    Ok(())
}

#[tokio::test]
async fn hands_free_controls_use_the_paired_companion_and_respect_screen_consent() -> Result<()> {
    let (d, mut m, screen, sim, window) = screen_agent(Consent::Deny).await?;
    for tool in [
        "phone_screenshot",
        "phone_tap",
        "phone_swipe",
        "phone_type",
        "phone_key",
        "list_phone_apps",
        "open_phone_app",
        "media_control",
        "ring_phone",
    ] {
        assert!(error_text(&m.tool(tool, json!({})).await?).contains("is off"));
    }
    set(&d, json!({"agents_apps": true})).await?;
    let list = m.tool("list_phone_apps", json!({})).await?;
    assert_eq!(
        ok(&list)["apps"][1],
        json!({"name":"Maps", "package":"org.example.maps"})
    );
    assert!(
        error_text(&m.tool("open_phone_app", json!({"app":"Ma"})).await?).contains("exact name")
    );
    assert!(screen.launched().is_empty());
    ok(&m.tool("open_phone_app", json!({"app":"Maps"})).await?);
    d.until("apps_status", json!({}), |s| {
        s["screen"]["sharing"] == "denied"
    })
    .await?;
    assert_eq!(screen.launched(), ["org.example.maps"]);
    assert!(!screen.sharing() && screen.input().is_empty());
    set(&d, json!({"agents_apps": false, "agents_media": true})).await?;
    assert!(error_text(&m.tool("list_phone_apps", json!({})).await?).contains("is off"));
    for (args, sent) in [
        (
            json!({"action":"set_volume","volume":23}),
            json!({"setVolume":23}),
        ),
        (
            json!({"action":"seek","position_ms":2500}),
            json!({"SetPosition":2500}),
        ),
        (json!({"action":"stop"}), json!({"action":"Stop"})),
    ] {
        let before = sim.received().len();
        ok(&m.tool("media_control", args).await?);
        sim.wait_for("kdeconnect.mpris.request", sent, before, WAIT)
            .await?;
    }
    assert!(error_text(&m.tool("ring_phone", json!({})).await?).contains("is off"));
    set(&d, json!({"agents_ring": true})).await?;
    let before = sim.received().len();
    ok(&m.tool("ring_phone", json!({})).await?);
    sim.wait_for("kdeconnect.findmyphone.request", json!({}), before, WAIT)
        .await?;
    drop(d);
    std::fs::remove_dir_all(window)?;
    Ok(())
}

#[tokio::test]
async fn hands_free_app_window_stays_on_the_selected_device() -> Result<()> {
    let dir = tempfile_dir()?;
    std::fs::write(dir.join("paired"), "")?;
    std::fs::write(dir.join("connected"), "")?;
    let (adb, scrcpy) = (stand_in("adb"), stand_in("scrcpy"));
    let d = start_daemon_configured(
        false,
        &[
            ("FAKE_APPS_DIR", dir.as_os_str()),
            ("TETHER_ADB", adb.as_os_str()),
            ("TETHER_SCRCPY", scrcpy.as_os_str()),
            ("TETHER_TEST_SCRCPY_WAIT_MS", "150".as_ref()),
        ],
        json!({"agents_enabled": true, "agents_apps": true}),
    )
    .await?;
    let sim = d.paired().await?;
    let mut m = Mcp::start(&d.dir)?;
    initialize(&mut m).await?;
    let r = m
        .tool(
            "open_phone_app",
            json!({"app":"Clock","phone":"Another phone"}),
        )
        .await?;
    assert_eq!(r["isError"], true);
    let r = m
        .tool(
            "open_phone_app",
            json!({"app":"Clock","phone":sim.identity().device_id}),
        )
        .await?;
    ok(&r);
    let calls = std::fs::read_to_string(dir.join("calls.log"))?;
    let launches = calls
        .lines()
        .filter(|s| s.contains("--start-app="))
        .collect::<Vec<_>>();
    assert_eq!(launches.len(), 1);
    assert!(
        launches[0].contains("-s 127.0.0.1:37199")
            && launches[0].contains("--start-app=com.sec.android.app.clockpackage")
    );
    drop(d);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// A late Allow must have no effect, even if access was already turned back on.
#[tokio::test]
async fn pending_agent_approval_ends_on_revoke_cancel_disconnect_or_shutdown() -> Result<()> {
    let Some(desktop) = Desktop::start(Notifier::Works).await? else {
        return Ok(());
    };
    let d = start_daemon_configured(
        false,
        &[("DBUS_SESSION_BUS_ADDRESS", desktop.address.as_ref())],
        json!({"agents_enabled": true, "agents_send": true}),
    )
    .await?;
    let sim = d.paired().await?;
    for (i, cause) in [
        "agents_send",
        "agents_enabled",
        "cancel",
        "disconnect",
        "shutdown",
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = Mcp::start(&d.dir)?;
        initialize(&mut m).await?;
        let skip = desktop.count();
        m.send(json!({"jsonrpc":"2.0","id":"outgoing","method":"tools/call",
            "params":{"name":"send_text","arguments":{"to":["+15550100"],"message":"Do not send"}}})).await?;
        let question = desktop
            .pop_up(skip, |p| p.summary.contains("wants to send a text"))
            .await?;
        // Changing an unrelated switch must not dismiss a legitimate question.
        set(&d, json!({"agents_media": i % 2 == 0})).await?;
        assert_eq!(d.call("agents_status", json!({})).await?["pending"], 1);
        match cause {
            "cancel" => {
                m.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"outgoing"}})).await?;
                assert!(m.rpc("ping", json!({})).await?["result"].is_object());
            }
            "disconnect" => {
                m.child.kill().await?;
            }
            _ => {
                if cause == "shutdown" {
                    d.call("shutdown", json!({})).await?;
                } else {
                    set(&d, json!({(cause):false})).await?;
                    set(&d, json!({(cause):true})).await?;
                    desktop.click(question.id, "allow").await?;
                }
                let line = tokio::time::timeout(Duration::from_secs(3), m.lines.next_line())
                    .await??
                    .ok_or("agent disconnected")?;
                let reply: Value = serde_json::from_str(&line)?;
                assert_eq!(reply["id"], "outgoing");
                assert!(
                    error_text(&reply["result"]).contains("cancelled"),
                    "{reply}"
                );
            }
        }
        if cause != "shutdown" {
            let status = d
                .until("agents_status", json!({}), |s| {
                    s["pending"] == 0 && s["activity"].as_array().is_some_and(|a| a.len() == i + 1)
                })
                .await?;
            assert_eq!(status["activity"][0]["outcome"], "cancelled");
            assert!(!status.to_string().contains("Do not send"));
            desktop.click(question.id, "allow").await?;
        }
    }
    assert!(!sim
        .received()
        .iter()
        .any(|p| p.packet.kind == "kdeconnect.sms.request"));
    Ok(())
}

/// The Allow/Deny pop-up on a desktop that has one.
#[tokio::test]
async fn a_person_allows_or_denies_a_text_on_the_desktop() -> Result<()> {
    let Some(desktop) = Desktop::start(Notifier::Works).await? else {
        return Ok(());
    };
    let d = start_daemon_configured(
        false,
        &[("DBUS_SESSION_BUS_ADDRESS", desktop.address.as_ref())],
        json!({"agents_enabled": true, "agents_send": true}),
    )
    .await?;
    let sim = d.paired().await?;
    let mut m = Mcp::start(&d.dir)?;
    initialize(&mut m).await?;
    let long = format!("Dinner at eight?{}", " and more".repeat(100));
    for (body, button) in [("no thanks", "deny"), (long.as_str(), "allow")] {
        let (skip, before) = (desktop.count(), sim.received().len());
        let text = json!({"to": ["+15550100"], "message": body});
        let answer = async {
            let p = desktop
                .pop_up(skip, |p| p.summary == "Claude Code wants to send a text")
                .await?;
            assert_eq!(p.actions, ["allow", "Allow", "deny", "Deny"]);
            assert!(p.body.contains("+15550100") && p.body.contains(&body[..9]));
            if body.len() > 300 {
                assert!(
                    p.body.contains("616 more characters"),
                    "the pop-up hides text without saying how much: {}",
                    p.body
                );
            }
            // Until it is heard: the service starts listening once the pop-up is up.
            loop {
                desktop.click(p.id, button).await?;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let r = tokio::select! {
            r = m.tool("send_text", text) => r?,
            e = answer => return e,
        };
        if button == "allow" {
            ok(&r);
            sim.wait_for(
                "kdeconnect.sms.request",
                json!({"messageBody": body}),
                before,
                WAIT,
            )
            .await?;
        } else {
            assert!(error_text(&r).contains("denied sending this text"), "{r}");
        }
    }
    let sent = sim
        .received()
        .iter()
        .filter(|p| p.packet.kind == "kdeconnect.sms.request")
        .count();
    assert_eq!(sent, 1, "the denied text went out");
    Ok(())
}

/// A frozen notification server counts as no pop-up at once, and neither it nor a question nobody
/// answered keeps the service from stopping.
#[tokio::test]
async fn an_unanswered_question_does_not_keep_the_service_running() -> Result<()> {
    for kind in [Notifier::Works, Notifier::Hangs] {
        let Some(desktop) = Desktop::start(kind).await? else {
            return Ok(());
        };
        let mut d = start_daemon_configured(
            false,
            &[("DBUS_SESSION_BUS_ADDRESS", desktop.address.as_ref())],
            json!({"agents_enabled": true, "agents_send": true, "mirror_notifications": true}),
        )
        .await?;
        let _sim = d.paired().await?;
        let mut m = Mcp::start(&d.dir)?;
        initialize(&mut m).await?;
        // One of the phone's notifications is waiting on the desktop too.
        desktop.pop_up(0, |_| true).await?;
        let skip = desktop.count();
        let text = json!({"to": ["+15550100"], "message": "hello"});
        if kind == Notifier::Hangs {
            let r = m.tool("send_text", text).await?;
            assert!(error_text(&r).contains("couldn't ask"), "{r}");
        } else {
            m.send(json!({"jsonrpc":"2.0","id":99,"method":"tools/call",
                "params":{"name":"send_text","arguments":text}}))
                .await?;
            desktop
                .pop_up(skip, |p| p.summary.contains("wants to send a text"))
                .await?;
        }
        d.terminate()?;
        let status = d.exited(Duration::from_secs(4)).await;
        assert!(status.is_some_and(|s| s.success()), "{status:?}");
    }
    Ok(())
}

/// `agent_call` is one API method for every tool, so the switches in Settings > Features have to
/// hold for each tool.
#[tokio::test]
async fn tools_of_features_turned_off_say_so() -> Result<()> {
    let dir = tempfile_dir()?;
    std::fs::write(dir.join("paired"), "")?;
    std::fs::write(dir.join("connected"), "")?;
    let (adb, scrcpy) = (stand_in("adb"), stand_in("scrcpy"));
    let d = start_daemon_configured(
        false,
        &[
            ("FAKE_APPS_DIR", dir.as_os_str()),
            ("TETHER_ADB", adb.as_os_str()),
            ("TETHER_SCRCPY", scrcpy.as_os_str()),
        ],
        json!({"agents_enabled": true, "agents_read": true, "agents_send": true, "agents_debug": true,
            "agents_confirm_send": false, "agents_apps": true, "agents_media": true, "agents_screen":true, "agents_input":true,
            "features": {"apps": false, "media": false, "codes": false, "messages": false, "notifications": false}}),
    )
    .await?;
    // paired() waits for a media request that this daemon must never make.
    let sim = d.sim().await?;
    sim.pair().await?;
    d.pair_state(&sim, "requested_by_peer").await?;
    d.device_call(&sim, "accept", json!({})).await?;
    d.pair_state(&sim, "paired").await?;
    let mut m = Mcp::start(&d.dir)?;
    initialize(&mut m).await?;
    for (tool, args, feature) in [
        ("media_control", json!({"action": "play"}), "Media control"),
        ("list_phone_apps", json!({}), "Phone apps"),
        ("open_phone_app", json!({"app": "Clock"}), "Phone apps"),
        ("debug_phone", json!({}), "Phone apps"),
        ("phone_screenshot", json!({}), "Phone apps"),
        ("phone_key", json!({"key":"home"}), "Phone apps"),
        (
            "get_two_factor_code",
            json!({"account": "x"}),
            "Two-factor codes",
        ),
        ("list_conversations", json!({}), "Messages"),
        (
            "send_text",
            json!({"to": ["+15550100"], "message": "x"}),
            "Messages",
        ),
        ("recent_notifications", json!({}), "Notifications"),
    ] {
        let r = m.tool(tool, args).await?;
        let e = error_text(&r);
        assert!(
            e.contains(&format!("\"{feature}\" is turned off")),
            "{tool}: {e}"
        );
    }
    let calls = std::fs::read_to_string(dir.join("calls.log")).unwrap_or_default();
    assert!(!calls.contains("scrcpy"), "{calls}");
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// The connection an agent's tool call came in on carries its answer and nothing else: events hold
/// texts and notifications whatever the agent may read.
#[tokio::test]
async fn an_agents_connection_gets_no_events() -> Result<()> {
    let d = start_daemon_configured(false, &[], json!({"agents_enabled": true})).await?;
    let sim = d.paired().await?;
    let mut raw = tokio::net::UnixStream::connect(d.dir.join("run/tether/tether.sock")).await?;
    raw.write_all(b"{\"id\":1,\"method\":\"agent_call\",\"params\":{\"tool\":\"phone_status\"}}\n")
        .await?;
    let mut lines = BufReader::new(raw).lines();
    loop {
        let l = tokio::time::timeout(WAIT, lines.next_line()).await??;
        let v: Value = serde_json::from_str(&l.ok_or("closed")?)?;
        if v["id"] == 1 {
            break;
        }
    }
    sim.send(tether_core::Packet::new(
        "kdeconnect.notification",
        json!({"id": "n9", "appName": "Bank", "title": "Your code", "text": "553311", "isClearable": true}),
    ))
    .await?;
    d.until(
        "device_data",
        json!({"device": sim.identity().device_id}),
        |v| v["notifications"]["n9"].is_object(),
    )
    .await?;
    let more = tokio::time::timeout(Duration::from_millis(300), lines.next_line()).await;
    assert!(more.is_err(), "an agent's connection got {more:?}");
    Ok(())
}

#[tokio::test]
async fn a_line_that_is_not_text_does_not_end_the_server() -> Result<()> {
    let dir = tempfile_dir()?;
    let mut m = Mcp::start(&dir)?;
    m.stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"x\":\"\xff\xfe\"}\n")
        .await?;
    initialize(&mut m).await?;
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
