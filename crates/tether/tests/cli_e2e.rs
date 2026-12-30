//! The `tether` command line against a real daemon on private folders and the simulated phone:
//! what it prints, its exit codes and its error paths (no service, no phone, phone away, two
//! phones), plus the local API's handling of bad requests.
mod support;
use serde_json::{json, Value};
use std::time::Duration;
use support::{start_daemon, Daemon, WAIT};
use tether_core::sim::{Result, Simulator};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Runs `tether` with the daemon's folders, so it finds that daemon's socket.
async fn cli_in(dir: &std::path::Path, args: &[&str]) -> Result<Out> {
    let out = tokio::time::timeout(
        Duration::from_secs(40),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_tether"))
            .args(args)
            .env("XDG_CONFIG_HOME", dir.join("cfg"))
            .env("XDG_DATA_HOME", dir.join("data"))
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("XDG_STATE_HOME", dir.join("state"))
            .env_remove("FLATPAK_ID")
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| format!("`tether {}` hung", args.join(" ")))??;
    let o = Out {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    };
    eprintln!(
        "$ tether {}\n{}{}(exit ok: {})",
        args.join(" "),
        o.stdout,
        o.stderr,
        o.ok
    );
    // Errors are one readable line, never anyhow's debug listing.
    assert!(!o.stderr.contains("Caused by"), "{}", o.stderr);
    Ok(o)
}

async fn cli(d: &Daemon, args: &[&str]) -> Result<Out> {
    cli_in(&d.dir, args).await
}

async fn ok(d: &Daemon, args: &[&str]) -> Result<String> {
    let o = cli(d, args).await?;
    assert!(o.ok, "`tether {}` failed: {}", args.join(" "), o.stderr);
    Ok(o.stdout)
}

async fn fails(d: &Daemon, args: &[&str]) -> Result<String> {
    let o = cli(d, args).await?;
    assert!(
        !o.ok,
        "`tether {}` should fail: {}",
        args.join(" "),
        o.stdout
    );
    Ok(o.stderr)
}

/// Retries a command until its output passes, for data the phone sends a moment after pairing.
async fn until_out(d: &Daemon, args: &[&str], check: impl Fn(&str) -> bool) -> Result<String> {
    for _ in 0..200 {
        let o = cli(d, args).await?;
        if o.ok && check(&o.stdout) {
            return Ok(o.stdout);
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    Err(format!("`tether {}` never gave the expected output", args.join(" ")).into())
}

#[tokio::test]
async fn cli_without_a_service() -> Result<()> {
    let dir = std::env::temp_dir().join(format!(
        "tether-cli-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    std::fs::create_dir_all(dir.join("run"))?;
    for args in [&["status"][..], &["devices"], &["ping"], &["call"]] {
        let o = cli_in(&dir, args).await?;
        assert!(!o.ok);
        assert_eq!(
            o.stderr.trim(),
            "Tether isn't running. Start it with `tether daemon`."
        );
    }
    // A socket file left by a crash is refused the same way.
    std::fs::create_dir_all(dir.join("run/tether"))?;
    drop(std::os::unix::net::UnixListener::bind(
        dir.join("run/tether/tether.sock"),
    )?);
    let o = cli_in(&dir, &["status"]).await?;
    assert!(!o.ok && o.stderr.contains("isn't running"));
    // Commands that need no service still work.
    let o = cli_in(&dir, &["log"]).await?;
    assert!(o.ok && o.stdout.trim().ends_with("state/tether/tether.log"));
    let o = cli_in(&dir, &["--help"]).await?;
    assert!(o.ok && o.stdout.contains("tether.log"));
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}

#[tokio::test]
async fn cli_main_commands_with_one_phone() -> Result<()> {
    // `tether clip` needs the clipboard on (the test default turns it off).
    let d = support::start_daemon_configured(false, &[], json!({"clipboard_sync": true})).await?;
    assert!(ok(&d, &["devices"]).await?.contains("No phones found yet"));
    assert!(fails(&d, &["status"])
        .await?
        .contains("No phones found yet"));

    let sim = d.sim().await?;
    let id = sim.identity().device_id.clone();
    assert!(fails(&d, &["ping"])
        .await?
        .contains("No phone is paired yet"));
    assert!(fails(&d, &["accept"])
        .await?
        .contains("No phone is asking to pair"));
    sim.pair().await?;
    d.pair_state(&sim, "requested_by_peer").await?;
    assert!(fails(&d, &["pair"])
        .await?
        .contains("already asking to pair"));
    assert_eq!(ok(&d, &["accept"]).await?.trim(), "Paired.");
    d.pair_state(&sim, "paired").await?;
    assert!(ok(&d, &["pair"])
        .await?
        .contains("Already paired with Galaxy S24"));

    let listed = ok(&d, &["devices"]).await?;
    assert!(listed.contains(&id) && listed.contains("paired, connected"));
    let v: Value = serde_json::from_str(&ok(&d, &["devices", "--json"]).await?)?;
    assert_eq!(v["devices"][0]["id"], json!(id));
    assert!(v["computer"]["id"].is_string());

    let status = until_out(&d, &["status"], |s| s.contains("Battery: 82%")).await?;
    assert!(status.starts_with("Galaxy S24: connected"));
    let v: Value = serde_json::from_str(&ok(&d, &["status", "--json"]).await?)?;
    assert_eq!(v["battery"]["charge"], 82);
    assert_eq!(v["connected"], true);

    let threads = until_out(&d, &["threads"], |s| !s.contains("No conversations")).await?;
    let tid = threads
        .split_whitespace()
        .next()
        .ok_or("no thread listed")?
        .to_string();
    let v: Value = serde_json::from_str(&ok(&d, &["threads", "--json"]).await?)?;
    assert!(v.as_array().is_some_and(|a| !a.is_empty()));
    let thread = ok(&d, &["thread", &tid]).await?;
    assert!(thread.contains("You: ") || thread.contains("Them: "));
    let v: Value = serde_json::from_str(&ok(&d, &["thread", &tid, "--json"]).await?)?;
    assert!(v.as_array().is_some_and(|a| !a.is_empty()));
    assert!(fails(&d, &["thread", "987654"])
        .await?
        .contains("No messages in conversation 987654"));

    let seen = sim.received().len();
    assert_eq!(ok(&d, &["ping"]).await?.trim(), "Ping sent.");
    sim.wait_for("kdeconnect.ping", json!({}), seen, WAIT)
        .await?;
    assert!(ok(&d, &["ring"]).await?.contains("Ringing"));
    assert!(ok(&d, &["clip", "from the cli"]).await?.contains("Copied"));
    sim.wait_for(
        "kdeconnect.clipboard",
        json!({"content":"from the cli"}),
        seen,
        WAIT,
    )
    .await?;
    assert!(ok(&d, &["sms", "--to", "+15550100", "hi there"])
        .await?
        .contains("Handed to the phone"));
    sim.wait_for(
        "kdeconnect.sms.request",
        json!({"messageBody":"hi there"}),
        seen,
        WAIT,
    )
    .await?;
    assert!(fails(&d, &["sms", "--to", "+15550100", "  "])
        .await?
        .contains("Write a message"));
    assert!(fails(&d, &["type", ""]).await?.contains("Give the text"));
    assert!(ok(&d, &["share", "https://example.org"])
        .await?
        .contains("Link sent"));
    assert!(fails(&d, &["share", "/no/such/file"])
        .await?
        .contains("Can't find /no/such/file."));
    assert!(fails(&d, &["share", "/tmp"])
        .await?
        .contains("isn't a file"));
    let file = d.dir.join("note.txt");
    std::fs::write(&file, b"hello phone")?;
    assert!(ok(&d, &["share", &file.to_string_lossy()])
        .await?
        .contains("Sent 11 bytes."));

    let media = until_out(&d, &["media"], |s| s.contains(':')).await?;
    assert!(media.contains("playing") || media.contains("paused"));
    assert!(ok(&d, &["media", "next"]).await?.starts_with("Skipped"));

    assert!(fails(&d, &["-d", "Pixel", "ping"])
        .await?
        .contains("No phone matches \"Pixel\""));
    assert!(ok(&d, &["-d", "galaxy", "ping"])
        .await?
        .contains("Ping sent"));
    assert!(ok(&d, &["-d", &id[..6], "ping"])
        .await?
        .contains("Ping sent"));
    assert!(fails(&d, &["connect", "not-an-address"])
        .await?
        .contains("isn't an address"));
    assert!(ok(&d, &["connect", "127.0.0.1:1"])
        .await?
        .contains("Contacting"));
    assert!(fails(&d, &["call", "keys"])
        .await?
        .contains("Give the keys"));
    // A usage mistake is clap's (exit 2), with its own help.
    let o = cli(&d, &["sms", "hello"]).await?;
    assert!(!o.ok && o.stderr.contains("--to"));

    // Phone away: actions fail at once with a plain reason; saved data is still shown.
    sim.disconnect();
    d.until("devices", json!({}), |v| v[0]["connected"] == false)
        .await?;
    let err = fails(&d, &["ping"]).await?;
    assert!(err.contains("The phone isn't connected"), "{err}");
    assert!(ok(&d, &["status"]).await?.contains("away"));
    let thread = ok(&d, &["thread", &tid]).await?;
    assert!(thread.contains("The phone is away"));

    sim.reconnect().await?;
    d.until("devices", json!({}), |v| v[0]["connected"] == true)
        .await?;
    assert!(ok(&d, &["unpair"]).await?.contains("Forgotten"));
    d.pair_state(&sim, "unpaired").await?;
    Ok(())
}

#[tokio::test]
async fn cli_with_two_phones() -> Result<()> {
    let d = start_daemon().await?;
    let a = d.paired().await?;
    let b = Simulator::new(d.dir.join("phone2")).await?;
    b.connect(([127, 0, 0, 1], d.port).into()).await?;
    d.pair_state(&b, "unpaired").await?;
    // One paired, one not: commands pick the paired one, `pair` the other.
    assert!(ok(&d, &["ping"]).await?.contains("Ping sent"));
    assert!(ok(&d, &["pair"]).await?.contains("Pairing request sent"));
    d.pair_state(&b, "requested_by_us").await?;
    b.accept().await?;
    d.pair_state(&b, "paired").await?;
    let err = fails(&d, &["ping"]).await?;
    assert!(err.contains("More than one phone fits") && err.contains("--device"));
    // Both simulated phones have the same name, so the name alone is ambiguous too.
    let err = fails(&d, &["-d", "Galaxy S24", "ping"]).await?;
    assert!(err.contains("fits more than one phone"), "{err}");
    let (ida, idb) = (&a.identity().device_id, &b.identity().device_id);
    let seen = b.received().len();
    assert!(ok(&d, &["-d", idb, "ping"]).await?.contains("Ping sent"));
    b.wait_for("kdeconnect.ping", json!({}), seen, WAIT).await?;
    let prefix = (1..ida.len())
        .map(|n| &ida[..n])
        .find(|p| !idb.starts_with(p))
        .ok_or("ids share every prefix")?;
    assert!(ok(&d, &["-d", prefix, "ring"]).await?.contains("Ringing"));
    Ok(())
}

/// Sends raw lines and reads replies on one connection, skipping pushed events.
async fn raw(d: &Daemon, lines: &[&[u8]], replies: usize) -> Result<Vec<Value>> {
    let mut s = tokio::net::UnixStream::connect(d.dir.join("run/tether/tether.sock")).await?;
    for l in lines {
        s.write_all(l).await?;
    }
    let mut reader = BufReader::new(s).lines();
    let mut out = vec![];
    while out.len() < replies {
        let line = tokio::time::timeout(WAIT, reader.next_line())
            .await??
            .ok_or("API closed")?;
        let v: Value = serde_json::from_str(&line)?;
        if v.get("event").is_none() {
            out.push(v);
        }
    }
    Ok(out)
}

#[tokio::test]
async fn api_answers_bad_requests() -> Result<()> {
    let d = start_daemon().await?;
    let replies = raw(
        &d,
        &[
            b"{not json\n",
            b"\n",
            b"[1,2]\n",
            b"{\"id\":7,\"method\":5}\n",
            b"{\"id\":8,\"method\":\"devices\",\"params\":3}\n",
            b"{\"id\":9,\"method\":\"no_such_thing\"}\n",
            b"{\"id\":\"ten\",\"method\":\"identity\"}\n",
            b"{\"id\":11,\"method\":\"ping\",\"params\":{}}\n",
            b"{\"id\":12,\"method\":\"thread\",\"params\":{\"device\":\"x\",\"thread_id\":\"5\"}}\n",
            b"{\"id\":13,\"method\":\"ping\",\"params\":{\"device\":\"nobody\"}}\n",
        ],
        9,
    )
    .await?;
    let by_id = |id: Value| {
        replies
            .iter()
            .find(|r| r["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let nulls: Vec<_> = replies.iter().filter(|r| r["id"].is_null()).collect();
    assert_eq!(nulls.len(), 2, "{replies:?}");
    assert!(nulls.iter().all(|r| r["error"].is_string()));
    assert_eq!(by_id(json!(7))["error"], "'method' must be a string");
    assert_eq!(by_id(json!(8))["error"], "'params' must be an object");
    assert_eq!(by_id(json!(9))["error"], "Unknown method 'no_such_thing'");
    assert!(by_id(json!("ten"))["result"]["deviceId"].is_string());
    assert_eq!(by_id(json!(11))["error"], "missing 'device'");
    assert_eq!(
        by_id(json!(12))["error"],
        "'thread_id' must be a whole number"
    );
    assert!(by_id(json!(13))["error"]
        .as_str()
        .is_some_and(|e| e.starts_with("No phone with that id")));

    // Many clients at once, each getting its own answers.
    let mut tasks = vec![];
    for n in 0..16u64 {
        let sock = d.dir.join("run/tether/tether.sock");
        tasks.push(tokio::spawn(async move {
            let mut s = tokio::net::UnixStream::connect(sock).await.ok()?;
            let req = format!("{}\n", json!({"id": n, "method": "identity"}));
            s.write_all(req.as_bytes()).await.ok()?;
            let mut lines = BufReader::new(s).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let v: Value = serde_json::from_str(&l).ok()?;
                if v["id"] == n {
                    return Some(v["result"]["deviceId"].is_string());
                }
            }
            None
        }));
    }
    for t in tasks {
        assert_eq!(t.await?, Some(true));
    }
    // A client that leaves before its answer doesn't disturb the service.
    {
        let mut s = tokio::net::UnixStream::connect(d.dir.join("run/tether/tether.sock")).await?;
        s.write_all(b"{\"id\":1,\"method\":\"devices\"}\n").await?;
    }
    d.call("identity", json!({})).await?;

    // Only this user can reach the socket.
    use std::os::unix::fs::PermissionsExt;
    let sock = std::fs::metadata(d.dir.join("run/tether/tether.sock"))?;
    assert_eq!(sock.permissions().mode() & 0o077, 0);
    let folder = std::fs::metadata(d.dir.join("run/tether"))?;
    assert_eq!(folder.permissions().mode() & 0o777, 0o700);

    // A second service on the same folders steps aside.
    let second = tokio::process::Command::new(env!("CARGO_BIN_EXE_tether"))
        .arg("daemon")
        .env("XDG_CONFIG_HOME", d.dir.join("cfg"))
        .env("XDG_DATA_HOME", d.dir.join("data"))
        .env("XDG_RUNTIME_DIR", d.dir.join("run"))
        .env("XDG_STATE_HOME", d.dir.join("state"))
        .env("TETHER_PORT", d.port.to_string())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output();
    let second = tokio::time::timeout(WAIT, second).await??;
    assert!(second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("already running"));
    d.call("identity", json!({})).await?;
    Ok(())
}

#[tokio::test]
async fn damaged_config_keeps_the_service_and_a_copy() -> Result<()> {
    let d = start_daemon().await?;
    let path = d.dir.join("cfg/tether/config.json");
    std::fs::write(&path, b"{\"mdns\": tru")?;
    let s = d.call("settings_get", json!({})).await?;
    assert_eq!(s["mdns"], true, "defaults stand in for a damaged file");
    d.call("settings_set", json!({"mute_media": true})).await?;
    assert_eq!(
        std::fs::read(path.with_extension("json.broken"))?,
        b"{\"mdns\": tru"
    );
    let saved: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(saved["mute_media"], true);
    // A rejected change leaves the file as it was.
    assert!(d
        .call("settings_set", json!({"mute_media": false, "nonsense": 1}))
        .await
        .is_err());
    let saved: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    assert_eq!(saved["mute_media"], true);
    Ok(())
}

/// A stand-in GitHub release on loopback. Serve only the three known assets.
async fn slow_release() -> Result<String> {
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncReadExt;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let latest = json!({"tag_name": "v99.0.0", "html_url": base, "assets": [
        {"name": "tether-linux-x86_64.tar.gz", "browser_download_url": format!("{base}/tether-linux-x86_64.tar.gz")},
        {"name": "SHA256SUMS", "browser_download_url": format!("{base}/SHA256SUMS")}]});
    let dir = std::env::temp_dir().join(format!("tether-release-{}", uuid::Uuid::new_v4()));
    let src = dir.join("tether-linux-x86_64");
    std::fs::create_dir_all(&src)?;
    // The release runs this build, with a marker appended so we can see the swap.
    std::fs::copy(env!("CARGO_BIN_EXE_tether"), src.join("tether"))?;
    std::io::Write::write_all(
        &mut std::fs::OpenOptions::new()
            .append(true)
            .open(src.join("tether"))?,
        b"new-release\n",
    )?;
    std::fs::hard_link(src.join("tether"), src.join("tether-app"))?;
    let tar = std::process::Command::new("tar")
        .args(["-czf", "-", "tether-linux-x86_64"])
        .current_dir(&dir)
        .output()?;
    std::fs::remove_dir_all(&dir)?;
    assert!(
        tar.status.success(),
        "{}",
        String::from_utf8_lossy(&tar.stderr)
    );
    let sum = format!(
        "{:x}  tether-linux-x86_64.tar.gz\n",
        Sha256::digest(&tar.stdout)
    );
    let latest = latest.to_string();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let Ok(n) = s.read(&mut buf).await else {
                continue;
            };
            let head = String::from_utf8_lossy(&buf[..n]);
            let body = match head.split_whitespace().nth(1) {
                Some("/latest.json") => latest.as_bytes(),
                Some("/SHA256SUMS") => sum.as_bytes(),
                Some("/tether-linux-x86_64.tar.gz") => {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    &tar.stdout
                }
                _ => continue,
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.write_all(body).await;
        }
    });
    Ok(base)
}

/// `tether update` while the service is already downloading the same release (its daily check):
/// it used to report success at once and stop the service in the middle of the download.
#[tokio::test]
async fn update_waits_for_a_download_already_running() -> Result<()> {
    let base = slow_release().await?;
    let mut d =
        support::start_installed_daemon(json!({"update_url": format!("{base}/latest.json")}))
            .await?;
    let st = d.call("update_check", json!({})).await?;
    assert_eq!(
        (&st["latest"], &st["kind"]),
        (&json!("99.0.0"), &json!("folder")),
        "{st}"
    );
    // The service's own download starts first.
    {
        let mut s = tokio::net::UnixStream::connect(d.dir.join("run/tether/tether.sock")).await?;
        s.write_all(b"{\"id\":1,\"method\":\"update_install\"}\n")
            .await?;
        d.until("update_status", json!({}), |v| v["phase"] == "downloading")
            .await?;
    }
    let out = d.installed_cli(&["update"]).await?;
    let installed = std::fs::read(d.dir.join("bin/tether"))?;
    let (said, failed) = (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    );
    assert!(
        installed.ends_with(b"new-release\n"),
        "said {said:?} {failed:?} with the old version still in place"
    );
    assert!(
        out.status.success()
            && said.contains("Installed 99.0.0")
            && said.contains(concat!(env!("CARGO_PKG_VERSION"), " is running")),
        "{said} {failed}"
    );
    // A new process answers, and the old one is gone.
    assert!(d.exited(WAIT).await.is_some(), "the old service still runs");
    d.call("identity", json!({})).await?;
    let _ = d.call("quit", json!({})).await;
    Ok(())
}
