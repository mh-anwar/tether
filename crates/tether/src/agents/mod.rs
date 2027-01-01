//! AI agents (Claude Code, Codex, any MCP client) reach the phone through `tether mcp`, which
//! forwards each tool call here as the API method `agent_call`. Everything that decides what an
//! agent may do lives in the service, not in the MCP process: the switches in Settings > Agents,
//! the Allow/Deny pop-up before a text goes out, and the recent-activity list. See docs/agents.md
//! and docs/decisions.md ("Agents").

mod activity;
mod approval;
mod pending;
mod tools;

pub(crate) use pending::{save_permissions, shutdown};

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use crate::config::Config;
use activity::{record, Outcome};
use anyhow::{anyhow, bail, Context, Result};
use approval::{approve, Declined, CODE_REFUSED};
use serde_json::{json, Value};
use tether_core::{
    packet::now_millis,
    plugins::{self, sms, Update},
    Event, PairState, Service,
};
pub use tools::{tool, tools, Tool};
use tools::{Perm, MAX_CLIPBOARD, MAX_RECIPIENTS, MAX_TEXT};

/// The API method `agent_call`: `{tool, arguments, client}`. Errors are sentences the agent shows
/// its user, so a turned-off switch says which one.
pub async fn call(svc: &Service, p: &Value) -> Result<Value> {
    let name = p
        .get("tool")
        .and_then(Value::as_str)
        .context("missing 'tool'")?;
    let tool = tool(name).ok_or_else(|| anyhow!("Tether has no tool called \"{name}\"."))?;
    let client = client_name(p.get("client").and_then(Value::as_str));
    let args = match p.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(a @ Value::Object(_)) => a.clone(),
        Some(_) => bail!("The arguments must be an object."),
    };
    let (pending, cfg) = pending::Pending::start(&tool, &client)?;
    match pending.run(run(svc, &tool, &args, &client, &cfg)).await? {
        Ok(v) => {
            record(&tool, &client, Outcome::Allowed, None);
            Ok(v)
        }
        Err(e) if e.is::<Declined>() => {
            record(&tool, &client, Outcome::Denied, Some(e.to_string()));
            Err(anyhow!(approval::declined_message(&e)))
        }
        Err(e) => {
            record(&tool, &client, Outcome::Failed, failure_note(&tool, &e));
            Err(e)
        }
    }
}

/// Why a switch refuses this call, in short for the activity list and in full for the agent.
fn refused(tool: &Tool, cfg: &Config) -> Option<(String, String)> {
    if !cfg.agents_enabled {
        return Some((
            "Agents are off".into(),
            "Agents are turned off in Tether. The user can turn them on in the Tether window, Settings > Agents.".into(),
        ));
    }
    if !tool.perm.allowed(cfg) {
        let label = tool.perm.label();
        return Some((
            format!("\"{label}\" is off"),
            format!("\"{label}\" is off for agents in Tether. The user can turn it on in the Tether window, Settings > Agents."),
        ));
    }
    let name = tool.feature_off(cfg)?;
    Some((
        format!("\"{name}\" is turned off"),
        format!("\"{name}\" is turned off in Tether. The user can turn it on in the Tether window, Settings > Features."),
    ))
}

/// Why a call didn't work, for the activity list, which never holds what was read or sent. An error
/// from a tool that handles messages, contacts, files or accounts can quote them ("No contact is
/// called ...", the list of accounts), so of those only the phone's own state is kept.
fn failure_note(tool: &Tool, e: &anyhow::Error) -> Option<String> {
    use tether_core::Error as E;
    let phone_state = matches!(
        e.downcast_ref::<E>(),
        Some(E::NotConnected(_) | E::NotPaired(_) | E::Timeout | E::FeatureOff(_))
    );
    (phone_state || matches!(tool.perm, Perm::Basic | Perm::Debug))
        .then(|| crate::api::human_error(e))
}

/// Always asked as an agent: the phone asks its owner first when "Ask on my phone before an agent
/// gets a code" is on (docs/authenticator.md). The answer leaves out the next code, which the
/// window shows near the end of a period.
async fn two_factor_code(svc: &Service, search: &str) -> Result<Value> {
    let list = crate::codes::list(svc, false, "agent").await?;
    let accounts = list["accounts"].as_array().cloned().unwrap_or_default();
    if accounts.is_empty() {
        bail!("There are no two-factor accounts in the Tether app on the phone.");
    }
    let account = crate::codes::pick(&accounts, search).map_err(|e| {
        let all: Vec<String> = accounts.iter().map(crate::codes::label).collect();
        anyhow!("{e} The accounts: {}.", all.join(", "))
    })?;
    let id = account["id"].as_str().unwrap_or_default();
    let got = crate::codes::code(svc, id, "agent").await.map_err(|e| {
        if e.is::<crate::codes::Refused>() {
            anyhow::Error::new(Declined(CODE_REFUSED))
        } else {
            e
        }
    })?;
    let mut v = json!({"account": crate::codes::label(account), "code": got["code"]});
    if let Some(left) = got.get("left").and_then(Value::as_u64) {
        v["valid_for_seconds"] = json!(left);
    }
    Ok(v)
}

async fn run(svc: &Service, tool: &Tool, a: &Value, client: &str, cfg: &Config) -> Result<Value> {
    if tool.name == "phone_status" {
        return Ok(phone_status(svc));
    }
    if tool.name == "get_two_factor_code" {
        return two_factor_code(svc, text(a, "account")?).await;
    }
    if tool.name == "debug_phone" {
        return crate::apps::debug_connection(svc).await;
    }
    let dev = pick_phone(svc, a.get("phone").and_then(Value::as_str))?;
    let ok = |done: String| Ok(json!({"done": true, "message": done}));
    match tool.name {
        "phone_screenshot" | "phone_tap" | "phone_swipe" | "phone_type" | "phone_key" => {
            phone_screen(svc, &dev, tool.name, a).await
        }
        "recent_notifications" => {
            let mut list: Vec<_> = svc.device_data(&dev)?.notifications.into_values().collect();
            list.sort_by_key(|n| std::cmp::Reverse(n.time));
            list.truncate(limit(a, 20)?);
            Ok(json!({"notifications": list.iter().map(|n| json!({
                "app": n.app, "title": n.title, "text": n.text, "time": iso_time(n.time),
            })).collect::<Vec<_>>()}))
        }
        "list_conversations" => {
            let mut heads = svc.threads(&dev)?;
            // Spam is mostly bait; an agent has no use for it.
            let spam = crate::spam::threads(svc, &dev)?;
            heads.retain(|m| !spam.contains(&m.thread_id));
            heads.truncate(limit(a, 20)?);
            Ok(json!({"conversations": heads.iter().map(|m| json!({
                "thread_id": m.thread_id,
                "with": people(svc, &dev, m),
                "last_message": message(svc, &dev, m, false),
                "unread": m.read == 0 && !from_me(m.kind),
            })).collect::<Vec<_>>()}))
        }
        "read_conversation" => {
            let thread_id = a
                .get("thread_id")
                .and_then(Value::as_i64)
                .context("thread_id must be a whole number from list_conversations.")?;
            let mut msgs = svc.thread(&dev, thread_id)?;
            if msgs.is_empty() {
                bail!("No conversation {thread_id}. list_conversations gives the thread ids.");
            }
            let n = limit(a, 30)?;
            let skip = msgs.len().saturating_sub(n);
            msgs.drain(..skip);
            let group = msgs.last().is_some_and(|m| m.addresses.len() > 1);
            Ok(json!({
                "thread_id": thread_id,
                "with": msgs.last().map(|m| people(svc, &dev, m)),
                "messages": msgs.iter().map(|m| message(svc, &dev, m, group)).collect::<Vec<_>>(),
            }))
        }
        "list_chats" => {
            let app = a.get("app").and_then(Value::as_str);
            let list = crate::chats::for_agent(&dev, app, limit(a, 20)?);
            Ok(json!({"chats": list}))
        }
        "read_chat" => crate::chats::read_for_agent(&dev, text(a, "chat_id")?, limit(a, 30)?),
        "search_messages" => {
            let q = text(a, "query")?;
            let n = limit(a, 20)?;
            let spam = crate::spam::threads(svc, &dev)?;
            // Spam is left out after the search, so ask for more than is wanted.
            let mut found: Vec<(i64, Value)> = svc
                .search_messages(&dev, q, n + 200)?
                .iter()
                .filter(|m| !spam.contains(&m.thread_id))
                .map(|m| {
                    let mut v = message(svc, &dev, m, false);
                    v["app"] = json!("Text");
                    v["thread_id"] = json!(m.thread_id);
                    v["with"] = json!(people(svc, &dev, m));
                    (m.date, v)
                })
                .chain(crate::chats::search_for_agent(&dev, q))
                .collect();
            found.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
            found.truncate(n);
            Ok(json!({"messages": found.into_iter().map(|(_, v)| v).collect::<Vec<_>>()}))
        }
        "reply_in_chat" => {
            let chat = text(a, "chat_id")?;
            let body = text(a, "message")?;
            if body.chars().count() > MAX_TEXT {
                bail!("The message is longer than {MAX_TEXT} characters.");
            }
            // Before asking the user: a chat that can't be answered needs no pop-up.
            let (title, app) = crate::chats::answerable(&dev, chat)?;
            if cfg.agents_confirm_send {
                let summary = format!("{client} wants to reply on {app}");
                approve(&summary, svc, &dev, &title, body).await?;
            }
            crate::chats::reply(svc, &dev, chat, body)?;
            ok(format!(
                "The phone is sending the reply to {title} on {app}."
            ))
        }
        "find_contact" => {
            let q = text(a, "query")?;
            Ok(json!({"contacts": find_contacts(&name_numbers(svc.contacts(&dev)?), q)}))
        }
        "send_text" => {
            let body = text(a, "message")?;
            if body.chars().count() > MAX_TEXT {
                bail!("The message is longer than {MAX_TEXT} characters.");
            }
            let to = recipients(svc, &dev, a)?;
            if cfg.agents_confirm_send {
                let summary = format!("{client} wants to send a text");
                approve(&summary, svc, &dev, &names_of(&to), body).await?;
            }
            let numbers: Vec<String> = to.iter().map(|(n, _)| n.clone()).collect();
            svc.send(&dev, sms::send(&numbers, body, None))?;
            // KDE Connect reports no delivery; the text shows in the conversation once the phone sends it.
            ok(format!(
                "The phone is sending the text to {}.",
                names_of(&to)
            ))
        }
        "get_phone_clipboard" => {
            let got = CLIPBOARDS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&dev)
                .cloned();
            match got {
                Some((text, at)) => Ok(json!({"text": text, "shared_at": iso_time(at)})),
                None => bail!("The phone hasn't shared its clipboard since Tether started. On Android 10 and later, the user taps \"Send clipboard\" in KDE Connect's notification or menu."),
            }
        }
        "set_phone_clipboard" => {
            let t = text(a, "text")?;
            if t.len() > MAX_CLIPBOARD {
                bail!("That's too much text for the clipboard.");
            }
            svc.send(&dev, plugins::clipboard(t))?;
            ok("Copied to the phone's clipboard.".into())
        }
        "send_file_to_phone" => {
            let path = std::path::PathBuf::from(text(a, "path")?);
            if !path.is_absolute() {
                bail!("Give the file's absolute path, starting with /.");
            }
            if !path.is_file() {
                bail!("There's no file at {}.", path.display());
            }
            let bytes = svc.share_file(&dev, &path).await?;
            ok(format!(
                "Sent {} ({bytes} bytes) to the phone.",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ))
        }
        "send_link_to_phone" => {
            let url = text(a, "url")?;
            let parsed = url::Url::parse(url).map_err(|_| anyhow!("That isn't a web link."))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                bail!("Only http:// and https:// links can be sent.");
            }
            svc.send(&dev, plugins::share_url(url))?;
            ok("The link is opening on the phone.".into())
        }
        "ring_phone" => {
            svc.send(&dev, plugins::ring_phone())?;
            ok("The phone is ringing. The user stops it on the phone.".into())
        }
        "media_control" => {
            let players = svc.device_data(&dev)?.media;
            let player = players
                .values()
                .find(|p| p.is_playing)
                .or(players.values().next())
                .context("Nothing is playing on the phone, and no media app is open there.")?;
            let pkt = media_command(player, a)?;
            svc.send(&dev, pkt)?;
            ok(format!("Sent the media request to {}.", player.name))
        }
        "list_phone_apps" | "open_phone_app" => {
            use crate::{apps, screen};
            let want = (tool.name == "open_phone_app")
                .then(|| text(a, "app"))
                .transpose()?;
            // List and open on the same connection, even if another phone connects meanwhile.
            enum Target {
                Companion(std::sync::Arc<screen::Link>),
                Adb(String),
            }
            let (target, apps) = match screen::agent_link(svc, &dev).await? {
                Some(link) => {
                    let apps = screen::launchers(&link).await?;
                    (Target::Companion(link), apps)
                }
                None => {
                    let serial = apps::agent_serial(svc, &dev).await?;
                    let apps = apps::list_adb(serial.clone()).await?;
                    (Target::Adb(serial), apps)
                }
            };
            let Some(want) = want else {
                let list: Vec<_> = apps
                    .iter()
                    .map(|app| json!({"name": app.name, "package": app.package}))
                    .collect();
                return Ok(json!({"apps": list}));
            };
            let app = pick_app(&apps, want)?;
            let package = Some(app.package.as_str());
            let r = match target {
                Target::Companion(link) => screen::open_on(svc, &link, package).await?,
                Target::Adb(serial) => apps::windows::open_adb(serial, package, &app.name).await?,
            };
            if r["alreadyOpen"] == true {
                ok(format!("{} is already open.", app.name))
            } else if r["sharedScreen"] == true {
                ok(format!(
                    "Requested {} on the phone. Android may ask the user to share the screen.",
                    app.name
                ))
            } else {
                ok(format!(
                    "Opening {} in a window on this computer.",
                    app.name
                ))
            }
        }
        other => bail!("Tether has no tool called \"{other}\"."),
    }
}

async fn phone_screen(svc: &Service, dev: &str, name: &str, args: &Value) -> Result<Value> {
    use crate::screen;
    let link = screen::agent_link(svc, dev)
        .await?
        .context("Set up the Tether companion on the Apps page to use Phone screen.")?;
    let Some(frame) = link.shared_frame() else {
        match link.sharing().as_str() {
            "denied" | "stopped" => bail!("Screen sharing was declined or stopped. Ask the user to share again in Phone screen."),
            _ if !link.watching() && name == "phone_screenshot" => {
                screen::open_on(svc, &link, None).await?;
            }
            _ if !link.watching() => bail!("Open Phone screen and start sharing first. No input was sent."),
            _ => {}
        }
        return Ok(
            json!({"waiting":true, "message":"Waiting for the phone to share its screen. Answer Android's question on the phone if shown, then retry. No input was sent."}),
        );
    };
    let kind = match name {
        "phone_screenshot" => return Ok(json!({"jpeg": crate::codes::base64(&frame)})),
        "phone_tap" => "tap",
        "phone_swipe" => "swipe",
        "phone_type" => "text",
        "phone_key" if matches!(args["key"].as_str(), Some("back" | "home")) => "key",
        _ => bail!("Choose back or home."),
    };
    let mut input = args.clone();
    input["type"] = json!(kind);
    link.agent_input(&input).await?;
    Ok(json!({"sent": true}))
}

fn pick_app<'a>(
    apps: &'a [crate::apps::PhoneApp],
    want: &str,
) -> Result<&'a crate::apps::PhoneApp> {
    if let Some(app) = apps.iter().find(|app| app.package == want) {
        return Ok(app);
    }
    let lower = want.to_lowercase();
    let mut matches = apps.iter().filter(|app| app.name.to_lowercase() == lower);
    let app = matches
        .next()
        .context("No app has that exact name. Choose a package from list_phone_apps.")?;
    if matches.next().is_some() {
        bail!("Several apps have that name. Choose a package from list_phone_apps.");
    }
    Ok(app)
}

fn media_command(player: &plugins::mpris::Player, a: &Value) -> Result<tether_core::Packet> {
    use plugins::mpris;
    let action = match text(a, "action")? {
        "play" => "Play",
        "pause" => "Pause",
        "play_pause" => "PlayPause",
        "next" => "Next",
        "previous" => "Previous",
        "stop" => "Stop",
        "seek" => {
            let ms = a["position_ms"]
                .as_i64()
                .filter(|ms| (0..=mpris::MAX_MEDIA_MS).contains(ms))
                .context("Give position_ms as a whole number of milliseconds from the start.")?;
            if !player.can_seek {
                bail!("This player doesn't allow seeking.");
            }
            if player.length_ms > 0 && ms > player.length_ms {
                bail!("That position is past the end of the track.");
            }
            return Ok(mpris::set_position(&player.name, ms));
        }
        "set_volume" => {
            let volume = a["volume"]
                .as_i64()
                .filter(|v| (0..=100).contains(v))
                .context("Give volume as a whole percent from 0 to 100.")?;
            return Ok(mpris::set_volume(&player.name, volume));
        }
        _ => bail!("Choose play, pause, play_pause, next, previous, stop, seek or set_volume."),
    };
    mpris::action(&player.name, action).context("Unknown media action")
}

fn text<'a>(a: &'a Value, key: &str) -> Result<&'a str> {
    a.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow!("'{key}' must be non-empty text."))
}

fn limit(a: &Value, default: usize) -> Result<usize> {
    match a.get("limit") {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=100).contains(n))
            .map(|n| n as usize)
            .context("limit must be a whole number from 1 to 100."),
    }
}

/// The paired phone a tool acts on: the one named, else the only paired one, else the only
/// connected one among several.
fn pick_phone(svc: &Service, wanted: Option<&str>) -> Result<String> {
    let paired: Vec<_> = svc
        .devices()
        .into_iter()
        .filter(|d| d.pair == PairState::Paired)
        .collect();
    if paired.is_empty() {
        bail!("No phone is paired with Tether yet. The user pairs one in the Tether window.");
    }
    if let Some(w) = wanted.filter(|w| !w.trim().is_empty()) {
        let list: Vec<Value> = paired
            .iter()
            .map(|d| json!({"id": d.id, "name": d.name}))
            .collect();
        return crate::client::pick(&list, w).map(|d| d["id"].as_str().unwrap_or("").to_string());
    }
    let connected: Vec<_> = paired.iter().filter(|d| d.connected).collect();
    match (paired.as_slice(), connected.as_slice()) {
        ([one], _) => Ok(one.id.clone()),
        (_, [one]) => Ok(one.id.clone()),
        _ => bail!(
            "More than one phone is paired: {}. Say which with \"phone\".",
            paired
                .iter()
                .map(|d| d.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn phone_status(svc: &Service) -> Value {
    let phones: Vec<Value> = svc
        .devices()
        .into_iter()
        .filter(|d| d.pair == PairState::Paired)
        .map(|d| {
            let data = svc.device_data(&d.id).unwrap_or_default();
            let playing = data
                .media
                .values()
                .find(|p| p.is_playing)
                .map(|p| json!({"app": p.name, "title": p.title, "artist": p.artist}));
            json!({
                "name": d.name,
                "connected": d.connected,
                "last_seen": d.last_seen.map(iso_time),
                "battery": data.battery.map(|b| json!({"percent": b.charge, "charging": b.charging})),
                "signal": data.signal.values().next().map(|s| json!({"network": s.network_type, "bars_of_4": s.strength})),
                "playing": playing,
            })
        })
        .collect();
    if phones.is_empty() {
        return json!({"phones": [], "note": "No phone is paired with Tether yet."});
    }
    json!({"phones": phones})
}

/// Whether the person wrote it, from Android's message type: 1 received, 2 sent, 4 outbox, 5
/// failed, 6 queued.
pub(crate) fn from_me(kind: i64) -> bool {
    matches!(kind, 2 | 4 | 5 | 6)
}

fn people(svc: &Service, dev: &str, m: &sms::Message) -> Vec<Value> {
    m.addresses
        .iter()
        .map(|a| json!({"number": a.address, "name": svc.contact_name(dev, &a.address)}))
        .collect()
}

/// One message as agents see it; `group` adds who sent each received one.
fn message(svc: &Service, dev: &str, m: &sms::Message, group: bool) -> Value {
    let mut v = json!({
        "from_me": from_me(m.kind),
        "text": m.body,
        "time": iso_time(m.date),
    });
    if group && !from_me(m.kind) {
        if let Some(a) = m.addresses.first() {
            v["from"] = json!(svc
                .contact_name(dev, &a.address)
                .unwrap_or_else(|| a.address.clone()));
        }
    }
    if !m.attachments.is_empty() {
        v["attachments"] = json!(m.attachments.len());
    }
    v
}

fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// Agents get names and numbers only; contact pictures stay with the window.
fn name_numbers(all: Vec<(String, String, Option<String>)>) -> Vec<(String, String)> {
    all.into_iter()
        .map(|(name, number, _)| (name, number))
        .collect()
}

fn find_contacts(all: &[(String, String)], q: &str) -> Vec<Value> {
    let ql = q.trim().to_lowercase();
    let qd = digits(q);
    all.iter()
        .filter(|(name, number)| {
            name.to_lowercase().contains(&ql) || (qd.len() >= 3 && digits(number).contains(&qd))
        })
        .take(20)
        .map(|(name, number)| json!({"name": name, "number": number}))
        .collect()
}

/// Numbers to text with the name shown for each: a number as given, or a contact whose whole
/// name matches (never a guess between several).
fn recipients(svc: &Service, dev: &str, a: &Value) -> Result<Vec<(String, Option<String>)>> {
    let given: Vec<String> = match a.get("to") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(v @ Value::Array(_)) => serde_json::from_value(v.clone())
            .map_err(|_| anyhow!("'to' must be a list of phone numbers or contact names."))?,
        _ => bail!("'to' must be a list of phone numbers or contact names."),
    };
    if given.is_empty() || given.len() > MAX_RECIPIENTS {
        bail!("Give between 1 and {MAX_RECIPIENTS} recipients.");
    }
    let contacts = name_numbers(svc.contacts(dev)?);
    given
        .iter()
        .map(|g| {
            let g = g.trim();
            let looks_like_number = !g.is_empty()
                && g.chars()
                    .all(|c| c.is_ascii_digit() || " +-().".contains(c))
                && digits(g).len() >= 3;
            if looks_like_number {
                return Ok((g.to_string(), svc.contact_name(dev, g)));
            }
            let gl = g.to_lowercase();
            let mut numbers: Vec<&(String, String)> = contacts
                .iter()
                .filter(|(n, _)| n.to_lowercase() == gl)
                .collect();
            numbers.dedup_by(|a, b| digits(&a.1) == digits(&b.1));
            match numbers.as_slice() {
                [(name, number)] => Ok((number.clone(), Some(name.clone()))),
                [] => bail!("No contact is called \"{g}\". Use find_contact, or give the number."),
                many => bail!(
                    "\"{g}\" has more than one number: {}. Give the number to use.",
                    many.iter()
                        .map(|(_, n)| n.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        })
        .collect()
}

fn names_of(to: &[(String, Option<String>)]) -> String {
    to.iter()
        .map(|(n, name)| match name {
            Some(name) => format!("{name} ({n})"),
            None => n.clone(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The agent's own name for itself (MCP `clientInfo`), kept short and printable: it is shown in
/// the pop-up and the activity list.
fn client_name(given: Option<&str>) -> String {
    let clean: String = given
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect();
    match clean.trim() {
        "" => "An agent".into(),
        s => s.into(),
    }
}

// ---------- the phone's clipboard ----------

/// The newest clipboard text each phone shared, with when (ms). Memory only: it's whatever the
/// person copied last, so it never touches the disk.
static CLIPBOARDS: LazyLock<Mutex<HashMap<String, (String, i64)>>> =
    LazyLock::new(Default::default);

pub async fn watch(service: Service) {
    let mut events = service.subscribe();
    loop {
        match events.recv().await {
            Ok(Event::Update {
                device_id,
                update: Update::Clipboard { content, .. },
            }) => {
                CLIPBOARDS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(device_id, (content, now_millis()));
            }
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
}

/// The API method `agents_status`, for Settings > Agents: the setup lines and recent activity.
pub fn status() -> Result<Value> {
    let activity = activity::recent();
    Ok(
        json!({"pending": pending::count(), "setup": setup()?, "activity": activity, "debug": crate::debuglink::status()}),
    )
}

/// The command that starts `tether mcp` on this install, and the lines to paste into each agent.
fn setup() -> Result<Value> {
    let argv: Vec<String> = if crate::flatpak::active() {
        let id = std::env::var("FLATPAK_ID")
            .ok()
            .filter(|i| !i.is_empty())
            .unwrap_or_else(|| "io.github.mh_anwar.Tether".into());
        ["flatpak", "run", "--command=tether", &id, "mcp"]
            .map(String::from)
            .to_vec()
    } else {
        let (prog, lead) = crate::autostart::cli_command()?;
        std::iter::once(prog)
            .chain(lead.into_iter().map(String::from))
            .chain(["mcp".to_string()])
            .collect()
    };
    let shell = argv
        .iter()
        .map(|a| crate::exec::shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    // By hand so "command" comes before "args", the order every app's documentation shows.
    let json_config = format!(
        "{{\n  \"mcpServers\": {{\n    \"tether\": {{\n      \"command\": {},\n      \"args\": {}\n    }}\n  }}\n}}",
        serde_json::to_string(&argv[0])?,
        serde_json::to_string(&argv[1..])?
    );
    Ok(json!({
        "flatpak": crate::flatpak::active(),
        "command": shell,
        "claude": format!("claude mcp add tether -- {shell}"),
        "codex": format!("codex mcp add tether -- {shell}"),
        "json": json_config,
    }))
}

/// Unix milliseconds as an ISO 8601 UTC time, which agents read without guessing the unit.
pub(crate) fn iso_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::{approval::APPROVAL_WAIT, *};

    #[test]
    fn times_are_iso_utc() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(1_765_560_600_123), "2025-12-12T17:30:00Z");
        assert_eq!(iso_time(951_782_400_000), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn every_tool_has_a_switch_and_honest_annotations() {
        let all = tools();
        let names: std::collections::HashSet<_> = all.iter().map(|t| t.name).collect();
        assert_eq!(names.len(), all.len(), "tool names are unique");
        for t in &all {
            let l = t.listing();
            assert_eq!(l["inputSchema"]["type"], "object", "{}", t.name);
            let ann = &l["annotations"];
            // A tool that reads is never destructive; one that changes things never claims to read.
            if ann["readOnlyHint"] == true {
                assert_eq!(ann["destructiveHint"], false, "{}", t.name);
            }
        }
        let send = tool("send_text").unwrap();
        assert_eq!(send.perm, Perm::Send);
        assert_eq!(send.listing()["annotations"]["openWorldHint"], true);
        assert_eq!(send.listing()["annotations"]["readOnlyHint"], false);
        assert_eq!(
            tool("set_phone_clipboard").unwrap().listing()["annotations"]["destructiveHint"],
            true
        );
        for read in [
            "recent_notifications",
            "list_conversations",
            "read_conversation",
            "find_contact",
        ] {
            assert_eq!(tool(read).unwrap().perm, Perm::Read, "{read}");
        }
        assert!(
            send.wait > APPROVAL_WAIT,
            "the MCP side waits for the pop-up"
        );
    }

    #[test]
    fn feature_revocation_takes_effect_before_service_restart() {
        let mut cfg = Config {
            agents_enabled: true,
            agents_apps: true,
            ..Default::default()
        };
        let app = tool("open_phone_app").unwrap();
        assert!(refused(&app, &cfg).is_none());
        cfg.features.apps = false;
        assert!(refused(&app, &cfg).is_some());
    }

    #[test]
    fn choosing_an_app_never_guesses() {
        let app = |package: &str| crate::apps::PhoneApp {
            package: package.into(),
            name: "Maps".into(),
            system: false,
        };
        let apps = [app("org.example.maps"), app("org.example.maps2")];
        assert!(pick_app(&apps, "maps").is_err());
        assert!(pick_app(&apps, "Map").is_err());
        assert_eq!(pick_app(&apps, "org.example.maps2").unwrap(), &apps[1]);
        assert_eq!(pick_app(&apps[..1], "MAPS").unwrap(), &apps[0]);
    }

    #[test]
    fn invalid_media_parameters_never_become_commands() {
        let mut player = plugins::mpris::Player {
            can_seek: true,
            length_ms: 30000,
            ..Default::default()
        };
        for args in [
            json!({"action": "set_volume"}),
            json!({"action": "set_volume", "volume": -1}),
            json!({"action": "set_volume", "volume": 101}),
            json!({"action": "set_volume", "volume": 0.5}),
            json!({"action": "seek"}),
            json!({"action": "seek", "position_ms": -1}),
            json!({"action": "seek", "position_ms": 30001}),
            json!({"action": "other"}),
        ] {
            assert!(media_command(&player, &args).is_err(), "{args}");
        }
        player.can_seek = false;
        assert!(media_command(&player, &json!({"action": "seek", "position_ms": 1})).is_err());
    }

    #[test]
    fn switches_gate_their_tools() {
        let mut cfg = Config::default();
        assert!(
            !cfg.agents_enabled && cfg.agents_confirm_send,
            "off by default, ask by default"
        );
        assert!(
            !Perm::Send.allowed(&cfg) && !Perm::Read.allowed(&cfg) && !Perm::Files.allowed(&cfg)
        );
        cfg.agents_send = true;
        assert!(Perm::Send.allowed(&cfg) && !Perm::Read.allowed(&cfg));
        assert!(Perm::Basic.allowed(&cfg) && !Perm::Debug.allowed(&cfg));
    }

    #[test]
    fn contacts_match_by_name_or_digits() {
        let all = vec![
            ("Alice Smith".to_string(), "+1 555 010 2000".to_string()),
            ("Bob".to_string(), "555-0303".to_string()),
        ];
        assert_eq!(find_contacts(&all, "alice").len(), 1);
        assert_eq!(find_contacts(&all, "0303")[0]["name"], "Bob");
        assert!(
            find_contacts(&all, "55").is_empty(),
            "two digits match nothing"
        );
        assert_eq!(client_name(Some("  ")), "An agent");
        assert_eq!(client_name(Some("Claude\nCode")), "ClaudeCode");
        let setup = setup().unwrap();
        let parsed: Value = serde_json::from_str(setup["json"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["tether"]["args"], json!(["mcp"]));
    }
}
