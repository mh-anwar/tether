//! Command-line client for the daemon's API.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{unix::OwnedReadHalf, UnixStream},
};

use crate::Cmd;

pub(crate) struct Client {
    lines: Lines<BufReader<OwnedReadHalf>>,
    wr: tokio::net::unix::OwnedWriteHalf,
    next: u64,
}

/// Long enough for anything the service answers from memory or the phone answers at once; the
/// calls that wait on transfers or downloads use `call_slow`.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// Which phones a command can act on when none is named.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Paired,
    /// A phone that asked to pair: what `accept` and `reject` answer.
    Asking,
    /// Paired or mid-pairing: what `unpair` forgets.
    Known,
}

impl Client {
    pub(crate) async fn connect() -> Result<Self> {
        let path = crate::socket_path();
        // The cause (no such file, connection refused) adds nothing a person can act on.
        let stream = UnixStream::connect(&path)
            .await
            .map_err(|_| anyhow!("Tether isn't running. Start it with `tether daemon`."))?;
        let (rd, wr) = stream.into_split();
        Ok(Client {
            lines: BufReader::new(rd).lines(),
            wr,
            next: 1,
        })
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        tokio::time::timeout(ANSWER_WITHIN, self.call_slow(method, params))
            .await
            .map_err(|_| {
                anyhow!(
                    "Tether didn't answer within {} seconds.",
                    ANSWER_WITHIN.as_secs()
                )
            })?
    }

    pub(crate) async fn call_slow(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.next;
        self.next += 1;
        let mut line = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))?;
        line.push(b'\n');
        self.wr
            .write_all(&line)
            .await
            .map_err(|_| anyhow!("Tether stopped while handling the request."))?;
        while let Ok(Some(l)) = self.lines.next_line().await {
            // Events share the connection; skip anything that isn't our reply.
            let Ok(v) = serde_json::from_str::<Value>(&l) else {
                continue;
            };
            if v.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(e) = v.get("error").and_then(Value::as_str) {
                    bail!("{e}");
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
        bail!("Tether stopped while handling the request.")
    }

    /// The daemon answers immediately when another caller already started the work.
    /// Only a completed install allows the CLI to shut down that daemon.
    async fn update(&mut self, method: &str) -> Result<Value> {
        let mut st = self.call_slow(method, json!({})).await?;
        while matches!(st["phase"].as_str(), Some("checking" | "downloading")) {
            tokio::time::sleep(Duration::from_millis(250)).await;
            st = self.call("update_status", json!({})).await?;
        }
        if let Some(e) = st["error"].as_str() {
            bail!("{e}");
        }
        Ok(st)
    }

    async fn wait_for_service() -> Result<Self> {
        for _ in 0..50 {
            if let Ok(client) = Self::connect().await {
                return Ok(client);
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        bail!("Tether didn't start. Check `tether log` for details.")
    }

    async fn devices(&mut self) -> Result<Vec<Value>> {
        let v = self.call("devices", json!({})).await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// Picks the phone: the one named with --device, or the only one the command can act on.
    async fn device(&mut self, wanted: &Option<String>, want: Want) -> Result<String> {
        let list = self.devices().await?;
        if let Some(w) = wanted {
            return pick(&list, w).map(|d| str_of(d, "id"));
        }
        let fits = |d: &&Value| match (want, str_of(d, "pair").as_str()) {
            (Want::Paired, p) => p == "paired",
            (Want::Asking, p) => p == "requested_by_peer",
            (Want::Known, p) => p != "unpaired",
        };
        let matching: Vec<&Value> = list.iter().filter(fits).collect();
        match matching.as_slice() {
            [one] => Ok(str_of(one, "id")),
            [] if list.is_empty() => {
                bail!("No phones found yet. Open KDE Connect on the phone, on the same network.")
            }
            [] => bail!(match want {
                Want::Paired | Want::Known =>
                    "No phone is paired yet. Pair one with `tether pair`.",
                Want::Asking => "No phone is asking to pair.",
            }),
            many => bail!(
                "More than one phone fits: {}. Choose one with --device NAME.",
                names(many)
            ),
        }
    }
}

/// A phone by exact id, exact name, or the start of either; refuses a guess between several.
pub(crate) fn pick<'a>(list: &'a [Value], wanted: &str) -> Result<&'a Value> {
    let lw = wanted.to_lowercase();
    let tiers: [&dyn Fn(&Value) -> bool; 3] = [
        &|d| str_of(d, "id") == wanted,
        &|d| str_of(d, "name").to_lowercase() == lw,
        &|d| {
            str_of(d, "id").starts_with(wanted) || str_of(d, "name").to_lowercase().starts_with(&lw)
        },
    ];
    for test in tiers {
        let found: Vec<&Value> = list.iter().filter(|d| test(d)).collect();
        match found.as_slice() {
            [] => continue,
            [one] => return Ok(one),
            many => bail!(
                "\"{wanted}\" fits more than one phone: {}. Use more of the name, or the id from `tether devices`.",
                names(many)
            ),
        }
    }
    bail!("No phone matches \"{wanted}\". Run `tether devices` to see them.")
}

fn names(list: &[&Value]) -> String {
    list.iter()
        .map(|d| format!("{} ({})", str_of(d, "name"), str_of(d, "id")))
        .collect::<Vec<_>>()
        .join(", ")
}

fn print_json(v: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

pub async fn run(device: Option<String>, cmd: Cmd) -> Result<()> {
    let mut c = match Client::connect().await {
        Ok(c) => c,
        // The service does the download and install, so an update starts it rather than asking
        // the person (or agent) to start it first.
        Err(_) if matches!(cmd, Cmd::Update) => {
            crate::autostart::start_service()?;
            Client::wait_for_service().await?
        }
        Err(e) => return Err(e),
    };
    match cmd {
        Cmd::Daemon | Cmd::Autostart { .. } | Cmd::Log | Cmd::Mcp => {
            unreachable!("handled in main")
        }
        Cmd::Update => {
            let st = c.update("update_check").await?;
            if st.get("noReleases").and_then(Value::as_bool) == Some(true) {
                bail!("Couldn't see Tether's releases online.");
            }
            let Some(latest) = st.get("latest").and_then(Value::as_str) else {
                println!("Tether {} is up to date.", str_of(&st, "current"));
                return Ok(());
            };
            match str_of(&st, "kind").as_str() {
                "dev" | "store" | "other" => {
                    println!(
                        "Tether {latest} is out. Get it from {}",
                        str_of(&st, "page")
                    );
                    return Ok(());
                }
                _ => {}
            }
            let st = if st["phase"] == "ready" {
                &st
            } else {
                println!("Downloading Tether {latest}.");
                &c.update("update_install").await?
            };
            match st.get("installer").and_then(Value::as_str) {
                Some(file) => println!(
                    "Saved the installer to {file}. Install it with:\n  {}",
                    str_of(st, "installCommand")
                ),
                None if st["phase"] != "ready" => {
                    bail!("Tether didn't finish installing the update.")
                }
                None => {
                    // An agent or script that updates expects the new version to be what runs;
                    // "restart Tether" left the old service going with no hint how.
                    if !crate::autostart::restart_unit() {
                        c.call("shutdown", json!({})).await?;
                        // The old service lets go of its socket and lock about 200 ms later.
                        for _ in 0..30 {
                            if !crate::socket_path().exists() {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        }
                        if crate::socket_path().exists() {
                            bail!("Tether was updated, but the old service didn't stop.");
                        }
                        crate::autostart::spawn_daemon()?;
                    }
                    let me = Client::wait_for_service()
                        .await?
                        .call("identity", json!({}))
                        .await?;
                    let running = str_of(&me, "version");
                    println!(
                        "Installed {latest} and restarted. Tether {running} is running. If the window is \
                         open, close it and open it again."
                    );
                }
            }
        }
        Cmd::Devices { json } => {
            let me = c.call("identity", json!({})).await?;
            let list = c.devices().await?;
            if json {
                return print_json(
                    &json!({"computer": {"id": me.get("deviceId"), "name": me.get("deviceName")}, "devices": list}),
                );
            }
            println!(
                "This computer: {} ({})",
                str_of(&me, "deviceName"),
                str_of(&me, "deviceId")
            );
            if list.is_empty() {
                println!(
                    "No phones found yet. Open KDE Connect on the phone, on the same network."
                );
            }
            for d in list {
                let state = match str_of(&d, "pair").as_str() {
                    "paired" => "paired",
                    "requested_by_peer" => "wants to pair",
                    "requested_by_us" => "waiting for the phone",
                    _ => "not paired",
                };
                let conn = if d.get("connected").and_then(Value::as_bool) == Some(true) {
                    "connected"
                } else {
                    "away"
                };
                print!(
                    "{}  {}, {}, {}",
                    str_of(&d, "id"),
                    str_of(&d, "name"),
                    state,
                    conn
                );
                if let Some(k) = d.get("verification_key").and_then(Value::as_str) {
                    print!(", code {k}");
                }
                println!();
            }
        }
        Cmd::Pair => {
            let list = c.devices().await?;
            let state = |d: &Value| str_of(d, "pair");
            let d = match &device {
                Some(w) => pick(&list, w)?.clone(),
                None => {
                    let open: Vec<&Value> = list
                        .iter()
                        .filter(|d| matches!(state(d).as_str(), "unpaired" | "requested_by_us"))
                        .collect();
                    match open.as_slice() {
                        [one] => (*one).clone(),
                        [] => match list.first() {
                            None => bail!("No phones found yet. Open KDE Connect on the phone, on the same network."),
                            // Every phone is paired or asking; the checks below say which.
                            Some(_) if list.len() == 1 => list[0].clone(),
                            Some(_) => bail!(
                                "Every phone found is paired or already asking to pair: {}. Choose one with --device NAME.",
                                names(&list.iter().collect::<Vec<_>>())
                            ),
                        },
                        many => bail!(
                            "More than one phone fits: {}. Choose one with --device NAME.",
                            names(many)
                        ),
                    }
                }
            };
            let (id, name) = (str_of(&d, "id"), str_of(&d, "name"));
            match state(&d).as_str() {
                "paired" => {
                    println!("Already paired with {name}.");
                    return Ok(());
                }
                "requested_by_peer" => {
                    bail!("{name} is already asking to pair. Accept it with `tether accept`.")
                }
                _ => {}
            }
            c.call("pair", json!({"device": id})).await?;
            println!("Pairing request sent. Accept it on {name} within 30 seconds.");
            // The code to compare is known once the phone has answered with its certificate.
            let code = c
                .devices()
                .await?
                .into_iter()
                .find(|x| str_of(x, "id") == id)
                .and_then(|x| {
                    x.get("verification_key")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
            if let Some(k) = code {
                println!("Check that the phone shows the code {k}.");
            }
        }
        Cmd::Accept => {
            let d = c.device(&device, Want::Asking).await?;
            c.call("accept", json!({"device": d})).await?;
            println!("Paired.");
        }
        Cmd::Reject => {
            let d = c.device(&device, Want::Asking).await?;
            c.call("reject", json!({"device": d})).await?;
            println!("Declined.");
        }
        Cmd::Unpair => {
            let d = c.device(&device, Want::Known).await?;
            c.call("unpair", json!({"device": d})).await?;
            println!("Forgotten. Pair again with `tether pair`.");
        }
        Cmd::Ping => simple(&mut c, &device, "ping", "Ping sent.").await?,
        Cmd::Ring => simple(&mut c, &device, "ring", "Ringing the phone.").await?,
        Cmd::Mute => simple(&mut c, &device, "mute", "Ringer muted.").await?,
        Cmd::Call { args } => call(&mut c, &args).await?,
        Cmd::Refresh => {
            c.call("refresh", json!({})).await?;
            println!("Looking for phones. Run `tether devices` in a few seconds.");
        }
        Cmd::Connect { address } => {
            c.call("connect", json!({"address": address})).await?;
            println!(
                "Contacting {address}. To keep it, add it in the Tether window under Settings."
            );
        }
        Cmd::Status { json } => {
            let d = c.device(&device, Want::Paired).await?;
            let summary = c
                .devices()
                .await?
                .into_iter()
                .find(|x| str_of(x, "id") == d)
                .unwrap_or(Value::Null);
            let data = c.call("device_data", json!({"device": d})).await?;
            if json {
                return print_json(&json!({
                    "id": d,
                    "name": summary.get("name"),
                    "connected": summary.get("connected"),
                    "battery": data.get("battery"),
                    "signal": data.get("signal"),
                    "notifications": data.get("notifications"),
                }));
            }
            let name = str_of(&summary, "name");
            if summary.get("connected").and_then(Value::as_bool) == Some(true) {
                println!("{name}: connected");
            } else {
                println!("{name}: away. This is what it last reported.");
            }
            if let Some(b) = data.get("battery").filter(|b| !b.is_null()) {
                let charging = if b.get("charging").and_then(Value::as_bool) == Some(true) {
                    ", charging"
                } else {
                    ""
                };
                match b.get("charge").and_then(Value::as_i64).filter(|c| *c >= 0) {
                    Some(charge) => println!("Battery: {charge}%{charging}"),
                    None => println!("Battery: unknown"),
                }
            }
            if let Some(sig) = data.get("signal").and_then(Value::as_object) {
                for s in sig.values() {
                    println!(
                        "Signal: {} of 4 bars, {}",
                        s.get("strength").and_then(Value::as_i64).unwrap_or(0),
                        str_of(s, "network_type")
                    );
                }
            }
            let notes = data
                .get("notifications")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            println!("Notifications: {}", notes.len());
            for n in notes.values() {
                println!(
                    "  {}: {}  {}",
                    str_of(n, "app"),
                    one_line(&str_of(n, "title")),
                    one_line(&str_of(n, "text"))
                );
            }
        }
        Cmd::Apps { app } if app.as_deref() == Some("doctor") => {
            let report = c.call_slow("apps_doctor", json!({})).await?;
            println!("{}", report.as_str().unwrap_or_default());
        }
        Cmd::Apps { app } => {
            let st = c.call("apps_status", json!({})).await?;
            if st.get("device").is_none_or(Value::is_null) {
                bail!("The phone isn't connected for apps. Set it up from the Apps page in the Tether window.");
            }
            match app.as_deref() {
                Some("screen") => {
                    let r = c
                        .call_slow("apps_open", json!({"title": "Phone screen"}))
                        .await?;
                    if r["alreadyOpen"] == true {
                        println!("The phone screen is already open.");
                    } else {
                        println!("Opening the phone screen.");
                    }
                }
                Some(want) => {
                    let list = c.call("apps_list", json!({})).await?;
                    let want_l = want.to_lowercase();
                    let apps = list.as_array().cloned().unwrap_or_default();
                    let found = apps
                        .iter()
                        .find(|a| {
                            str_of(a, "name").to_lowercase() == want_l
                                || str_of(a, "package") == want
                        })
                        .or_else(|| {
                            apps.iter()
                                .find(|a| str_of(a, "name").to_lowercase().starts_with(&want_l))
                        });
                    let Some(a) = found else {
                        bail!("No app called \"{want}\" on the phone.");
                    };
                    let name = str_of(a, "name");
                    let r = c
                        .call_slow(
                            "apps_open",
                            json!({"package": str_of(a, "package"), "title": name}),
                        )
                        .await?;
                    if r["alreadyOpen"] == true {
                        println!("{name} is already open in its own window.");
                    } else if r["sharedScreen"] == true {
                        println!("Opening {name} in the Phone screen window.");
                    } else {
                        println!("Opening {name}.");
                    }
                }
                None => {
                    let list = c.call("apps_list", json!({})).await?;
                    for a in list.as_array().cloned().unwrap_or_default() {
                        println!("{:<32} {}", str_of(&a, "name"), str_of(&a, "package"));
                    }
                }
            }
        }
        Cmd::Media { action } => {
            let d = c.device(&device, Want::Paired).await?;
            let data = c.call("device_data", json!({"device": d})).await?;
            let players: Vec<Value> = data
                .get("media")
                .and_then(Value::as_object)
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            let playing = |p: &&Value| p.get("is_playing").and_then(Value::as_bool) == Some(true);
            let Some(pl) = players.iter().find(playing).or(players.first()) else {
                bail!("Nothing is playing on the phone.");
            };
            let name = str_of(pl, "name");
            match action {
                None => {
                    let what = match (str_of(pl, "title"), str_of(pl, "artist")) {
                        (t, _) if t.is_empty() => "nothing yet".to_string(),
                        (t, a) if a.is_empty() => t,
                        (t, a) => format!("{t} by {a}"),
                    };
                    let state = if playing(&pl) { "playing" } else { "paused" };
                    println!("{name}: {what} ({state})");
                }
                Some(a) => {
                    use crate::MediaAction::*;
                    let act = match a {
                        Play => "Play",
                        Pause => "Pause",
                        Toggle => "PlayPause",
                        Next => "Next",
                        Previous => "Previous",
                    };
                    c.call(
                        "media_action",
                        json!({"device": d, "player": name, "action": act}),
                    )
                    .await?;
                    let done = match a {
                        Play => "Playing",
                        Pause => "Paused",
                        Toggle if playing(&pl) => "Paused",
                        Toggle => "Playing",
                        Next => "Skipped to the next track in",
                        Previous => "Back to the previous track in",
                    };
                    println!("{done} {name}.");
                }
            }
        }
        Cmd::Threads { json } => {
            let d = c.device(&device, Want::Paired).await?;
            let v = c.call("threads", json!({"device": d})).await?;
            let list = v.as_array().cloned().unwrap_or_default();
            let mut rows = Vec::with_capacity(list.len());
            for m in list {
                let number = m
                    .pointer("/addresses/0/address")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let name = c
                    .call("contact_name", json!({"device": d, "number": number}))
                    .await?;
                rows.push((m, number, name.as_str().map(str::to_string)));
            }
            if json {
                let out: Vec<Value> = rows
                    .into_iter()
                    .map(|(mut m, _, name)| {
                        m["contact_name"] = json!(name);
                        m
                    })
                    .collect();
                return print_json(&json!(out));
            }
            if rows.is_empty() {
                println!("No conversations loaded yet. They arrive a few seconds after the phone connects.");
            }
            for (m, number, name) in rows {
                println!(
                    "{:>6}  {}: {}",
                    m.get("thread_id").and_then(Value::as_i64).unwrap_or(0),
                    name.unwrap_or(number),
                    one_line(&str_of(&m, "body"))
                );
            }
        }
        Cmd::Thread { thread_id, json } => {
            let d = c.device(&device, Want::Paired).await?;
            // Ask for the newest messages, but still show what is saved when the phone is away.
            let asked = c
                .call(
                    "request_thread",
                    json!({"device": d, "thread_id": thread_id, "count": 50}),
                )
                .await
                .is_ok();
            let mut v = c
                .call("thread", json!({"device": d, "thread_id": thread_id}))
                .await?;
            if asked {
                // The phone answers within a moment; stop early once the reply has landed.
                let before = v.as_array().map_or(0, Vec::len);
                for _ in 0..20 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    v = c
                        .call("thread", json!({"device": d, "thread_id": thread_id}))
                        .await?;
                    if v.as_array().map_or(0, Vec::len) > before {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        v = c
                            .call("thread", json!({"device": d, "thread_id": thread_id}))
                            .await?;
                        break;
                    }
                }
            }
            if json {
                return print_json(&v);
            }
            let messages = v.as_array().cloned().unwrap_or_default();
            if messages.is_empty() {
                bail!("No messages in conversation {thread_id}. See the numbers with `tether threads`.");
            }
            if !asked {
                println!("The phone is away; these are the saved messages.");
            }
            for m in messages {
                let who = if m.get("type").and_then(Value::as_i64) == Some(2) {
                    "You"
                } else {
                    "Them"
                };
                println!("{who}: {}", str_of(&m, "body"));
            }
        }
        Cmd::Sms {
            to,
            attach,
            message,
        } => {
            if attach.is_empty() && message.as_deref().is_none_or(|m| m.trim().is_empty()) {
                bail!("Write a message to send, or attach a file.");
            }
            let d = c.device(&device, Want::Paired).await?;
            // The service runs elsewhere, so it needs full paths.
            let attachments = attach
                .iter()
                .map(|p| {
                    std::path::absolute(p)
                        .map(|p| p.to_string_lossy().into_owned())
                        .with_context(|| format!("{} isn't a usable path", p.display()))
                })
                .collect::<Result<Vec<_>>>()?;
            c.call(
                "sms_send",
                json!({"device": d, "addresses": to, "body": message.unwrap_or_default(), "attachments": attachments}),
            )
            .await?;
            println!("Handed to the phone for sending.");
        }
        Cmd::Share { target } => {
            let d = c.device(&device, Want::Paired).await?;
            if target.starts_with("http://") || target.starts_with("https://") {
                c.call("share_url", json!({"device": d, "url": target}))
                    .await?;
                println!("Link sent.");
            } else {
                let path =
                    std::fs::canonicalize(&target).map_err(|_| anyhow!("Can't find {target}."))?;
                if !path.is_file() {
                    bail!("{target} isn't a file. Send the files inside it one by one.");
                }
                println!("Sending {}...", path.display());
                // No time limit: a big file on slow Wi-Fi takes as long as it takes.
                let r = c
                    .call_slow("share_file", json!({"device": d, "path": path}))
                    .await?;
                println!(
                    "Sent {}.",
                    size(r.get("bytes").and_then(Value::as_u64).unwrap_or(0))
                );
            }
        }
        Cmd::Type { text } => {
            if text.is_empty() {
                bail!("Give the text to type.");
            }
            let d = c.device(&device, Want::Paired).await?;
            c.call("keyboard", json!({"device": d, "key": text}))
                .await?;
            println!("Sent to the phone.");
        }
        Cmd::Code { search } => code(&mut c, &search.join(" ")).await?,
        Cmd::Clip { text } => {
            let d = c.device(&device, Want::Paired).await?;
            c.call("clipboard", json!({"device": d, "content": text}))
                .await?;
            println!("Copied to the phone.");
        }
        Cmd::Watch => {
            // On stderr, so the output stays pure JSON lines for scripts.
            eprintln!("Watching. Press Ctrl+C to stop.");
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            while let Some(l) = c.lines.next_line().await? {
                // Stop quietly when the reader goes away (e.g. piped into `head`).
                if writeln!(out, "{l}").and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// `tether call ...`: meant for desktop shortcuts too, so every action says what happened in one line.
async fn call(c: &mut Client, args: &[String]) -> Result<()> {
    let st = c.call("call_status", json!({})).await?;
    let calls: Vec<Value> = st
        .get("calls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ringing = calls.iter().find(|x| {
        x.get("incoming").and_then(Value::as_bool) == Some(true)
            && matches!(str_of(x, "state").as_str(), "incoming" | "waiting")
    });
    let who = |x: &Value| {
        let name = str_of(x, "name");
        if name.is_empty() {
            str_of(x, "number")
        } else {
            name
        }
    };
    let word = args.first().map(|a| a.to_lowercase()).unwrap_or_default();
    if word.is_empty() {
        if let Some(b) = st.get("blocker").and_then(Value::as_str) {
            println!("Calls through this computer aren't set up ({b}). Open Tether and press a Call button for the steps.");
            return Ok(());
        }
        if calls.is_empty() {
            println!("No call right now.");
        }
        for x in &calls {
            println!("{}: {}", str_of(x, "state"), who(x));
        }
        if !calls.is_empty() && st.get("muted").and_then(Value::as_bool) == Some(true) {
            println!("Microphone off.");
        }
        return Ok(());
    }
    match word.as_str() {
        "answer" | "pickup" if ringing.is_some() => {
            let x = ringing.cloned().unwrap_or_default();
            c.call("call_answer", json!({"id": str_of(&x, "id")}))
                .await?;
            println!("Answering {}.", who(&x));
        }
        "answer" => bail!("Nothing is ringing."),
        "decline" => {
            let Some(x) = ringing else {
                bail!("Nothing is ringing.");
            };
            c.call("call_hangup", json!({"id": str_of(x, "id")}))
                .await?;
            println!("Declined {}.", who(x));
        }
        "hangup" | "pickup" => {
            if calls.is_empty() {
                bail!("No call right now.");
            }
            c.call("call_hangup", json!({})).await?;
            println!("Hung up.");
        }
        "mute" => {
            if calls.is_empty() {
                bail!("No call to mute.");
            }
            let muted = st.get("muted").and_then(Value::as_bool) != Some(true);
            c.call("call_mute", json!({"muted": muted})).await?;
            println!(
                "{}",
                if muted {
                    "Microphone off."
                } else {
                    "Microphone on."
                }
            );
        }
        "here" => {
            c.call("call_audio_here", json!({})).await?;
            println!("Moving the sound to this computer.");
        }
        "keys" => {
            let keys = args[1..].concat();
            if keys.is_empty() {
                bail!("Give the keys to press, like `tether call keys 1#`.");
            }
            c.call("call_tones", json!({"tones": keys})).await?;
            println!("Sent {keys}.");
        }
        _ => {
            let number = args.join(" ");
            c.call("call_dial", json!({"number": number})).await?;
            println!("Calling {number}.");
        }
    }
    Ok(())
}

async fn simple(c: &mut Client, device: &Option<String>, method: &str, done: &str) -> Result<()> {
    let d = c.device(device, Want::Paired).await?;
    c.call(method, json!({"device": d})).await?;
    println!("{done}");
    Ok(())
}

fn str_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

fn one_line(s: &str) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > 60 {
        format!("{}...", flat.chars().take(57).collect::<String>())
    } else {
        flat
    }
}

/// `tether code <search>`: the one matching account's code, printed alone on stdout for scripts and
/// copied; the notes go to stderr.
async fn code(c: &mut Client, search: &str) -> Result<()> {
    let list = c.call("codes_list", json!({"from": "cli"})).await?;
    let accounts = list["accounts"].as_array().cloned().unwrap_or_default();
    if accounts.is_empty() {
        bail!("There are no accounts on the phone yet. Add one in the Tether app on the phone or on the Codes page.");
    }
    if search.trim().is_empty() {
        for a in &accounts {
            println!("{}", crate::codes::label(a));
        }
        eprintln!("Run `tether code <name>` to copy one's code.");
        return Ok(());
    }
    let a = crate::codes::pick(&accounts, search).map_err(|e| {
        if e.to_string().starts_with("No account") {
            anyhow!("{e} Run `tether code` to list them.")
        } else {
            e
        }
    })?;
    if list["confirm"] == true {
        eprintln!("Confirm on your phone to send the code.");
    }
    let r = c
        .call_slow(
            "code_copy",
            json!({"account": str_of(a, "id"), "from": "cli"}),
        )
        .await?;
    println!("{}", str_of(&r, "code"));
    let changes = r
        .get("left")
        .and_then(Value::as_u64)
        .map(|left| format!(" It changes in {left} s."))
        .unwrap_or_default();
    if r["copied"] == true {
        eprintln!(
            "Copied the code for {}.{changes} It leaves the clipboard in 30 s.",
            crate::codes::label(a)
        );
    } else {
        eprintln!(
            "Not copied: {}{changes}",
            str_of(&r, "copyError").trim_end_matches('.').to_string() + "."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_are_picked_by_id_name_or_prefix_never_by_guess() {
        let list = vec![
            json!({"id": "a1b2c3", "name": "Galaxy S24"}),
            json!({"id": "a1ffff", "name": "Galaxy S24 Ultra"}),
            json!({"id": "9e9e9e", "name": "Pixel"}),
        ];
        let id = |w: &str| pick(&list, w).map(|d| str_of(d, "id"));
        assert_eq!(id("a1b2c3").unwrap(), "a1b2c3");
        assert_eq!(id("galaxy s24").unwrap(), "a1b2c3", "an exact name wins");
        assert_eq!(id("pix").unwrap(), "9e9e9e");
        assert_eq!(id("a1b").unwrap(), "a1b2c3");
        let e = id("Galaxy").unwrap_err().to_string();
        assert!(e.contains("fits more than one phone"), "{e}");
        assert!(id("a1").is_err());
        assert!(id("Nokia")
            .unwrap_err()
            .to_string()
            .contains("No phone matches"));
    }
}
