//! Local control API: JSON lines over a Unix socket, readable only by this user.
//! Request:  {"id": 1, "method": "devices", "params": {...}}
//! Reply:    {"id": 1, "result": ...}  or  {"id": 1, "error": "..."}
//! Events are pushed to every connection as {"event": ..., ...}.

use std::{os::unix::fs::PermissionsExt, path::Path};

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use tether_core::{
    plugins::{self, notification, sms, telephony},
    Service,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
};
use tracing::{debug, info, warn};

pub async fn serve(service: Service, path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    // Only the daemon holding the lock gets here, so a socket left by a crashed one is stale.
    let _ = std::fs::remove_file(path);
    let listener =
        UnixListener::bind(path).with_context(|| format!("binding {}", path.display()))?;
    // The folder is already private; this keeps the socket private too if it is ever moved or
    // the folder is shared (the Flatpak app folder).
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    crate::yggdrasil::listen(service.clone(), path);
    loop {
        // An error here (out of file descriptors, a client that hung up mid-accept) is about one
        // connection; returning would stop the whole service.
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(handle_conn(service.clone(), stream));
            }
            Err(e) => {
                warn!("control socket: accept failed: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
    }
}

/// Copies a broadcast to one client's queue until either end closes. A client that fell behind
/// misses what was dropped, is told to reload everything (`resync`), and keeps getting the rest.
async fn forward_broadcast<T: Clone>(
    mut from: tokio::sync::broadcast::Receiver<T>,
    to: mpsc::Sender<Value>,
    convert: impl Fn(T) -> Value,
) {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match from.recv().await {
            Ok(v) => {
                if to.send(convert(v)).await.is_err() {
                    return;
                }
            }
            Err(RecvError::Lagged(n)) => {
                warn!("client missed {n} events; asking it to reload");
                if to.send(json!({"event": "resync"})).await.is_err() {
                    return;
                }
            }
            Err(RecvError::Closed) => return,
        }
    }
}

async fn handle_conn(service: Service, stream: UnixStream) {
    let window = crate::yggdrasil::is_window(&stream);
    let (rd, mut wr) = stream.into_split();
    let (tx, mut rx) = mpsc::channel::<Value>(512);
    let forward = tokio::spawn(forward_broadcast(service.subscribe(), tx.clone(), |e| {
        serde_json::to_value(e).unwrap_or(Value::Null)
    }));
    // Lagging here used to end the forwarding: the window then never heard `show_window`,
    // `quit` or `calls` again until it reconnected.
    let forward_ui = tokio::spawn(forward_broadcast(UI_EVENTS.subscribe(), tx.clone(), |v| v));
    let writer = tokio::spawn(async move {
        while let Some(v) = rx.recv().await {
            let mut line = serde_json::to_vec(&v).unwrap_or_default();
            line.push(b'\n');
            if wr.write_all(&line).await.is_err() {
                break;
            }
        }
    });
    let mut reader = BufReader::new(rd);
    // A connection that made an agent call belongs to `tether mcp`. It may make only those, so a
    // bug or a changed copy there can't reach settings or the other methods, and it gets no more
    // events: they carry texts and notifications whatever Settings > Agents allows.
    let mut agent = false;
    let mut agent_calls = tokio::task::JoinSet::new();
    loop {
        let line = tokio::select! {
            _ = tx.closed() => break,
            line = request_line(&mut reader) => line,
        };
        let Ok(Some(line)) = line else { break };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let (id, method, params) = match parse_request(&line) {
            Ok(r) => r,
            Err((id, e)) => {
                // Answer instead of dropping it, or a client waiting on this id would hang.
                debug!("bad request: {e}");
                let _ = tx.send(json!({"id": id, "error": e})).await;
                continue;
            }
        };
        if method == "agent_call" && !agent {
            agent = true;
            forward.abort();
            forward_ui.abort();
        }
        if agent && method != "agent_call" {
            let e = "This connection belongs to an agent and can only use agent tools.";
            let _ = tx.send(json!({"id": id, "error": e})).await;
            continue;
        }
        let (service, tx) = (service.clone(), tx.clone());
        // Each request runs on its own so a slow file transfer doesn't block the rest.
        let request = async move {
            let result = if window && !agent && method == "yggdrasil_dialog" {
                Ok(crate::yggdrasil::dialog(&params))
            } else {
                call(&service, &method, &params).await
            };
            let mut result = result;
            if method == "settings_get" {
                if let Ok(settings) = &mut result {
                    settings["yggdrasil_available"] = json!(window && !crate::flatpak::active());
                }
            }
            let reply = match result {
                Ok(result) => json!({"id": id, "result": result}),
                Err(e) => json!({"id": id, "error": human_error(&e)}),
            };
            let _ = tx.send(reply).await;
        };
        if agent {
            // Each MCP tool owns its socket. A timeout, cancellation or client exit closes
            // it, so a later answer to a pending prompt must no longer run the tool.
            while agent_calls.try_join_next().is_some() {}
            agent_calls.spawn(request);
        } else {
            // Desktop work such as an update can outlive the caller.
            tokio::spawn(request);
        }
    }
    agent_calls.shutdown().await;
    if window {
        crate::yggdrasil::cancel();
    }
    forward.abort();
    forward_ui.abort();
    drop(tx);
    let _ = writer.await;
}

/// Splits a request line into id, method and params. On failure, the id to answer with (null
/// when even that can't be read) and why.
fn parse_request(line: &[u8]) -> std::result::Result<(Value, String, Value), (Value, String)> {
    let v: Value = serde_json::from_slice(line)
        .map_err(|e| (Value::Null, format!("Not a JSON request: {e}")))?;
    let Some(obj) = v.as_object() else {
        return Err((Value::Null, "A request must be a JSON object".into()));
    };
    let id = obj.get("id").cloned().unwrap_or(Value::Null);
    if !(id.is_u64() || id.is_string()) {
        return Err((id, "'id' must be a number or a string".into()));
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Err((id, "'method' must be a string".into()));
    };
    let params = match obj.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(p @ Value::Object(_)) => p.clone(),
        Some(_) => return Err((id, "'params' must be an object".into())),
    };
    Ok((id, method.to_string(), params))
}

/// The message a person sees (the window shows it as is, the command line prints it), so the
/// core's terse errors become sentences.
pub(crate) fn human_error(e: &anyhow::Error) -> String {
    use tether_core::Error as E;
    // Only a bare core error: a caller that added its own context already said it better.
    match e.chain().next().and_then(|top| top.downcast_ref::<E>()) {
        Some(E::NotConnected(_)) => {
            "The phone isn't connected. Open KDE Connect on it, on the same network.".into()
        }
        Some(E::NotPaired(_)) => "This phone isn't paired yet.".into(),
        Some(E::UnknownDevice(_)) => "No phone with that id. It may have been forgotten.".into(),
        Some(E::Timeout) => "The phone didn't answer in time.".into(),
        Some(E::Protocol(m)) => sentence(m),
        _ => format!("{e:#}"),
    }
}

fn sentence(m: &str) -> String {
    let mut c = m.chars();
    match c.next() {
        Some(f) => {
            let mut out: String = f.to_uppercase().chain(c).collect();
            if !out.ends_with(['.', '!', '?']) {
                out.push('.');
            }
            out
        }
        None => m.into(),
    }
}

fn s<'a>(p: &'a Value, key: &str) -> Result<&'a str> {
    match p.get(key) {
        Some(Value::String(v)) => Ok(v),
        None | Some(Value::Null) => Err(anyhow!("missing '{key}'")),
        Some(_) => Err(anyhow!("'{key}' must be text")),
    }
}

fn i(p: &Value, key: &str) -> Result<i64> {
    match p.get(key) {
        None | Some(Value::Null) => Err(anyhow!("missing '{key}'")),
        Some(v) => v
            .as_i64()
            .ok_or_else(|| anyhow!("'{key}' must be a whole number")),
    }
}

/// Events from the service itself (not from a phone) to every connected window.
static UI_EVENTS: std::sync::LazyLock<tokio::sync::broadcast::Sender<Value>> =
    std::sync::LazyLock::new(|| tokio::sync::broadcast::channel(256).0);

pub fn ui_event(event: Value) {
    let _ = UI_EVENTS.send(event);
}

/// A file in the downloads folder (what the phone sent), refusing any other path.
fn received_file(path: &str) -> Result<std::path::PathBuf> {
    let downloads = crate::config::Config::load()?
        .core()
        .downloads_dir
        .canonicalize()?;
    let path = std::path::PathBuf::from(path).canonicalize()?;
    if !path.starts_with(downloads) {
        anyhow::bail!("This file is outside the downloads folder");
    }
    Ok(path)
}

/// Stops the service after the reply has gone out, so the window knows it was heard; the window
/// then starts a fresh copy (after an update, or to pick up changed settings).
pub(crate) fn exit_soon() {
    crate::agents::shutdown();
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let _ = std::fs::remove_file(crate::socket_path());
        std::process::exit(0);
    });
}

/// Quits Tether completely: open windows close first, since a window left open would start the
/// service again.
pub(crate) fn quit_all() {
    ui_event(json!({"event": "quit"}));
    exit_soon();
}

async fn call(svc: &Service, method: &str, p: &Value) -> Result<Value> {
    let ok = || Ok(json!(true));
    if let Some(name) = crate::config::method_off(method) {
        anyhow::bail!("{name} is turned off in Settings > Features.");
    }
    match method {
        "identity" => {
            let mut v = serde_json::to_value(svc.identity())?;
            // The window compares this with its own version and replaces a service left running
            // from before an upgrade.
            v["version"] = json!(env!("CARGO_PKG_VERSION"));
            v["discoveryListening"] = json!(svc.discovery_listening());
            // The window hides what the sandbox can't do (menu entries, sending notifications).
            v["flatpak"] = json!(crate::flatpak::active());
            v["clipboardSync"] =
                json!(crate::clipsync::ACTIVE.load(std::sync::atomic::Ordering::Relaxed));
            // What the window shows: pages, palette entries and settings of features turned off go.
            let mut features = json!(crate::config::running_features());
            features["clipboard"] = json!(svc.feature_on(tether_core::plugins::Feature::Clipboard));
            v["features"] = features;
            Ok(v)
        }
        "received_list" => Ok(json!(crate::received::history())),
        "link_preview" => crate::linkpreview::preview(svc.data_dir(), s(p, "url")?).await,
        "open_url" => {
            crate::linkpreview::open(s(p, "url")?)?;
            ok()
        }
        // The window may only load files from its own folders, so a camera photo saved in
        // Downloads is shown from a copy next to the other full-size phone pictures.
        "photo_preview" => {
            let path = received_file(s(p, "path")?)?;
            Ok(json!(crate::phonefiles::preview_copy(svc, &path)?))
        }
        "received_open" | "received_show" => {
            let path = received_file(s(p, "path")?)?;
            let target = if method == "received_show" {
                path.parent().context("no parent folder")?
            } else {
                &path
            };
            crate::received::open(&target.to_string_lossy())?;
            ok()
        }
        "devices" => Ok(serde_json::to_value(svc.devices())?),
        "refresh" => {
            svc.refresh();
            ok()
        }
        "connect" => {
            let given = s(p, "address")?;
            let addr = crate::config::parse_addr(given).ok_or_else(|| {
                anyhow!("\"{given}\" isn't an address. It looks like 192.168.1.20.")
            })?;
            svc.add_manual_address(addr);
            ok()
        }
        "agent_call" => crate::agents::call(svc, p).await,
        "agents_status" => crate::agents::status(),
        "apps_status" => crate::apps::status(svc).await,
        "apps_pair_qr" => crate::apps::pairing::pair_qr(svc),
        "apps_pair_code" => {
            let address = p.get("address").and_then(Value::as_str);
            crate::apps::pairing::pair_code(svc, address, s(p, "code")?).await
        }
        "apps_cancel" => Ok(crate::apps::pairing::cancel()),
        "update_status" => Ok(crate::update::status()),
        "update_check" => crate::update::check(false).await,
        "update_install" => crate::update::install().await,
        "shutdown" => {
            exit_soon();
            ok()
        }
        "quit" => {
            info!("quitting at the window's request");
            quit_all();
            ok()
        }
        "window_shown" => {
            crate::tray::window_shown();
            ok()
        }
        "ui_pending" => Ok(crate::tray::take_pending()),
        // A fixed page, so the window can't be used to open arbitrary links.
        "tray_extension_open" => {
            crate::received::open(crate::tray::EXTENSION_URL)?;
            ok()
        }
        "seen_set" => {
            // thread id -> date of the newest message read in the window (JSON keys are text).
            let seen: std::collections::HashMap<String, i64> =
                serde_json::from_value(p.get("seen").cloned().unwrap_or(Value::Null))
                    .context("missing 'seen'")?;
            crate::tray::set_seen(
                seen.into_iter()
                    .filter_map(|(k, v)| Some((k.parse().ok()?, v)))
                    .collect(),
            );
            ok()
        }
        "commands_get" => Ok(json!(crate::config::Config::load()?.commands)),
        "commands_set" => {
            crate::config::save_settings(
                &json!({"commands":p.get("commands").context("missing commands")?}),
            )?;
            crate::computer::send_state(svc, None).await;
            ok()
        }
        "computer_status" => Ok(
            json!({"ringing":crate::computer::RINGING.load(std::sync::atomic::Ordering::SeqCst),"commands":crate::computer::OPEN_COMMANDS.swap(false,std::sync::atomic::Ordering::SeqCst)}),
        ),
        "computer_ring_stop" => {
            crate::computer::stop_ring();
            ok()
        }
        "settings_get" => crate::config::settings(),
        "settings_set" => {
            // Turning on start at login in the Flatpak waits for the desktop's permission dialog,
            // so keep it off the runtime's worker threads.
            let changes = p.clone();
            let restart =
                tokio::task::spawn_blocking(move || crate::config::save_settings(&changes))
                    .await??;
            if let Some(on) = p.get("mirror_notifications").and_then(Value::as_bool) {
                crate::notify::ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
                crate::tray::refresh();
            }
            if p.get("quiet_mode").is_some() || p.get("quiet_interval").is_some() {
                let cfg = crate::config::Config::load()?;
                crate::notify::set_quiet(cfg.quiet_mode, cfg.quiet_interval);
                crate::tray::refresh();
            }
            if let Some(on) = p.get("auto_update").and_then(Value::as_bool) {
                crate::update::set_auto(on);
            }
            if let Some(on) = p.get("filter_spam").and_then(Value::as_bool) {
                crate::spam::FILTER.store(on, std::sync::atomic::Ordering::Relaxed);
                crate::tray::refresh();
            }
            if let Some(on) = p.get("chats").and_then(Value::as_bool) {
                crate::chats::set_on(svc, on);
            }
            crate::debuglink::refresh(svc);
            if p.get("allow_ring") == Some(&json!(false)) {
                crate::computer::stop_ring();
            }
            crate::computer::send_state(svc, None).await;
            if restart {
                // The window starts a fresh service, which reads the new settings.
                exit_soon();
            }
            Ok(json!({"restart": restart}))
        }
        "scheduled_list" if !crate::config::running_features().messages => Ok(json!([])),
        "scheduled_list" => crate::schedule::list(svc),
        "schedule_add" => crate::schedule::add(svc, p),
        "schedule_edit" => crate::schedule::edit(p),
        "schedule_cancel" => crate::schedule::cancel(p),
        "apps_find_port" => Ok(crate::apps::pairing::find_pairing_port(svc)),
        "apps_doctor" => crate::apps::doctor(svc).await,
        "apps_download" => crate::apps::helper::download(svc),
        "apps_list" => crate::apps::list(svc).await,
        "apps_menu" => Ok(crate::apps::menu::entries()),
        "apps_menu_set" => {
            let on = p.get("on").and_then(Value::as_bool).unwrap_or(true);
            let icon = p.get("icon").and_then(Value::as_str).map(str::to_owned);
            let (package, name) = (s(p, "package")?.to_owned(), s(p, "name")?.to_owned());
            // In the Flatpak this waits on the desktop's portal dialog; keep it off the workers.
            tokio::task::spawn_blocking(move || {
                crate::apps::menu::set(&package, &name, icon.as_deref(), on)
            })
            .await?
        }
        "apps_open" => {
            let package = p.get("package").and_then(Value::as_str);
            let title = p.get("title").and_then(Value::as_str).unwrap_or("Phone");
            crate::apps::windows::open(svc, package, title).await
        }
        "call_status" => Ok(crate::calls::status()),
        "call_answer" => crate::calls::answer(p.get("id").and_then(Value::as_str))
            .await
            .map(|_| json!(true)),
        "call_hangup" => crate::calls::hangup(p.get("id").and_then(Value::as_str))
            .await
            .map(|_| json!(true)),
        "call_dial" => crate::calls::dial(s(p, "number")?)
            .await
            .map(|_| json!(true)),
        "call_audio_here" => crate::calls::audio_here().await.map(|_| json!(true)),
        "call_swap" => crate::calls::swap(p.get("id").and_then(Value::as_str))
            .await
            .map(|_| json!(true)),
        "call_tones" => crate::calls::tones(s(p, "tones")?)
            .await
            .map(|_| json!(true)),
        "call_mute" => {
            let on = p.get("muted").and_then(Value::as_bool).unwrap_or(true);
            crate::calls::mute(on).await.map(|_| json!(true))
        }
        "screen_pair" => crate::screen::pair(svc, s(p, "device")?),
        "screen_forget" => crate::screen::forget(svc),
        // Two-factor codes from the phone (docs/authenticator.md). `from`: window, cli or agent
        // (the default); the phone always asks its owner before answering an agent.
        "codes_status" => Ok(crate::codes::status(svc)),
        "codes_list" => {
            let current = p.get("current").and_then(Value::as_bool).unwrap_or(false);
            crate::codes::list(svc, current, crate::codes::from(p)).await
        }
        "code_get" => crate::codes::code(svc, s(p, "account")?, crate::codes::from(p)).await,
        "code_copy" => crate::codes::copy(svc, s(p, "account")?, crate::codes::from(p)).await,
        "codes_import" => crate::codes::import(svc, p).await,
        "codes_scan_screen" => crate::codes::scan_screen(svc).await,
        "apps_windows" => Ok(crate::apps::windows::list()),
        "apps_close" => Ok(crate::apps::windows::close(
            p.get("package").and_then(Value::as_str),
        )),
        _ => {
            // Checked after the method is known, so an unknown method says so rather than asking
            // for a device. No device has the empty id, so a missing one can't reach a phone.
            let given = s(p, "device");
            let dev = *given.as_ref().unwrap_or(&"");
            // In a block so an arm's `?` still reaches the missing-device check below.
            let result: Result<Value> = async {
                match method {
                    "keyboard" => {
                        let key: plugins::mousepad::Key = serde_json::from_value(p.clone())?;
                        let packet =
                            plugins::mousepad::request(&key).context("Invalid or empty key")?;
                        svc.send(dev, packet)?;
                        ok()
                    }
                    "device_data" => Ok(serde_json::to_value(svc.device_data(dev)?)?),
                    "threads" => Ok(serde_json::to_value(svc.threads(dev)?)?),
                    "thread" => Ok(serde_json::to_value(svc.thread(dev, i(p, "thread_id")?)?)?),
                    "chats" => Ok(crate::chats::list(dev)),
                    "chat_reply" => crate::chats::reply(svc, dev, s(p, "chat")?, s(p, "message")?),
                    "spam_list" => crate::spam::list(svc, dev),
                    "spam_mark" => {
                        let spam = p
                            .get("spam")
                            .and_then(Value::as_bool)
                            .context("spam must be true or false")?;
                        crate::spam::mark(svc, dev, i(p, "thread_id")?, spam)
                    }
                    "sms_search" => {
                        let limit = p
                            .get("limit")
                            .and_then(Value::as_u64)
                            .unwrap_or(60)
                            .min(200);
                        Ok(serde_json::to_value(svc.search_messages(
                            dev,
                            s(p, "query")?,
                            limit as usize,
                        )?)?)
                    }
                    "contacts" => {
                        let dir = svc.contact_photo_dir(dev);
                        Ok(json!(svc
                            .contacts(dev)?
                            .into_iter()
                            .map(|(name, number, photo)| {
                                let photo = photo.zip(dir.as_ref()).map(|(f, d)| d.join(f));
                                json!({"name": name, "number": number, "photo": photo})
                            })
                            .collect::<Vec<_>>()))
                    }
                    "contact_name" => Ok(json!(svc.contact_name(dev, s(p, "number")?))),
                    "request_thread" => {
                        let before = p.get("before").and_then(Value::as_i64);
                        let count = p.get("count").and_then(Value::as_i64);
                        svc.send(
                            dev,
                            sms::request_conversation(i(p, "thread_id")?, before, count),
                        )?;
                        ok()
                    }
                    "request_threads" => {
                        svc.send(dev, sms::request_conversations())?;
                        ok()
                    }
                    "pair" => Ok(svc.pair(dev).map(|_| json!(true))?),
                    "accept" => Ok(svc.accept_pair(dev).map(|_| json!(true))?),
                    "reject" => Ok(svc.reject_pair(dev).map(|_| json!(true))?),
                    "unpair" => Ok(svc.unpair(dev).map(|_| json!(true))?),
                    "ping" => Ok(svc.send(dev, plugins::ping()).map(|_| json!(true))?),
                    "ring" => Ok(svc.send(dev, plugins::ring_phone()).map(|_| json!(true))?),
                    "photo_take" => Ok(svc.take_photo(dev).map(|_| json!(true))?),
                    "mute" => Ok(svc
                        .send(dev, telephony::mute_ringer())
                        .map(|_| json!(true))?),
                    "sms_send" => {
                        let to: Vec<String> = serde_json::from_value(
                            p.get("addresses").cloned().unwrap_or(Value::Null),
                        )
                        .context("missing 'addresses'")?;
                        let sub = p.get("sub_id").and_then(Value::as_i64);
                        // Optional `attachments`: file paths, which make it a picture message.
                        let paths: Vec<String> = serde_json::from_value(
                            p.get("attachments").cloned().unwrap_or(json!([])),
                        )
                        .context("'attachments' must be a list of file paths")?;
                        if paths.is_empty() {
                            svc.send(dev, sms::send(&to, s(p, "body")?, sub))?;
                        } else {
                            let files = tokio::task::spawn_blocking(move || {
                                paths
                                    .iter()
                                    .map(|p| crate::mms::load(Path::new(p)).map(|(a, _)| a))
                                    .collect::<Result<Vec<_>>>()
                            })
                            .await??;
                            let body = p.get("body").and_then(Value::as_str).unwrap_or("");
                            svc.send(dev, plugins::mms::send(&to, body, sub, &files)?)?;
                        }
                        ok()
                    }
                    "sms_attachment_check" => {
                        let path = s(p, "path")?.to_string();
                        tokio::task::spawn_blocking(move || crate::mms::preview(Path::new(&path)))
                            .await?
                    }
                    "notification_dismiss" => Ok(svc
                        .send(dev, notification::dismiss(s(p, "id")?))
                        .map(|_| json!(true))?),
                    "notification_reply" => Ok(svc
                        .send(
                            dev,
                            notification::reply(s(p, "reply_id")?, s(p, "message")?),
                        )
                        .map(|_| json!(true))?),
                    "notification_action" => Ok(svc
                        .send(dev, notification::action(s(p, "id")?, s(p, "action")?))
                        .map(|_| json!(true))?),
                    "clipboard" => Ok(svc
                        .send(dev, plugins::clipboard(s(p, "content")?))
                        .map(|_| json!(true))?),
                    "share_url" => Ok(svc
                        .send(dev, plugins::share_url(s(p, "url")?))
                        .map(|_| json!(true))?),
                    "share_text" => Ok(svc
                        .send(dev, plugins::share_text(s(p, "text")?))
                        .map(|_| json!(true))?),
                    "sms_attachment" => {
                        let path =
                            svc.sms_attachment(dev, i(p, "part_id")?, s(p, "unique_identifier")?)?;
                        Ok(json!({"path": path.map(|p| p.to_string_lossy().into_owned())}))
                    }
                    "sms_attachment_save" => {
                        // Up to 200 MB: copied off the async workers.
                        let (svc, uid) = (svc.clone(), s(p, "unique_identifier")?.to_string());
                        let to = tokio::task::spawn_blocking(move || svc.save_attachment(&uid))
                            .await??;
                        Ok(json!({"path": to.to_string_lossy()}))
                    }
                    "media_action" => {
                        let pkt = plugins::mpris::action(s(p, "player")?, s(p, "action")?)
                            .ok_or_else(|| anyhow!("Unknown media action"))?;
                        svc.send(dev, pkt)?;
                        ok()
                    }
                    "media_volume" => Ok(svc
                        .send(
                            dev,
                            plugins::mpris::set_volume(s(p, "player")?, i(p, "volume")?),
                        )
                        .map(|_| json!(true))?),
                    "media_seek" => Ok(svc
                        .send(
                            dev,
                            plugins::mpris::set_position(s(p, "player")?, i(p, "position_ms")?),
                        )
                        .map(|_| json!(true))?),
                    "files_list" => {
                        crate::phonefiles::list_files(
                            svc,
                            dev,
                            p.get("path").and_then(Value::as_str),
                        )
                        .await
                    }
                    "file_operation" => {
                        crate::phonefiles::file_operation(
                            svc,
                            dev,
                            s(p, "action")?,
                            s(p, "path")?,
                            p.get("target").and_then(Value::as_str),
                            p.get("directory").and_then(Value::as_bool).unwrap_or(false),
                        )
                        .await
                    }
                    "photos_list" => crate::phonefiles::list_photos(svc, dev).await,
                    "photos_thumbs" => {
                        let paths: Vec<String> =
                            serde_json::from_value(p.get("paths").cloned().unwrap_or(Value::Null))
                                .context("missing 'paths'")?;
                        crate::phonefiles::thumbs(svc, dev, &paths).await
                    }
                    "photo_get" => {
                        let to = crate::phonefiles::full_picture(svc, dev, s(p, "path")?).await?;
                        Ok(json!({"path": to.to_string_lossy()}))
                    }
                    "photo_copy" => {
                        crate::phonefiles::copy_picture(svc, dev, s(p, "path")?).await?;
                        ok()
                    }
                    "photo_save" => {
                        let to = crate::phonefiles::save_picture(svc, dev, s(p, "path")?).await?;
                        Ok(json!({"path": to.to_string_lossy()}))
                    }
                    "screenshot_copy" => {
                        crate::phonefiles::copy_screenshot(svc, dev).await?;
                        ok()
                    }
                    "screenshot_save" => {
                        let to = crate::phonefiles::save_screenshot(svc, dev).await?;
                        Ok(json!({"path": to.to_string_lossy()}))
                    }
                    "share_files" => {
                        let paths: Vec<std::path::PathBuf> = serde_json::from_value(
                            p.get("paths").cloned().context("missing paths")?,
                        )?;
                        if paths.is_empty() || paths.len() > 256 {
                            anyhow::bail!("Choose between 1 and 256 files");
                        }
                        Ok(json!({"bytes": svc.share_files(dev, &paths).await?}))
                    }
                    "share_file" => {
                        let n = svc.share_file(dev, Path::new(s(p, "path")?)).await?;
                        Ok(json!({"bytes": n}))
                    }
                    _ => Err(UnknownMethod(method.to_string()).into()),
                }
            }
            .await;
            match (given, result) {
                (_, Err(e)) if e.is::<UnknownMethod>() => Err(e),
                (Err(e), _) => Err(e),
                (Ok(_), result) => result,
            }
        }
    }
}

#[derive(Debug)]
struct UnknownMethod(String);

impl std::fmt::Display for UnknownMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Unknown method '{}'", self.0)
    }
}

impl std::error::Error for UnknownMethod {}

// fill_buf bounds allocation even when a client never sends a newline.
const MAX_REQUEST_LINE: usize = 1024 * 1024;
async fn request_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            return Ok((!line.is_empty()).then_some(line));
        }
        let count = bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(bytes.len(), |n| n + 1);
        if line.len() + count > MAX_REQUEST_LINE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "request line exceeds 1 MiB",
            ));
        }
        let done = bytes[count - 1] == b'\n';
        line.extend_from_slice(&bytes[..count]);
        reader.consume(count);
        if done {
            return Ok(Some(line));
        }
    }
}
#[cfg(test)]
mod limit_tests {
    use super::*;

    #[tokio::test]
    async fn a_client_that_fell_behind_keeps_getting_events() {
        let (bus, rx) = tokio::sync::broadcast::channel::<Value>(1);
        let (tx, mut client) = mpsc::channel(8);
        // Two events into a one-slot channel before anyone reads: the first is lost (Lagged).
        bus.send(json!(1)).ok();
        bus.send(json!(2)).ok();
        let task = tokio::spawn(forward_broadcast(rx, tx, |v| v));
        assert_eq!(client.recv().await, Some(json!({"event": "resync"})));
        assert_eq!(client.recv().await, Some(json!(2)));
        bus.send(json!(3)).ok();
        let next = tokio::time::timeout(std::time::Duration::from_secs(5), client.recv()).await;
        assert_eq!(next.ok().flatten(), Some(json!(3)));
        drop(bus);
        assert!(task.await.is_ok());
    }

    #[test]
    fn bad_requests_get_a_reason_and_their_id() {
        let bad = |line: &str| parse_request(line.as_bytes()).unwrap_err();
        assert_eq!(bad("{nope").0, Value::Null);
        assert_eq!(bad("[1]").1, "A request must be a JSON object");
        assert_eq!(
            bad(r#"{"id":4,"method":7}"#),
            (json!(4), "'method' must be a string".into())
        );
        assert_eq!(
            bad(r#"{"id":4.5,"method":"x"}"#).1,
            "'id' must be a number or a string"
        );
        assert_eq!(bad(r#"{"id":"a","method":"x","params":[]}"#).0, json!("a"));
        let (id, method, params) = parse_request(br#"{"id":2,"method":"devices"}"#).unwrap();
        assert_eq!(
            (id, method.as_str(), params),
            (json!(2), "devices", json!({}))
        );
        let e = anyhow::Error::from(tether_core::Error::NotConnected("x".into()));
        assert!(human_error(&e).starts_with("The phone isn't connected"));
        let e = anyhow::Error::from(tether_core::Error::Protocol("no pairing request".into()));
        assert_eq!(human_error(&e), "No pairing request.");
        let e =
            anyhow::Error::from(tether_core::Error::NotConnected("x".into())).context("Own words");
        assert_eq!(human_error(&e), "Own words: device x is not connected");
        assert_eq!(
            s(&json!({"k": 1}), "k").unwrap_err().to_string(),
            "'k' must be text"
        );
        assert_eq!(
            i(&json!({"k": "1"}), "k").unwrap_err().to_string(),
            "'k' must be a whole number"
        );
    }
    #[tokio::test]
    async fn request_lines_are_bounded() {
        let bytes = vec![b'x'; MAX_REQUEST_LINE + 1];
        assert_eq!(
            request_line(&mut BufReader::new(bytes.as_slice()))
                .await
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
        let mut exact = vec![b' '; MAX_REQUEST_LINE];
        *exact.last_mut().unwrap() = b'\n';
        assert_eq!(
            request_line(&mut BufReader::new(exact.as_slice()))
                .await
                .unwrap()
                .unwrap()
                .len(),
            MAX_REQUEST_LINE
        );
        let mut reader = BufReader::new(&b"one\ntwo\n"[..]);
        assert_eq!(request_line(&mut reader).await.unwrap().unwrap(), b"one\n");
        assert_eq!(request_line(&mut reader).await.unwrap().unwrap(), b"two\n");
    }
}
