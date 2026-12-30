//! Mirrors phone notifications and calls to the desktop's notification server (works with GNOME,
//! KDE, dunst, mako, ...). Text stays at debug level in logs: it is private.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use tether_core::{
    plugins::{Notification, Update},
    Event, PairState, Service,
};
use tokio::sync::broadcast::error::RecvError;
use tracing::debug;

/// Settings screen switch; phone notifications still reach the window when off.
pub static ENABLED: AtomicBool = AtomicBool::new(true);
/// "Pause notification pop-ups" in the tray menu: until it is unticked or the service restarts.
/// Calls still show, so a ringing phone is never missed.
pub static PAUSED: AtomicBool = AtomicBool::new(false);

/// Quiet mode (Settings, tray, palette): notifications are held and summed up in one pop-up at
/// most every `QUIET_MINUTES`. Calls and texts with a verification code still pop up at once.
static QUIET: AtomicBool = AtomicBool::new(false);
static QUIET_MINUTES: AtomicU32 = AtomicU32::new(60);
/// The summary on screen, replaced by the next one rather than stacking up.
static SUMMARY_ID: AtomicU32 = AtomicU32::new(0);
/// Only a click on the newest summary opens the window (older waits see the same id).
static SUMMARY_GEN: AtomicU64 = AtomicU64::new(0);

pub fn set_quiet(on: bool, minutes: u32) {
    QUIET.store(on, Ordering::Relaxed);
    QUIET_MINUTES.store(minutes.max(1), Ordering::Relaxed);
}

pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// Notifications held back by quiet mode, in arrival order, one per phone notification.
#[derive(Default)]
struct Held {
    since: Option<Instant>,
    /// (device/notification id, app name)
    items: Vec<(String, String)>,
}

impl Held {
    fn add(&mut self, key: String, app: String) {
        self.since.get_or_insert_with(Instant::now);
        // An updated notification (a chat with a new message) still counts once.
        if !self.items.iter().any(|(k, _)| *k == key) {
            self.items.push((key, app));
        }
    }

    fn remove(&mut self, key: &str) {
        self.items.retain(|(k, _)| k != key);
        if self.items.is_empty() {
            self.since = None;
        }
    }

    /// Due once the first held notification has waited the whole interval, or right away when
    /// quiet mode was turned off with some still held.
    fn take_due(&mut self, quiet: bool, every: Duration) -> Option<Vec<String>> {
        let waited = self.since.is_some_and(|t| t.elapsed() >= every);
        if self.items.is_empty() || (quiet && !waited) {
            return None;
        }
        self.since = None;
        Some(
            std::mem::take(&mut self.items)
                .into_iter()
                .map(|(_, a)| a)
                .collect(),
        )
    }
}

/// A phone notification on screen, keyed by the desktop's id for it.
struct Popup {
    device: String,
    phone_id: String,
    key: String,
    reply_id: Option<String>,
    actions: Vec<String>,
    icon: Option<String>,
    screenshot: bool,
    /// A sign-in code in the text, offered as a Copy button (as Phone Link does).
    code: Option<String>,
}

/// What a click on a pop-up asks for.
#[derive(Debug, PartialEq)]
enum Click {
    /// Send this to the phone (an action button or an inline reply).
    Phone(tether_core::Packet),
    /// Open the window's notifications, where the full reply box is.
    OpenWindow,
    Screenshot(&'static str),
    CopyCode(String),
    Nothing,
}

/// Action list for Notify: phone actions as "a<index>", a reply button when the app takes
/// replies, and "default" for a click on the pop-up itself. kdeconnect-kde
/// plugins/notifications/notification.cpp offers the same: the phone's actions and a Reply.
fn popup_actions(p: &Popup, caps: &[String]) -> Vec<String> {
    let mut v = vec![];
    if !caps.iter().any(|c| c == "actions") {
        return v;
    }
    if p.screenshot {
        for (k, label) in [("copy", "Copy"), ("save", "Save")] {
            v.extend([k.to_string(), label.to_string()]);
        }
        return v;
    }
    // GNOME shows three buttons at most; the reply and the code count as one each.
    let mut room = if p.reply_id.is_some() { 2 } else { 3 };
    if let Some(code) = &p.code {
        v.extend(["code".to_string(), format!("Copy {code}")]);
        room -= 1;
    }
    for (i, a) in p.actions.iter().take(room).enumerate() {
        v.extend([format!("a{i}"), a.clone()]);
    }
    if p.reply_id.is_some() {
        // With the "inline-reply" capability (KDE Plasma) this becomes a text field and the answer
        // arrives as NotificationReplied; elsewhere it is a button and opens the window.
        v.extend(["inline-reply".to_string(), "Reply".to_string()]);
    }
    v.extend(["default".to_string(), "Open Tether".to_string()]);
    v
}

fn click(p: &Popup, key: &str, reply: Option<&str>) -> Click {
    use tether_core::plugins::notification;
    if let Some(text) = reply {
        return match (&p.reply_id, text.trim().is_empty()) {
            (Some(id), false) => Click::Phone(notification::reply(id, text)),
            _ => Click::Nothing,
        };
    }
    match key {
        "default" | "inline-reply" => Click::OpenWindow,
        "copy" if p.screenshot => Click::Screenshot("copy"),
        "save" if p.screenshot => Click::Screenshot("save"),
        "code" => p.code.clone().map_or(Click::Nothing, Click::CopyCode),
        k => k
            .strip_prefix('a')
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| p.actions.get(i))
            .map_or(Click::Nothing, |a| {
                Click::Phone(notification::action(&p.phone_id, a))
            }),
    }
}

/// Pop-ups for phone notifications go over one session connection kept for the daemon's life:
/// KDE Plasma sends ActionInvoked and NotificationReplied only to the connection that created
/// the notification.
struct Desk {
    conn: zbus::Connection,
    caps: Vec<String>,
}

impl Desk {
    async fn open() -> Option<(Desk, Option<zbus::MessageStream>)> {
        let conn = crate::bus::session().await.ok()?;
        let caps = conn
            .call_method(
                Some(NOTIFICATIONS),
                PATH,
                Some(NOTIFICATIONS),
                "GetCapabilities",
                &(),
            )
            .await
            .ok()
            .and_then(|r| r.body().deserialize::<Vec<String>>().ok())
            .unwrap_or_default();
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(NOTIFICATIONS)
            .interface(NOTIFICATIONS)
            .build()
            .ok();
        let stream = match rule {
            Some(rule) => {
                zbus::MessageStream::for_match_rule(rule, &conn, std::num::NonZeroUsize::new(64))
                    .await
                    .ok()
            }
            None => None,
        };
        Some((Desk { conn, caps }, stream))
    }

    async fn show(&self, n: &Notification, p: &Popup, replaces: u32) -> Option<u32> {
        let summary = if n.title.is_empty() { &n.app } else { &n.title };
        // A phone can send megabytes of text; a pop-up shows a few lines.
        let body: String = n.text.chars().take(MAX_BODY_CHARS).collect();
        let actions = popup_actions(p, &self.caps);
        let mut hints: HashMap<&str, zbus::Variant> = HashMap::new();
        hints.insert("x-tether-mirrored", "true".into());
        // KDE Connect's sendnotifications (and GSConnect, Valent) skip this hint, so a phone
        // notification isn't sent back to the phone when they run alongside.
        hints.insert("x-kdeconnect-source-device", p.device.as_str().into());
        if p.reply_id.is_some() {
            hints.insert("x-kde-reply-placeholder-text", "Reply".into());
        }
        let reply = self
            .conn
            .call_method(
                Some(NOTIFICATIONS),
                PATH,
                Some(NOTIFICATIONS),
                "Notify",
                &(
                    n.app.as_str(),
                    replaces,
                    p.icon.as_deref().unwrap_or(""),
                    summary.as_str(),
                    escape(&body),
                    actions,
                    hints,
                    -1i32,
                ),
            )
            .await
            .map_err(|e| debug!("desktop notification failed: {e}"))
            .ok()?;
        reply.body().deserialize::<u32>().ok()
    }

    async fn close(&self, id: u32) {
        let _ = self
            .conn
            .call_method(
                Some(NOTIFICATIONS),
                PATH,
                Some(NOTIFICATIONS),
                "CloseNotification",
                &(id,),
            )
            .await;
    }
}

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const MAX_BODY_CHARS: usize = 2000;

async fn next_signal(s: &mut Option<zbus::MessageStream>) -> Option<zbus::Message> {
    use futures_util::StreamExt;
    match s {
        Some(st) => match st.next().await {
            Some(Ok(m)) => Some(m),
            Some(Err(_)) => None,
            None => {
                *s = None;
                None
            }
        },
        None => std::future::pending().await,
    }
}

pub async fn mirror(service: Service) {
    let mut events = service.subscribe();
    let (desk, mut signals) = match Desk::open().await {
        Some((d, s)) => (Some(d), s),
        None => (None, None),
    };
    // device/phone notification id -> desktop id, so dismissals on the phone close ours.
    let mut shown: HashMap<String, u32> = HashMap::new();
    let mut popups: HashMap<u32, Popup> = HashMap::new();
    let mut held = Held::default();
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let event = tokio::select! {
            e = events.recv() => match e {
                Ok(e) => e,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            },
            m = next_signal(&mut signals) => {
                let Some(m) = m else { continue };
                let header = m.header();
                let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                let (id, key, reply) = match member.as_str() {
                    "ActionInvoked" => match m.body().deserialize::<(u32, String)>() {
                        Ok((id, key)) => (id, key, None),
                        Err(_) => continue,
                    },
                    "NotificationReplied" => match m.body().deserialize::<(u32, String)>() {
                        Ok((id, text)) => (id, String::new(), Some(text)),
                        Err(_) => continue,
                    },
                    "NotificationClosed" => {
                        if let Ok((id, _)) = m.body().deserialize::<(u32, u32)>() {
                            if let Some(p) = popups.remove(&id) {
                                if shown.get(&p.key) == Some(&id) {
                                    shown.remove(&p.key);
                                }
                            }
                        }
                        continue;
                    }
                    _ => continue,
                };
                let Some(p) = popups.get(&id) else { continue };
                match click(p, &key, reply.as_deref()) {
                    Click::Phone(packet) => {
                        if let Err(e) = service.send(&p.device, packet) {
                            debug!("notification action not sent: {e}");
                        }
                    }
                    Click::OpenWindow => {
                        tokio::spawn(crate::tray::open_window_with(
                            serde_json::json!({"event": "show_notifications"}),
                        ));
                    }
                    Click::Screenshot(action) => {
                        tokio::spawn(screenshot_action(service.clone(), p.device.clone(), action));
                    }
                    Click::CopyCode(code) => {
                        tokio::task::spawn_blocking(move || {
                            if let Err(e) = crate::phonefiles::set_clipboard_text(&code) {
                                debug!("code not copied: {e:#}");
                            }
                        });
                    }
                    Click::Nothing => {}
                }
                continue;
            }
            // Only a quiet-mode summary waits on the clock; with nothing held there's no timer.
            _ = tick.tick(), if !held.items.is_empty() => {
                if !ENABLED.load(Ordering::Relaxed) {
                    held = Held::default();
                } else if !PAUSED.load(Ordering::Relaxed) {
                    let every = Duration::from_secs(60 * u64::from(QUIET_MINUTES.load(Ordering::Relaxed)));
                    if let Some(apps) = held.take_due(quiet(), every) {
                        show_summary(summary_text(&apps));
                    }
                }
                continue;
            }
        };
        match event {
            Event::Update {
                device_id,
                update: Update::Notification(n),
            } => {
                let key = format!("{device_id}/{}", n.id);
                let on_screen = shown.get(&key).copied();
                // Silent updates (resent on connect, or the icon arriving after the pop-up) only
                // refresh a pop-up that is still on screen, as kdeconnect-kde does.
                let refresh_only = n.silent;
                if !ENABLED.load(Ordering::Relaxed)
                    || PAUSED.load(Ordering::Relaxed)
                    || (refresh_only && on_screen.is_none())
                    || (n.title.is_empty() && n.text.is_empty())
                    || crate::spam::muted(&n.app, &n.title)
                {
                    continue;
                }
                if !refresh_only && quiet() && !has_code(&format!("{} {}", n.title, n.text)) {
                    held.add(key, n.app.clone());
                    continue;
                }
                let Some(desk) = &desk else { continue };
                let popup = Popup {
                    device: device_id.clone(),
                    phone_id: n.id.clone(),
                    key: key.clone(),
                    reply_id: n.reply_id.clone(),
                    actions: n.actions.clone(),
                    icon: n.icon_path.clone(),
                    screenshot: crate::phonefiles::is_screenshot(&n.app, &n.title, &n.text),
                    code: find_code(&format!("{} {}", n.title, n.text)),
                };
                if refresh_only {
                    // Nothing new to show: don't make the server pop it up again.
                    let same_icon = on_screen
                        .and_then(|id| popups.get(&id))
                        .is_some_and(|p| p.icon == popup.icon);
                    if same_icon {
                        continue;
                    }
                }
                let replaces = on_screen.unwrap_or(0);
                match desk.show(&n, &popup, replaces).await {
                    Some(id) => {
                        if replaces != 0 && replaces != id {
                            popups.remove(&replaces);
                        }
                        shown.insert(key, id);
                        popups.insert(id, popup);
                        // Resident pop-ups that never close: keep the maps bounded.
                        if popups.len() > 512 {
                            popups.clear();
                            shown.clear();
                        }
                    }
                    None => debug!("desktop notification failed"),
                }
            }
            Event::Update {
                device_id,
                update: Update::NotificationRemoved { id },
            } => {
                let key = format!("{device_id}/{id}");
                // Read or dismissed on the phone before the summary: nothing to tell about.
                held.remove(&key);
                if let Some(id) = shown.remove(&key) {
                    popups.remove(&id);
                    if let Some(desk) = &desk {
                        desk.close(id).await;
                    }
                }
            }
            Event::Update {
                update: Update::Call(c),
                ..
            } => {
                use tether_core::plugins::telephony::CallState;
                let who = c
                    .name
                    .clone()
                    .or(c.number.clone())
                    .unwrap_or_else(|| "Unknown number".into());
                // With the phone connected for calls over Bluetooth, the calls module shows the
                // ringing call itself, with Answer and Decline.
                if matches!(c.state, CallState::Ringing)
                    && crate::calls::rings_here(c.number.as_deref()).await
                {
                    continue;
                }
                let title = match c.state {
                    CallState::Ringing => "Incoming call",
                    CallState::Missed => "Missed call",
                    CallState::Talking => continue,
                };
                let mut desk = notify_rust::Notification::new();
                desk.appname("Tether")
                    .summary(title)
                    .body(&escape(&who))
                    .icon("call-start");
                match (&c.state, c.number.clone().filter(|n| !n.trim().is_empty())) {
                    (CallState::Missed, Some(number)) => {
                        // Call back only where calls go through this computer; a text works always.
                        if crate::calls::ready() {
                            desk.action("callback", "Call back");
                        }
                        desk.action("text", "Send a text");
                        tokio::spawn(missed_call_actions(desk, number, c.name.clone()));
                    }
                    _ => {
                        show(desk).await;
                    }
                }
            }
            Event::Device(d) if d.pair == PairState::RequestedByPeer => {
                let key = d.verification_key.unwrap_or_default();
                let mut desk = notify_rust::Notification::new();
                desk.appname("Tether")
                    .summary(&format!("{} wants to pair", d.name))
                    .body(&format!(
                        "Check that the phone shows {key}, then accept in Tether."
                    ));
                show(desk).await;
            }
            _ => {}
        }
    }
}

/// Shows a missed-call notification and acts on Call back or Send a text.
async fn missed_call_actions(
    desk: notify_rust::Notification,
    number: String,
    name: Option<String>,
) {
    let clicked = show_and_wait(desk, std::future::pending(), Until::Leave, |_| {}).await;
    match clicked.as_deref() {
        Some("callback") => {
            if let Err(e) = crate::calls::dial(&number).await {
                let mut desk = notify_rust::Notification::new();
                desk.appname("Tether")
                    .summary("Couldn't call back")
                    .body(&escape(&e.to_string()))
                    .icon("call-start");
                show(desk).await;
            }
        }
        Some("text") => {
            crate::tray::open_window_with(serde_json::json!({
                "event": "compose", "number": number, "name": name,
            }))
            .await;
        }
        _ => {}
    }
}

/// Copy or Save on a screenshot pop-up.
async fn screenshot_action(service: Service, device_id: String, action: &'static str) {
    let mut progress = notify_rust::Notification::new();
    progress
        .appname("Tether")
        .summary(if action == "copy" {
            "Copying the screenshot"
        } else {
            "Saving the screenshot"
        })
        .body("Getting it from your phone.");
    let handle = show(progress).await;
    let (summary, body) = if action == "copy" {
        match crate::phonefiles::copy_screenshot(&service, &device_id).await {
            Ok(()) => (
                "Screenshot copied".to_string(),
                "Paste it anywhere.".to_string(),
            ),
            Err(e) => ("Couldn't copy the screenshot".to_string(), e.to_string()),
        }
    } else {
        match crate::phonefiles::save_screenshot(&service, &device_id).await {
            Ok(p) => (
                "Screenshot saved".to_string(),
                p.to_string_lossy().into_owned(),
            ),
            Err(e) => ("Couldn't save the screenshot".to_string(), e.to_string()),
        }
    };
    let mut done = notify_rust::Notification::new();
    done.appname("Tether")
        .summary(&summary)
        .body(&escape(&body));
    if let Some(h) = &handle {
        done.id(h.id());
    }
    show(done).await;
}

/// "12 notifications from WhatsApp, Gmail and 3 others": apps with the most first.
pub fn summary_text(apps: &[String]) -> String {
    let mut counts: Vec<(&str, usize)> = vec![];
    for app in apps {
        let name = if app.trim().is_empty() {
            "other apps"
        } else {
            app.as_str()
        };
        match counts.iter_mut().find(|(a, _)| *a == name) {
            Some((_, n)) => *n += 1,
            None => counts.push((name, 1)),
        }
    }
    // Stable: equal counts keep the order they arrived in.
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    let names: Vec<&str> = counts.iter().map(|(a, _)| *a).collect();
    let from = match names.as_slice() {
        [] => "your phone".to_string(),
        [one] => (*one).to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b} and {c}"),
        // Four or more: a third name would be as long as "and 2 others".
        [a, b, rest @ ..] => format!("{a}, {b} and {} others", rest.len()),
    };
    let n = apps.len();
    let noun = if n == 1 {
        "notification"
    } else {
        "notifications"
    };
    format!("{n} {noun} from {from}")
}

/// A text with a sign-in code: shown at once even in quiet mode, codes expire within minutes.
pub fn has_code(text: &str) -> bool {
    find_code(text).is_some()
}

/// The sign-in code in a text: a code word and a 4-8 digit number standing alone. Same idea as the
/// window's `findCode`.
pub fn find_code(text: &str) -> Option<String> {
    const WORDS: [&str; 10] = [
        "code",
        "otp",
        "passcode",
        "pin",
        "password",
        "verification",
        "token",
        "kod",
        "codigo",
        "código",
    ];
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).collect();
    let at = words.iter().position(|w| WORDS.contains(w))?;
    let is_code = |w: &&&str| (4..=8).contains(&w.len()) && w.chars().all(|c| c.is_ascii_digit());
    // The number after the code word ("code is 482913"), else the one before ("482913 is your code").
    words[at..]
        .iter()
        .find(is_code)
        .or_else(|| words[..at].iter().rev().find(is_code))
        .map(|w| w.to_string())
}

/// One pop-up for everything quiet mode held back; a click opens the window's notifications.
fn show_summary(text: String) {
    let gen = SUMMARY_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    tokio::spawn(async move {
        let mut desk = notify_rust::Notification::new();
        // The summary is plain text in the spec; only the body takes markup.
        desk.appname("Tether")
            .summary(&text)
            .body("Open Tether to read them.")
            .icon(&std::env::var("FLATPAK_ID").unwrap_or_else(|_| "tether".into()))
            .action("default", "Open Tether");
        let prev = SUMMARY_ID.load(Ordering::Relaxed);
        if prev != 0 {
            desk.id(prev);
        }
        // A newer summary replaces this one (same id) and waits for its click itself.
        let replaced = async {
            while SUMMARY_GEN.load(Ordering::Relaxed) == gen {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        let clicked = show_and_wait(desk, replaced, Until::Leave, |id| {
            SUMMARY_ID.store(id, Ordering::Relaxed);
        })
        .await
        .as_deref()
            == Some("default");
        if clicked && SUMMARY_GEN.load(Ordering::Relaxed) == gen {
            crate::tray::open_window_with(serde_json::json!({"event": "show_notifications"})).await;
        }
    });
}

/// Pop-ups waiting for a click at most at once; each holds a D-Bus connection.
const MAX_WAITING: usize = 16;
static WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct WaitSlot;

impl WaitSlot {
    fn take() -> Option<WaitSlot> {
        // Counted before the check, so a slot exists from here on and its drop gives it back.
        let slot = WaitSlot;
        (WAITING.fetch_add(1, Ordering::SeqCst) < MAX_WAITING).then_some(slot)
    }
}

impl Drop for WaitSlot {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Shows a pop-up with buttons and returns the one clicked ("default" for the pop-up itself), or
/// None once it closes or `until` finishes first (`Until::Close` then takes the pop-up away).
/// The wait is async, on the pop-up's own connection (KDE sends a click only to the connection
/// that showed it): `wait_for_action` in `spawn_blocking` held a thread per pop-up for as long as
/// it sat in a notification list, over days enough to use up the blocking pool that every other
/// `spawn_blocking` needs. Past `MAX_WAITING` a pop-up shows without its buttons rather than with
/// buttons that do nothing.
pub async fn show_and_wait(
    mut n: notify_rust::Notification,
    until: impl std::future::Future<Output = ()>,
    then: Until,
    on_shown: impl FnOnce(u32),
) -> Option<String> {
    let slot = WaitSlot::take();
    if slot.is_none() {
        n.actions.clear();
    }
    let handle = n
        .show_async()
        .await
        .map_err(|e| debug!("desktop notification failed: {e}"))
        .ok()?;
    on_shown(handle.id());
    let _slot = slot?;
    let mut clicked = None;
    let ended = tokio::select! {
        _ = handle.wait_for_action_async(|r| {
            clicked = match r {
                notify_rust::NotificationResponse::Default => Some("default".to_string()),
                notify_rust::NotificationResponse::Action(a) => Some(a.clone()),
                _ => None,
            }
        }) => false,
        _ = until => true,
    };
    if ended && then == Until::Close {
        handle.close_async().await;
    }
    clicked
}

/// What `show_and_wait` does with the pop-up when its `until` finishes first.
#[derive(PartialEq)]
pub enum Until {
    /// Leave it: it was replaced, or stays useful without its buttons.
    Leave,
    /// Close it: what it offered is over.
    Close,
}

async fn show(n: notify_rust::Notification) -> Option<notify_rust::NotificationHandle> {
    tokio::task::spawn_blocking(move || n.show().ok())
        .await
        .ok()
        .flatten()
}

/// Many notification servers render a subset of HTML in the body.
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_pop_ups_are_capped_and_slots_come_back() {
        let slots: Vec<_> = (0..MAX_WAITING).filter_map(|_| WaitSlot::take()).collect();
        assert_eq!(slots.len(), MAX_WAITING);
        assert!(WaitSlot::take().is_none());
        drop(slots);
        assert!(WaitSlot::take().is_some());
        assert_eq!(WAITING.load(Ordering::SeqCst), 0);
    }

    fn apps(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn summary_uses_real_plurals_and_names_the_busiest_apps() {
        assert_eq!(
            summary_text(&apps(&["WhatsApp"])),
            "1 notification from WhatsApp"
        );
        assert_eq!(
            summary_text(&apps(&["WhatsApp", "WhatsApp"])),
            "2 notifications from WhatsApp"
        );
        assert_eq!(
            summary_text(&apps(&["Gmail", "WhatsApp", "WhatsApp"])),
            "3 notifications from WhatsApp and Gmail"
        );
        assert_eq!(
            summary_text(&apps(&["Gmail", "Signal", "WhatsApp"])),
            "3 notifications from Gmail, Signal and WhatsApp"
        );
        assert_eq!(
            summary_text(&apps(&["Gmail", "Signal", "WhatsApp", "Slack"])),
            "4 notifications from Gmail, Signal and 2 others"
        );
        let mut many = apps(&["WhatsApp"; 6]);
        many.extend(apps(&["Gmail", "Gmail", "Signal", "Slack", "Maps"]));
        many.push(String::new());
        assert_eq!(
            summary_text(&many),
            "12 notifications from WhatsApp, Gmail and 4 others"
        );
        assert_eq!(
            summary_text(&apps(&["A", "B", "C", "C", "D"])),
            "5 notifications from C, A and 2 others"
        );
        assert_eq!(
            summary_text(&apps(&["A", "A", "B", "C"])),
            "4 notifications from A, B and C"
        );
    }

    fn popup(reply: bool, actions: &[&str]) -> Popup {
        Popup {
            device: "d".into(),
            phone_id: "0|com.chat|1".into(),
            key: "d/0|com.chat|1".into(),
            reply_id: reply.then(|| "uuid".into()),
            actions: actions.iter().map(|a| a.to_string()).collect(),
            icon: None,
            screenshot: false,
            code: None,
        }
    }

    #[test]
    fn popup_buttons_send_actions_and_replies_to_the_phone() {
        let caps = vec!["actions".to_string(), "body".to_string()];
        let p = popup(true, &["Mark as read", "Mute", "Archive"]);
        assert_eq!(
            popup_actions(&p, &caps),
            [
                "a0",
                "Mark as read",
                "a1",
                "Mute",
                "inline-reply",
                "Reply",
                "default",
                "Open Tether"
            ]
        );
        assert!(popup_actions(&p, &[]).is_empty(), "server without buttons");
        let Click::Phone(action) = click(&p, "a1", None) else {
            panic!("no action packet")
        };
        assert_eq!(action.kind, "kdeconnect.notification.action");
        assert_eq!(
            (action.str("key"), action.str("action")),
            (Some("0|com.chat|1"), Some("Mute"))
        );
        let Click::Phone(reply) = click(&p, "", Some("On my way")) else {
            panic!("no reply packet")
        };
        assert_eq!(reply.kind, "kdeconnect.notification.reply");
        assert_eq!(
            (reply.str("requestReplyId"), reply.str("message")),
            (Some("uuid"), Some("On my way"))
        );
        assert_eq!(click(&p, "", Some("  ")), Click::Nothing);
        assert_eq!(click(&p, "inline-reply", None), Click::OpenWindow);
        assert_eq!(click(&p, "a9", None), Click::Nothing);
        assert_eq!(click(&p, "copy", None), Click::Nothing);
        assert_eq!(click(&popup(false, &[]), "", Some("hi")), Click::Nothing);
        let mut shot = popup(false, &["Share"]);
        shot.screenshot = true;
        assert_eq!(
            popup_actions(&shot, &caps),
            ["copy", "Copy", "save", "Save"]
        );
        assert_eq!(click(&shot, "save", None), Click::Screenshot("save"));
        // A text with a sign-in code gets a Copy button first; the phone's actions make room.
        let mut texted = popup(true, &["Mark as read", "Mute"]);
        texted.code = Some("482913".into());
        assert_eq!(
            popup_actions(&texted, &caps),
            [
                "code",
                "Copy 482913",
                "a0",
                "Mark as read",
                "inline-reply",
                "Reply",
                "default",
                "Open Tether"
            ]
        );
        assert_eq!(
            click(&texted, "code", None),
            Click::CopyCode("482913".into())
        );
        assert_eq!(click(&popup(false, &[]), "code", None), Click::Nothing);
    }

    #[test]
    fn verification_codes_are_spotted() {
        assert!(has_code("Your verification code is 482913"));
        assert!(has_code("G-123456 is your Google code"));
        assert!(has_code("Use 1234 as your PIN"));
        assert!(!has_code("Lunch at 1230?"));
        assert!(!has_code("Your code review is ready"));
        assert!(!has_code("Call me at 5551234567 about the code"));
        assert_eq!(
            find_code(
                "Northside Bank: your verification code is 482913. It expires in 10 minutes."
            ),
            Some("482913".into())
        );
        assert_eq!(
            find_code("G-123456 is your Google code"),
            Some("123456".into())
        );
        assert_eq!(find_code("In 2026 your code is 4829"), Some("4829".into()));
    }

    #[test]
    fn held_notifications_wait_for_the_interval() {
        let mut held = Held::default();
        let hour = Duration::from_secs(3600);
        assert!(held.take_due(true, hour).is_none(), "nothing held");
        held.add("p/1".into(), "WhatsApp".into());
        held.add("p/1".into(), "WhatsApp".into());
        held.add("p/2".into(), "Gmail".into());
        assert!(held.take_due(true, hour).is_none(), "not an hour yet");
        assert_eq!(
            held.take_due(true, Duration::ZERO).unwrap(),
            ["WhatsApp", "Gmail"]
        );
        assert!(held.take_due(true, Duration::ZERO).is_none(), "shown once");
        held.add("p/3".into(), "Maps".into());
        held.remove("p/3");
        assert!(
            held.take_due(false, hour).is_none(),
            "dismissed on the phone"
        );
        held.add("p/4".into(), "Maps".into());
        assert_eq!(
            held.take_due(false, hour).unwrap(),
            ["Maps"],
            "quiet mode turned off"
        );
    }

    /// A server that says yes to every pop-up.
    struct Server;

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Server {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            _app: String,
            _replaces: u32,
            _icon: String,
            _summary: String,
            _body: String,
            _actions: Vec<String>,
            _hints: HashMap<String, zbus::OwnedVariant>,
            _timeout: i32,
        ) -> u32 {
            7
        }
    }

    /// D-Bus strings can't hold a NUL: the bus hangs up on whoever sends one, and every later
    /// pop-up went over that same connection.
    #[tokio::test]
    async fn a_nul_in_a_notification_does_not_end_the_pop_ups() {
        let Some(bus) = crate::bus::testing::Bus::start() else {
            return;
        };
        let server = bus.conn().await;
        server.object_server().at(PATH, Server).await.unwrap();
        server.request_name(NOTIFICATIONS).await.unwrap();
        let desk = Desk {
            conn: bus.conn().await,
            caps: vec!["actions".into()],
        };
        let mut p = popup(false, &["Ok\0ay"]);
        p.device = "d".into();
        let bad = Notification {
            app: "A\0".into(),
            title: "Hi\0".into(),
            text: "one\0two".into(),
            ..Default::default()
        };
        assert_eq!(desk.show(&bad, &p, 0).await, Some(7));
        let good = Notification {
            title: "Hi".into(),
            ..Default::default()
        };
        assert_eq!(desk.show(&good, &popup(false, &[]), 0).await, Some(7));
    }
}
