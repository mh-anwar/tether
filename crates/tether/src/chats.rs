//! Chats from WhatsApp, Signal and Telegram in Messages, built from the phone's notifications.
//!
//! KDE Connect sends a chat notification with the messages it holds (`conversation`, see
//! NotificationsPlugin.kt `extractConversation`) and a reply id while it is on the phone. So Tether
//! sees what arrives from now on, can answer while the notification is there, and never signs in to
//! anyone's account. What came before, or was written on the phone, isn't in it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tether_core::plugins::{
    notification::{self, Notification},
    Update,
};
use tether_core::{Event, Service};
use tokio::sync::broadcast::error::RecvError;
use tracing::warn;

/// "Chats from other apps" in Settings.
pub static ON: AtomicBool = AtomicBool::new(true);

const APPS: [(&str, &str); 6] = [
    ("com.whatsapp", "WhatsApp"),
    ("com.whatsapp.w4b", "WhatsApp Business"),
    ("org.thoughtcrime.securesms", "Signal"),
    ("org.telegram.messenger", "Telegram"),
    ("org.telegram.messenger.web", "Telegram"),
    ("org.telegram.messenger.beta", "Telegram"),
];

const MAX_CHATS: usize = 200;
const MAX_MESSAGES: usize = 300;
const KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Message {
    id: u64,
    /// Who wrote it, in a group.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    sender: String,
    text: String,
    date: i64,
    /// Written by the user.
    #[serde(default)]
    out: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Chat {
    package: String,
    title: String,
    group: bool,
    messages: Vec<Message>,
    next_id: u64,
    /// Android's notification key distinguishes chats with the same display name. Keep the
    /// key after dismissal so the next post finds this history. Only a live post has a reply id.
    #[serde(default)]
    notification: Option<String>,
    #[serde(default)]
    reply_id: Option<String>,
    /// When the phone last posted it, so the same one sent again on connecting adds nothing.
    #[serde(default)]
    posted: i64,
}

/// Device id -> chat id -> chat.
type All = BTreeMap<String, BTreeMap<String, Chat>>;

static CHATS: Mutex<All> = Mutex::new(BTreeMap::new());

fn chats() -> MutexGuard<'static, All> {
    CHATS.lock().unwrap_or_else(|e| e.into_inner())
}

fn file(svc: &Service) -> PathBuf {
    svc.data_dir().join("chats.json")
}

fn save(svc: &Service) {
    let bytes = serde_json::to_vec(&*chats());
    let done = bytes
        .context("encoding")
        .and_then(|b| crate::config::write_atomic(&file(svc), &b));
    if let Err(e) = done {
        warn!("chats not saved: {e:#}");
    }
}

fn changed(device: &str) {
    crate::api::ui_event(json!({"event": "chats", "device_id": device}));
}

/// The setting changed. Off also forgets what was kept.
pub fn set_on(svc: &Service, on: bool) {
    ON.store(on, Ordering::Relaxed);
    if on {
        return;
    }
    let devices: Vec<String> = std::mem::take(&mut *chats()).into_keys().collect();
    match std::fs::remove_file(file(svc)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            warn!("saved chats not deleted: {e}")
        }
        _ => {}
    }
    for d in devices {
        changed(&d);
    }
}

pub async fn run(svc: Service, on: bool) {
    let mut events = svc.subscribe();
    if on {
        match std::fs::read(file(&svc)).map(|b| serde_json::from_slice::<All>(&b)) {
            Ok(Ok(saved)) => *chats() = saved,
            Ok(Err(e)) => warn!("saved chats can't be read ({e}); starting without them"),
            Err(_) => {}
        }
    }
    set_on(&svc, on);
    loop {
        let (device, update) = match events.recv().await {
            Ok(Event::Update { device_id, update }) => (device_id, update),
            Ok(_) | Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        if !ON.load(Ordering::Relaxed) {
            continue;
        }
        let new = match update {
            Update::Notification(n) => {
                take(chats().entry(device.clone()).or_default(), now_ms(), &n)
            }
            Update::NotificationRemoved { id } => {
                gone(chats().entry(device.clone()).or_default(), &id)
            }
            _ => false,
        };
        if new {
            save(&svc);
            changed(&device);
        }
    }
}

/// "0|com.whatsapp|1|tag|10123" -> "com.whatsapp".
fn package(id: &str) -> &str {
    id.split('|').nth(1).unwrap_or("")
}

fn app_name(package: &str) -> Option<&'static str> {
    APPS.iter().find(|(p, _)| *p == package).map(|(_, n)| *n)
}

/// A chat's name without the count some apps add: "Family (3 messages)".
fn plain_title(title: &str) -> &str {
    let t = title.trim();
    if let Some((name, count)) = t.rsplit_once(" (") {
        let counts = count.ends_with(')') && count.starts_with(|c: char| c.is_ascii_digit());
        if counts && !name.trim().is_empty() {
            return name.trim();
        }
    }
    t
}

/// Adds what a notification brings; whether anything changed.
fn take(all: &mut BTreeMap<String, Chat>, now: i64, n: &Notification) -> bool {
    let package = package(&n.id);
    // Without a way to reply it is no chat: "Checking for new messages", a backup, a missed call.
    if app_name(package).is_none() || n.reply_id.is_none() || n.conversation.is_empty() {
        return false;
    }
    let group = n.group_name.is_some();
    let title = plain_title(n.group_name.as_deref().unwrap_or(&n.title));
    if title.is_empty() {
        return false;
    }
    // A display name alone can send a reply to the wrong person. Keep existing chat ids
    // stable and avoid exposing the phone's notification key as part of a new id.
    let mut found = None;
    let mut changed = false;
    for (id, chat) in all.iter_mut() {
        if chat.notification.as_deref() != Some(&n.id) {
            continue;
        }
        if chat.group == group && chat.title == title {
            found = Some(id.clone());
        } else {
            // The app reused this notification for a different conversation.
            changed |= chat.reply_id.take().is_some();
        }
    }
    let id = found.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let c = all.entry(id).or_insert_with(|| Chat {
        package: package.into(),
        title: title.into(),
        group,
        ..Chat::default()
    });
    let was_there = c.reply_id.is_some();
    let same_post = was_there && c.posted == n.time;
    changed |= c.reply_id != n.reply_id;
    c.notification = Some(n.id.clone());
    c.reply_id = n.reply_id.clone();
    c.posted = n.time;
    if same_post {
        return changed;
    }

    let said: Vec<String> = c
        .messages
        .iter()
        .rev()
        .filter(|m| m.out)
        .take(20)
        .map(|m| m.text.clone())
        .collect();
    // In a chat with one person the user's own messages carry another name than the chat's, unless
    // the app names nobody that way.
    let named = !group && n.conversation.iter().any(|m| m.sender == title);
    let lines: Vec<(bool, &str, &str)> = n
        .conversation
        .iter()
        .filter(|m| !m.content.trim().is_empty())
        .map(|m| {
            (
                if group {
                    // Our reply comes back under a name nobody else in the group has used.
                    said.contains(&m.content) && !c.messages.iter().any(|o| o.sender == m.sender)
                } else {
                    named && m.sender != title
                },
                m.sender.as_str(),
                m.content.as_str(),
            )
        })
        .collect();
    let incoming: Vec<(&str, &str)> = lines
        .iter()
        .filter(|l| !l.0)
        .map(|l| (if group { l.1 } else { "" }, l.2))
        .collect();
    let known: Vec<(&str, &str)> = c
        .messages
        .iter()
        .filter(|m| !m.out)
        .map(|m| (m.sender.as_str(), m.text.as_str()))
        .collect();
    // The notification repeats what it showed before and adds to the end. After it was cleared, a
    // single message is a new one, even if it says the same as the last.
    let mut skip = if !was_there && incoming.len() == 1 {
        0
    } else {
        (0..=incoming.len().min(known.len()))
            .rev()
            .find(|&k| known[known.len() - k..] == incoming[..k])
            .unwrap_or(0)
    };
    let before = c.messages.len();
    for (out, sender, text) in lines {
        if out {
            // Our own reply comes back in the notification.
            if said.iter().any(|s| s == text) {
                continue;
            }
        } else if skip > 0 {
            skip -= 1;
            continue;
        }
        c.next_id += 1;
        c.messages.push(Message {
            id: c.next_id,
            sender: if group && !out {
                sender.into()
            } else {
                String::new()
            },
            text: text.into(),
            // Keep the phone time for replay detection, but a fast clock must not
            // push a chat into the future or age other chats out of the cache.
            date: n.time.min(now),
            out,
        });
    }
    let added = c.messages.len() > before;
    trim(all, now);
    added || changed
}

fn trim(all: &mut BTreeMap<String, Chat>, now: i64) {
    for c in all.values_mut() {
        c.messages.retain(|m| now.saturating_sub(m.date) < KEEP_MS);
        let extra = c.messages.len().saturating_sub(MAX_MESSAGES);
        c.messages.drain(..extra);
    }
    all.retain(|_, c| !c.messages.is_empty());
    while all.len() > MAX_CHATS {
        let oldest = all
            .iter()
            .min_by_key(|(_, c)| c.messages.last().map(|m| m.date))
            .map(|(id, _)| id.clone());
        match oldest {
            Some(id) => all.remove(&id),
            None => return,
        };
    }
}

/// The notification left the phone: read there, or cleared. The chat stays, the way to answer goes.
fn gone(all: &mut BTreeMap<String, Chat>, notification: &str) -> bool {
    let mut any = false;
    for c in all.values_mut() {
        if c.notification.as_deref() == Some(notification) {
            any |= c.reply_id.take().is_some();
        }
    }
    any
}

pub fn list(device: &str) -> Value {
    let all = chats();
    let of_phone = all.get(device).into_iter().flatten();
    json!(of_phone
        .map(|(id, c)| json!({
            "id": id,
            "app": app_name(&c.package),
            "package": c.package,
            "title": c.title,
            "group": c.group,
            "can_reply": c.reply_id.is_some(),
            "messages": c.messages,
        }))
        .collect::<Vec<_>>())
}

fn with<T>(device: &str, id: &str, f: impl FnOnce(&Chat) -> T) -> Result<T> {
    let all = chats();
    all.get(device)
        .and_then(|all| all.get(id))
        .map(f)
        .context("That chat isn't here any more.")
}

/// A chat's name and app, if it can be answered now.
pub fn answerable(device: &str, id: &str) -> Result<(String, &'static str)> {
    with(device, id, |c| {
        c.reply_id.as_ref()?;
        Some((c.title.clone(), app_name(&c.package)?))
    })?
    .context("The chat's notification left the phone, so Tether can't reply until a new message comes. The user can answer in the app.")
}

/// One message as agents see it, like a text's.
fn agent_message(m: &Message) -> Value {
    let mut v = json!({"from_me": m.out, "text": m.text, "time": crate::agents::iso_time(m.date)});
    if !m.sender.is_empty() {
        v["from"] = json!(m.sender);
    }
    v
}

pub fn for_agent(device: &str, app: Option<&str>, limit: usize) -> Vec<Value> {
    let all = chats();
    let mut list: Vec<(&String, &Chat, &Message)> = all
        .get(device)
        .into_iter()
        .flatten()
        .filter(|(_, c)| app.is_none() || app == app_name(&c.package))
        .filter_map(|(id, c)| Some((id, c, c.messages.last()?)))
        .collect();
    list.sort_by_key(|(_, _, m)| std::cmp::Reverse(m.date));
    list.truncate(limit);
    list.into_iter()
        .map(|(id, c, last)| {
            json!({
                "chat_id": id,
                "app": app_name(&c.package),
                "with": c.title,
                "group": c.group,
                "last_message": agent_message(last),
                "can_reply": c.reply_id.is_some(),
            })
        })
        .collect()
}

pub fn read_for_agent(device: &str, id: &str, limit: usize) -> Result<Value> {
    with(device, id, |c| {
        let skip = c.messages.len().saturating_sub(limit);
        json!({
            "chat_id": id,
            "app": app_name(&c.package),
            "with": c.title,
            "group": c.group,
            "can_reply": c.reply_id.is_some(),
            "messages": c.messages[skip..].iter().map(agent_message).collect::<Vec<_>>(),
        })
    })
}

/// Messages that contain `query`, ignoring case, with their time for sorting.
pub fn search_for_agent(device: &str, query: &str) -> Vec<(i64, Value)> {
    let q = query.trim().to_lowercase();
    let all = chats();
    all.get(device)
        .into_iter()
        .flatten()
        .flat_map(|(id, c)| c.messages.iter().map(move |m| (id, c, m)))
        .filter(|(_, _, m)| m.text.to_lowercase().contains(&q))
        .map(|(id, c, m)| {
            let mut v = agent_message(m);
            v["app"] = json!(app_name(&c.package));
            v["chat_id"] = json!(id);
            v["with"] = json!(c.title);
            (m.date, v)
        })
        .collect()
}

pub fn reply(svc: &Service, device: &str, id: &str, message: &str) -> Result<Value> {
    let message = message.trim();
    if message.is_empty() {
        bail!("Write the message first.");
    }
    let reply_id = with(device, id, |c| c.reply_id.clone())?.context(
        "The notification left your phone, so Tether can't reply. Open the app instead.",
    )?;
    svc.send(device, notification::reply(&reply_id, message))?;
    if let Some(c) = chats().get_mut(device).and_then(|all| all.get_mut(id)) {
        c.next_id += 1;
        c.messages.push(Message {
            id: c.next_id,
            sender: String::new(),
            text: message.into(),
            date: now_ms(),
            out: true,
        });
    }
    save(svc);
    changed(device);
    Ok(json!(true))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tether_core::plugins::notification::Line;

    fn note(title: &str, group: bool, time: i64, lines: &[(&str, &str)]) -> Notification {
        Notification {
            id: "0|com.whatsapp|1|x|10".into(),
            title: title.into(),
            group_name: group.then(|| title.into()),
            reply_id: Some("r".into()),
            time,
            conversation: lines
                .iter()
                .map(|(s, c)| Line {
                    sender: s.to_string(),
                    content: c.to_string(),
                })
                .collect(),
            ..Notification::default()
        }
    }

    fn texts(all: &BTreeMap<String, Chat>) -> Vec<(bool, String)> {
        let c = all.values().next().unwrap();
        c.messages.iter().map(|m| (m.out, m.text.clone())).collect()
    }

    #[test]
    fn a_growing_notification_adds_only_what_is_new() {
        let mut all = BTreeMap::new();
        assert!(take(&mut all, 1, &note("Leo", false, 1, &[("Leo", "hi")])));
        // Sent again on connecting.
        assert!(!take(&mut all, 1, &note("Leo", false, 1, &[("Leo", "hi")])));
        take(
            &mut all,
            2,
            &note(
                "Leo (2 messages)",
                false,
                2,
                &[("Leo", "hi"), ("Leo", "there")],
            ),
        );
        // The oldest one dropped out; the user's own reply is in it, twice reported.
        let more = [("Leo", "there"), ("You", "hey"), ("Leo", "ok")];
        take(&mut all, 3, &note("Leo", false, 3, &more));
        take(
            &mut all,
            4,
            &note("Leo", false, 4, &[more[0], more[1], more[2], ("Leo", "ok")]),
        );
        assert_eq!(all.len(), 1);
        let want = [
            (false, "hi"),
            (false, "there"),
            (true, "hey"),
            (false, "ok"),
            (false, "ok"),
        ];
        assert_eq!(texts(&all), want.map(|(o, t)| (o, t.to_string())));
    }

    #[test]
    fn the_same_words_after_clearing_are_a_new_message() {
        let mut all = BTreeMap::new();
        take(&mut all, 1, &note("Leo", false, 1, &[("Leo", "ok")]));
        assert!(gone(&mut all, "0|com.whatsapp|1|x|10"));
        assert!(all.values().all(|c| c.reply_id.is_none()));
        take(&mut all, 2, &note("Leo", false, 2, &[("Leo", "ok")]));
        assert_eq!(texts(&all).len(), 2);
    }

    #[test]
    fn groups_keep_senders_and_other_notifications_stay_out() {
        let mut all = BTreeMap::new();
        take(
            &mut all,
            1,
            &note("Climbing", true, 1, &[("Sam", "6 pm?"), ("Ana", "yes")]),
        );
        let c = all.values().next().unwrap();
        assert_eq!(c.messages[1].sender, "Ana");
        assert!(c.messages.iter().all(|m| !m.out));
        // Our reply is reported back between theirs, more than once.
        all.values_mut().next().unwrap().messages.push(Message {
            id: 9,
            sender: String::new(),
            text: "me too".into(),
            date: 1,
            out: true,
        });
        let more = [
            ("Sam", "6 pm?"),
            ("Ana", "yes"),
            ("You", "me too"),
            ("Sam", "ok"),
            ("Ana", "bye"),
        ];
        take(&mut all, 2, &note("Climbing", true, 2, &more[..4]));
        take(&mut all, 3, &note("Climbing", true, 3, &more));
        assert_eq!(texts(&all).len(), 5);
        let mut mail = note("Mail", false, 1, &[("A", "b")]);
        mail.id = "0|com.google.android.gm|1|x|10".into();
        assert!(!take(&mut all, 4, &mail));
        let mut backup = note("Backup", false, 1, &[]);
        backup.reply_id = None;
        assert!(!take(&mut all, 4, &backup));
        assert_eq!(all.len(), 1);
    }

    #[test]
    fn old_messages_and_empty_chats_go() {
        let mut all = BTreeMap::new();
        take(&mut all, 1, &note("Leo", false, 1, &[("Leo", "old")]));
        take(
            &mut all,
            KEEP_MS + 5,
            &note("Ana", false, KEEP_MS + 5, &[("Ana", "new")]),
        );
        assert_eq!(all.len(), 1);
    }

    #[test]
    fn a_phone_with_its_clock_ahead_does_not_wipe_the_chats() {
        let mut all = BTreeMap::new();
        take(
            &mut all,
            1_000,
            &note("Leo", false, 1_000, &[("Leo", "hi")]),
        );
        take(
            &mut all,
            1_001,
            &note("Ana", false, 1_000 + 2 * KEEP_MS, &[("Ana", "yo")]),
        );
        assert_eq!(all.len(), 2);
        assert!(all.values().all(|c| c.messages[0].date <= 1_001));
    }

    #[test]
    fn reusing_a_notification_does_not_leave_the_previous_chat_answerable() {
        let mut all = BTreeMap::new();
        take(&mut all, 1, &note("Alex", false, 1, &[("Alex", "hi")]));
        let first = all.keys().next().unwrap().clone();
        take(&mut all, 2, &note("Leo", false, 2, &[("Leo", "hey")]));
        assert_eq!(all.len(), 2);
        assert!(all[&first].reply_id.is_none());
        assert_eq!(all.values().filter(|c| c.reply_id.is_some()).count(), 1);
    }

    #[test]
    fn two_people_with_one_name_keep_their_own_reply() {
        let mut all = BTreeMap::new();
        take(
            &mut all,
            1,
            &note("Alex", false, 1, &[("Alex", "from work")]),
        );
        let first = all.keys().next().unwrap().clone();
        let mut other = note("Alex", false, 2, &[("Alex", "from school")]);
        other.id = "0|com.whatsapp|1|y|10".into();
        other.reply_id = Some("r2".into());
        take(&mut all, 2, &other);
        assert_eq!(all.len(), 2);
        assert_eq!(all[&first].reply_id.as_deref(), Some("r"));
        assert!(gone(&mut all, &other.id));
        assert_eq!(all[&first].reply_id.as_deref(), Some("r"));
        other.time += 1;
        other.reply_id = Some("r3".into());
        take(&mut all, 3, &other);
        assert_eq!(all.len(), 2);
        assert_eq!(all[&first].messages.len(), 1);
        assert_eq!(all[&first].reply_id.as_deref(), Some("r"));
        assert!(all.values().any(|c| c.reply_id.as_deref() == Some("r3")));
    }
}
