//! AI agents (Claude Code, Codex, any MCP client) reach the phone through `tether mcp`, which
//! forwards each tool call here as the API method `agent_call`. Everything that decides what an
//! agent may do lives in the service, not in the MCP process: the switches in Settings > Agents,
//! the Allow/Deny pop-up before a text goes out, and the recent-activity list. See docs/agents.md
//! and docs/decisions.md ("Agents").

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tether_core::{
    plugins::{self, sms, Update},
    Event, PairState, Service,
};
use tracing::{debug, info};

use crate::config::Config;

/// Which switch in Settings > Agents a tool needs, on top of the main one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Perm {
    /// The main switch alone: phone status, ring, media, phone apps.
    Basic,
    /// "Read messages and notifications" (texts, notifications, contacts).
    Read,
    /// "Send texts", with the optional Allow/Deny pop-up.
    Send,
    /// "Files and clipboard".
    Files,
    /// "Two-factor codes": its own switch, never `Read`, because a code is worth more than the
    /// messages around it. No pop-up here: the phone itself asks before each code it sends to an
    /// agent (docs/authenticator.md), whatever its own settings say.
    Codes,
    /// "Debug my phone": adb, which can do anything on the phone, so never part of another switch.
    Debug,
}

impl Perm {
    /// The config key and the switch's name in Settings, as the error tells the agent.
    fn switch(self) -> Option<(&'static str, &'static str)> {
        match self {
            Perm::Basic => None,
            Perm::Read => Some(("agents_read", "Read messages and notifications")),
            Perm::Send => Some(("agents_send", "Send texts")),
            Perm::Files => Some(("agents_files", "Files and clipboard")),
            Perm::Codes => Some(("agents_codes", "Two-factor codes")),
            Perm::Debug => Some(("agents_debug", "Debug my phone")),
        }
    }

    fn allowed(self, cfg: &Config) -> bool {
        match self {
            Perm::Basic => true,
            Perm::Read => cfg.agents_read,
            Perm::Send => cfg.agents_send,
            Perm::Files => cfg.agents_files,
            Perm::Codes => cfg.agents_codes,
            Perm::Debug => cfg.agents_debug,
        }
    }
}

/// What a tool does to the world, for the MCP annotations clients show and gate on.
#[derive(Clone, Copy, PartialEq)]
pub enum Effect {
    /// Only reads.
    Reads,
    /// Adds or starts something (a text, a ring, a file on the phone).
    Adds,
    /// Replaces something that was there (the phone's clipboard).
    Replaces,
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub perm: Perm,
    pub effect: Effect,
    /// Reaches people or services beyond this computer and the user's own phone.
    pub open_world: bool,
    /// The same call twice has no further effect.
    pub idempotent: bool,
    /// How long `tether mcp` waits for the service's answer.
    pub wait: Duration,
    pub params: Value,
}

impl Tool {
    /// The entry in MCP's `tools/list`.
    pub fn listing(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": self.params,
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.effect == Effect::Reads,
                "destructiveHint": self.effect == Effect::Replaces,
                "idempotentHint": self.idempotent,
                "openWorldHint": self.open_world,
            },
        })
    }
}

const PHONE_PARAM: &str =
    "The phone's name, only needed when more than one phone is paired with this computer.";

fn schema(props: Value, required: &[&str]) -> Value {
    let mut props = props;
    props["phone"] = json!({"type": "string", "description": PHONE_PARAM});
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn limit_param(what: &str, default: usize) -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": 100, "default": default,
        "description": format!("How many {what} to return, newest first.")})
}

/// Every tool, in the order agents see them.
pub fn tools() -> Vec<Tool> {
    let t = |name, title, description, perm, effect, params| Tool {
        name,
        title,
        description,
        perm,
        effect,
        open_world: false,
        idempotent: effect != Effect::Adds,
        wait: Duration::from_secs(30),
        params,
    };
    vec![
        t(
            "phone_status",
            "Phone status",
            "The user's paired phones: name, whether connected, battery, mobile signal and what is playing.",
            Perm::Basic,
            Effect::Reads,
            json!({"type": "object", "properties": {}, "additionalProperties": false}),
        ),
        t(
            "recent_notifications",
            "Recent notifications",
            "Notifications showing on the phone right now, newest first: app, title, text and time.",
            Perm::Read,
            Effect::Reads,
            schema(json!({"limit": limit_param("notifications", 20)}), &[]),
        ),
        t(
            "list_conversations",
            "List text conversations",
            "Text message (SMS/MMS) conversations, newest first, with who they're with and the last message. Use thread_id with read_conversation.",
            Perm::Read,
            Effect::Reads,
            schema(json!({"limit": limit_param("conversations", 20)}), &[]),
        ),
        t(
            "read_conversation",
            "Read a conversation",
            "The newest messages of one text conversation, oldest first. Tether keeps the newest 30 of each.",
            Perm::Read,
            Effect::Reads,
            schema(
                json!({
                    "thread_id": {"type": "integer", "description": "From list_conversations."},
                    "limit": limit_param("messages", 30),
                }),
                &["thread_id"],
            ),
        ),
        t(
            "list_chats",
            "List WhatsApp, Signal and Telegram chats",
            "Chats from WhatsApp, Signal and Telegram that arrived on the phone in the last 30 days, newest first, with the last message. can_reply says whether reply_in_chat works right now. Use chat_id with read_chat and reply_in_chat.",
            Perm::Read,
            Effect::Reads,
            schema(
                json!({
                    "app": {"type": "string", "enum": ["WhatsApp", "WhatsApp Business", "Signal", "Telegram"], "description": "Only this app's chats."},
                    "limit": limit_param("chats", 20),
                }),
                &[],
            ),
        ),
        t(
            "read_chat",
            "Read a chat",
            "The newest messages of one WhatsApp, Signal or Telegram chat, oldest first. Only what arrived while Tether was connected, and replies sent from Tether: older messages, and what the user wrote on the phone, may be missing.",
            Perm::Read,
            Effect::Reads,
            schema(
                json!({
                    "chat_id": {"type": "string", "description": "From list_chats."},
                    "limit": limit_param("messages", 30),
                }),
                &["chat_id"],
            ),
        ),
        t(
            "search_messages",
            "Search messages",
            "Finds text messages and WhatsApp, Signal and Telegram messages that contain some words, newest first. Searches what Tether has on this computer, not the phone's whole history.",
            Perm::Read,
            Effect::Reads,
            schema(
                json!({
                    "query": {"type": "string", "minLength": 1, "description": "Words as they appear in the message."},
                    "limit": limit_param("messages", 20),
                }),
                &["query"],
            ),
        ),
        t(
            "find_contact",
            "Look up a contact",
            "Finds the phone's contacts by part of a name or number. Returns names and numbers.",
            Perm::Read,
            Effect::Reads,
            schema(
                json!({"query": {"type": "string", "minLength": 1, "description": "Part of a name, or at least 3 digits of a number."}}),
                &["query"],
            ),
        ),
        Tool {
            open_world: true,
            wait: Duration::from_secs(APPROVAL_WAIT.as_secs() + 30),
            ..t(
                "send_text",
                "Send a text",
                "Sends a text message (SMS) from the phone. The user may have to allow each one in a pop-up on this computer; a denied text was not sent, so don't retry it unless the user asks.",
                Perm::Send,
                Effect::Adds,
                schema(
                    json!({
                        "to": {"type": "array", "minItems": 1, "maxItems": MAX_RECIPIENTS,
                            "items": {"type": "string"},
                            "description": "Phone numbers, or exact contact names. More than one makes a group message."},
                        "message": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT},
                    }),
                    &["to", "message"],
                ),
            )
        },
        Tool {
            open_world: true,
            wait: Duration::from_secs(APPROVAL_WAIT.as_secs() + 30),
            ..t(
                "reply_in_chat",
                "Reply in a chat",
                "Answers a WhatsApp, Signal or Telegram chat through the app on the phone. Works only while the chat's notification is on the phone (can_reply in list_chats), and can't start a new chat. The user may have to allow each one in a pop-up on this computer; a denied reply was not sent, so don't retry it unless the user asks.",
                Perm::Send,
                Effect::Adds,
                schema(
                    json!({
                        "chat_id": {"type": "string", "description": "From list_chats."},
                        "message": {"type": "string", "minLength": 1, "maxLength": MAX_TEXT},
                    }),
                    &["chat_id", "message"],
                ),
            )
        },
        t(
            "get_phone_clipboard",
            "Read the phone's clipboard",
            "The text the phone last shared from its clipboard with this computer since Tether started. Android 10 and later only share it when the user taps \"Send clipboard\" in KDE Connect.",
            Perm::Files,
            Effect::Reads,
            schema(json!({}), &[]),
        ),
        t(
            "set_phone_clipboard",
            "Set the phone's clipboard",
            "Puts text on the phone's clipboard, replacing what was there, ready to paste.",
            Perm::Files,
            Effect::Replaces,
            schema(
                json!({"text": {"type": "string", "minLength": 1, "maxLength": MAX_CLIPBOARD}}),
                &["text"],
            ),
        ),
        Tool {
            wait: Duration::from_secs(600),
            ..t(
                "send_file_to_phone",
                "Send a file to the phone",
                "Sends a file from this computer to the phone's Downloads. Answers once the whole file has arrived.",
                Perm::Files,
                Effect::Adds,
                schema(
                    json!({"path": {"type": "string", "description": "The file's absolute path on this computer."}}),
                    &["path"],
                ),
            )
        },
        t(
            "send_link_to_phone",
            "Open a link on the phone",
            "Sends a web link to the phone, which opens it in its browser.",
            Perm::Files,
            Effect::Adds,
            schema(
                json!({"url": {"type": "string", "description": "Starts with http:// or https://."}}),
                &["url"],
            ),
        ),
        t(
            "ring_phone",
            "Ring the phone",
            "Makes the phone ring at full volume, even on silent, so the user can find it.",
            Perm::Basic,
            Effect::Adds,
            schema(json!({}), &[]),
        ),
        t(
            "media_control",
            "Control media on the phone",
            "Play, pause or skip what is playing on the phone (music, podcasts, videos).",
            Perm::Basic,
            Effect::Adds,
            schema(
                json!({"action": {"type": "string", "enum": ["play", "pause", "play_pause", "next", "previous"]}}),
                &["action"],
            ),
        ),
        t(
            "list_phone_apps",
            "List phone apps",
            "The apps on the phone that can open in a window on this computer. Needs phone apps set up on the Apps page of the Tether window.",
            Perm::Basic,
            Effect::Reads,
            schema(json!({}), &[]),
        ),
        Tool {
            // When the phone asks, the person gets a minute to unlock it and answer.
            wait: Duration::from_secs(90),
            // A counter-based account gives a new code each time.
            idempotent: false,
            ..t(
                "get_two_factor_code",
                "Get a two-factor code",
                "A sign-in code (TOTP or HOTP) from the authenticator in the Tether app on the user's phone, for a service such as GitHub. If the user chose to approve codes on the phone, this waits for their answer; a refused code wasn't sent, so don't ask again unless the user says so. Time-based codes come with the seconds they stay valid.",
                Perm::Codes,
                Effect::Reads,
                // No `phone`: codes come from the one phone paired with the Tether app.
                json!({"type": "object", "properties": {
                    "account": {"type": "string", "minLength": 1, "description": "The service or account name, or part of it, like \"github\". When it matches none or several, the error lists the accounts."},
                }, "required": ["account"], "additionalProperties": false}),
            )
        },
        Tool {
            wait: crate::apps::DEBUG_WAIT + Duration::from_secs(30),
            ..t(
                "debug_phone",
                "Debug the phone",
                "Connects to the user's phone over Android's wireless debugging and returns the adb program and serial to use, for developing and testing Android apps: install a build, read logcat, take a screenshot, run shell commands. Tether has already paired the phone, so never run adb pair, adb connect or adb kill-server. Call this again when adb says the device is offline or not found: the serial changes when the phone reconnects.",
                Perm::Debug,
                Effect::Adds,
                // No `phone`: this is the one phone set up for wireless debugging.
                json!({"type": "object", "properties": {}, "required": [], "additionalProperties": false}),
            )
        },
        Tool {
            wait: Duration::from_secs(90),
            ..t(
                "open_phone_app",
                "Open a phone app",
                "Opens a phone app in its own window on this computer, by name or package.",
                Perm::Basic,
                Effect::Adds,
                schema(
                    json!({"app": {"type": "string", "minLength": 1, "description": "The app's name (as list_phone_apps gives it) or its package."}}),
                    &["app"],
                ),
            )
        },
    ]
}

pub fn tool(name: &str) -> Option<Tool> {
    tools().into_iter().find(|t| t.name == name)
}

const MAX_RECIPIENTS: usize = 20;
const MAX_TEXT: usize = 5000;
const MAX_CLIPBOARD: usize = 100_000;
/// How long the Allow/Deny pop-up waits before it counts as Deny.
pub const APPROVAL_WAIT: Duration = Duration::from_secs(60);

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
    let cfg = Config::load()?;
    let refused = if !cfg.agents_enabled {
        Some(
            "Agents are turned off in Tether. The user can turn them on in the Tether window, Settings > Agents."
                .to_string(),
        )
    } else if !tool.perm.allowed(&cfg) {
        tool.perm.switch().map(|(_, label)| {
            format!("\"{label}\" is off for agents in Tether. The user can turn it on in the Tether window, Settings > Agents.")
        })
    } else {
        None
    };
    if let Some(why) = refused {
        record(
            &tool,
            &client,
            Outcome::Denied,
            Some(short_reason(&tool, &cfg)),
        );
        bail!(why);
    }
    match run(svc, &tool, &args, &client, &cfg).await {
        Ok(v) => {
            record(&tool, &client, Outcome::Allowed, None);
            Ok(v)
        }
        Err(e) if e.is::<Declined>() => {
            record(&tool, &client, Outcome::Denied, Some(e.to_string()));
            Err(anyhow!(declined_message(&e)))
        }
        Err(e) => {
            record(
                &tool,
                &client,
                Outcome::Failed,
                Some(crate::api::human_error(&e)),
            );
            Err(e)
        }
    }
}

/// What the activity list says for a refusal by a switch.
fn short_reason(tool: &Tool, cfg: &Config) -> String {
    match tool.perm.switch() {
        _ if !cfg.agents_enabled => "Agents are off".into(),
        Some((_, label)) => format!("\"{label}\" is off"),
        None => "Not allowed".into(),
    }
}

/// The user said no, or couldn't be asked.
#[derive(Debug)]
struct Declined(&'static str);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Declined {}

fn declined_message(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Declined>().map(|d| d.0) {
        Some(NO_POPUPS) => "The text wasn't sent: Tether couldn't ask the user, because this desktop shows no pop-ups. The user can turn off \"Ask me before an agent sends a text\" in Settings > Agents.".into(),
        Some(TIMED_OUT) => "The text wasn't sent: the user didn't answer Tether's pop-up within a minute.".into(),
        Some(CODE_REFUSED) => "The user didn't allow this code on the phone, or didn't answer there within a minute. It wasn't sent.".into(),
        _ => "The user denied sending this text. It wasn't sent.".into(),
    }
}

const DENIED: &str = "You denied it";
const TIMED_OUT: &str = "No answer in time";
const NO_POPUPS: &str = "Couldn't show the pop-up";
const CODE_REFUSED: &str = "Not allowed on the phone";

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
        if !crate::config::running_features().codes {
            bail!("Two-factor codes are turned off in Tether. The user can turn them on in the Tether window, Settings > Features.");
        }
        return two_factor_code(svc, text(a, "account")?).await;
    }
    if tool.name == "debug_phone" {
        if !crate::config::running_features().apps {
            bail!("Phone apps are turned off in Tether, and debugging needs them. The user can turn them on in the Tether window, Settings > Features.");
        }
        return crate::apps::debug_connection(svc).await;
    }
    let dev = pick_phone(svc, a.get("phone").and_then(Value::as_str))?;
    let ok = |done: String| Ok(json!({"done": true, "message": done}));
    match tool.name {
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
                "unread": m.read == 0 && !from_me(m),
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
            let (act, done) = match text(a, "action")? {
                "play" => ("Play", "Playing"),
                "pause" => ("Pause", "Paused"),
                "play_pause" => ("PlayPause", "Toggled play and pause in"),
                "next" => ("Next", "Skipped to the next track in"),
                "previous" => ("Previous", "Back to the previous track in"),
                _ => bail!("action must be play, pause, play_pause, next or previous."),
            };
            let players = svc.device_data(&dev)?.media;
            let player = players
                .values()
                .find(|p| p.is_playing)
                .or(players.values().next())
                .context("Nothing is playing on the phone, and no media app is open there.")?;
            let pkt = plugins::mpris::action(&player.name, act).context("Unknown media action")?;
            svc.send(&dev, pkt)?;
            ok(format!("{done} {}.", player.name))
        }
        "list_phone_apps" => {
            ready_for_apps(svc).await?;
            let list = crate::apps::list(svc).await?;
            let apps: Vec<Value> = list
                .as_array()
                .map(|l| {
                    l.iter()
                        .map(|x| json!({"name": x["name"], "package": x["package"]}))
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({"apps": apps}))
        }
        "open_phone_app" => {
            ready_for_apps(svc).await?;
            let want = text(a, "app")?;
            let list = crate::apps::list(svc).await?;
            let apps = list.as_array().cloned().unwrap_or_default();
            let lw = want.to_lowercase();
            let name_of = |x: &Value| x["name"].as_str().unwrap_or("").to_lowercase();
            let found = apps
                .iter()
                .find(|x| name_of(x) == lw || x["package"] == want)
                .or_else(|| apps.iter().find(|x| name_of(x).starts_with(&lw)))
                .ok_or_else(|| {
                    anyhow!("No app called \"{want}\" on the phone. list_phone_apps lists them.")
                })?;
            let (package, name) = (
                found["package"].as_str().unwrap_or(""),
                found["name"].as_str().unwrap_or(want),
            );
            let r = crate::apps::open(svc, Some(package), name).await?;
            if r["alreadyOpen"] == true {
                ok(format!("{name} is already open in its own window."))
            } else {
                ok(format!("Opening {name} in a window on this computer."))
            }
        }
        other => bail!("Tether has no tool called \"{other}\"."),
    }
}

async fn ready_for_apps(svc: &Service) -> Result<()> {
    let st = crate::apps::status(svc).await?;
    if st.get("device").is_none_or(Value::is_null) {
        bail!("Phone apps aren't set up. The user sets them up once on the Apps page of the Tether window.");
    }
    Ok(())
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

fn from_me(m: &sms::Message) -> bool {
    // Android's message types: 1 received, 2 sent, 4 outbox, 5 failed, 6 queued.
    matches!(m.kind, 2 | 4 | 5 | 6)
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
        "from_me": from_me(m),
        "text": m.body,
        "time": iso_time(m.date),
    });
    if group && !from_me(m) {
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

/// Asks the user with a desktop pop-up: Allow sends, Deny, closing it, no answer within
/// `APPROVAL_WAIT` or no notification server all refuse.
async fn approve(summary: &str, svc: &Service, dev: &str, to: &str, body: &str) -> Result<()> {
    let phone = svc
        .devices()
        .into_iter()
        .find(|d| d.id == dev)
        .map(|d| d.name)
        .unwrap_or_default();
    let shown: String = body.chars().take(300).collect();
    let more = if body.chars().count() > 300 {
        "..."
    } else {
        ""
    };
    let text = format!("To {} from {phone}:\n{}{more}", escape(to), escape(&shown));
    let mut n = notify_rust::Notification::new();
    n.appname("Tether")
        .summary(summary)
        .body(&text)
        .icon(&std::env::var("FLATPAK_ID").unwrap_or_else(|_| "tether".into()))
        .action("allow", "Allow")
        .action("deny", "Deny")
        // Servers that honour it close the pop-up as the wait ends; the rest are closed below.
        .timeout(notify_rust::Timeout::Milliseconds(
            APPROVAL_WAIT.as_millis() as u32,
        ))
        .hint(notify_rust::Hint::Resident(true));
    let (id_tx, id_rx) = tokio::sync::oneshot::channel();
    let answer = tokio::task::spawn_blocking(move || {
        let handle = match n.show() {
            Ok(h) => h,
            Err(e) => {
                debug!("agent approval pop-up failed: {e}");
                let _ = id_tx.send(None);
                return None;
            }
        };
        let _ = id_tx.send(Some(handle.id()));
        let mut answer = None;
        handle.wait_for_action(|a| answer = Some(a == "allow"));
        Some(answer.unwrap_or(false))
    });
    let Ok(Some(id)) = id_rx.await else {
        return Err(Declined(NO_POPUPS).into());
    };
    match tokio::time::timeout(APPROVAL_WAIT, answer).await {
        Ok(Ok(Some(true))) => Ok(()),
        Ok(_) => Err(Declined(DENIED).into()),
        Err(_) => {
            close_popup(id).await;
            Err(Declined(TIMED_OUT).into())
        }
    }
}

async fn close_popup(id: u32) {
    let Ok(conn) = crate::bus::session().await else {
        return;
    };
    let _ = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "CloseNotification",
            &(id,),
        )
        .await;
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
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
                    .insert(device_id, (content, now_ms()));
            }
            Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
}

// ---------- recent activity ----------

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Allowed,
    Denied,
    /// Allowed, but it didn't work (phone away, bad arguments).
    Failed,
}

/// One line of Settings > Agents > Recent activity. Never what was read or sent: only when, who,
/// which tool and what Tether decided.
#[derive(Clone, Serialize, Deserialize, Debug)]
struct Entry {
    at: i64,
    client: String,
    tool: String,
    title: String,
    outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

const KEEP: usize = 30;
static ACTIVITY: Mutex<Option<Vec<Entry>>> = Mutex::new(None);

fn activity_path() -> Option<std::path::PathBuf> {
    Config::load()
        .ok()
        .map(|c| c.data_dir.join("agent-activity.json"))
}

fn with_activity<T>(f: impl FnOnce(&mut Vec<Entry>) -> T) -> T {
    let mut guard = ACTIVITY.lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.get_or_insert_with(|| {
        activity_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    });
    f(list)
}

fn record(tool: &Tool, client: &str, outcome: Outcome, note: Option<String>) {
    info!("agent \"{client}\": {} {outcome:?}", tool.name);
    // A failure's reason can quote what the agent passed (a path); keep it short.
    let note = note.map(|n| n.chars().take(160).collect());
    let entry = Entry {
        at: now_ms(),
        client: client.into(),
        tool: tool.name.into(),
        title: tool.title.into(),
        outcome,
        note,
    };
    let bytes = with_activity(|list| {
        list.insert(0, entry);
        list.truncate(KEEP);
        serde_json::to_vec(list).ok()
    });
    if let (Some(path), Some(bytes)) = (activity_path(), bytes) {
        if let Err(e) = crate::config::write_atomic(&path, &bytes) {
            debug!("saving agent activity: {e}");
        }
    }
    crate::api::ui_event(json!({"event": "agent_activity"}));
}

/// The API method `agents_status`, for Settings > Agents: the setup lines and recent activity.
pub fn status() -> Result<Value> {
    let activity = with_activity(|l| l.clone());
    Ok(json!({"setup": setup()?, "activity": activity, "debug": crate::debuglink::status()}))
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
        .map(|a| shell_quote(a))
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

pub(crate) fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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
    use super::*;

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
        assert_eq!(shell_quote("/opt/My Apps/tether"), "'/opt/My Apps/tether'");
        assert_eq!(shell_quote("--command=tether"), "--command=tether");
        let setup = setup().unwrap();
        let parsed: Value = serde_json::from_str(setup["json"].as_str().unwrap()).unwrap();
        assert_eq!(parsed["mcpServers"]["tether"]["args"], json!(["mcp"]));
    }
}
