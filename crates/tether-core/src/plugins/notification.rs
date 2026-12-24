//! Phone notifications. kdeconnect-android:src/org/kde/kdeconnect/Plugins/NotificationsPlugin

use serde::Serialize;
use serde_json::{json, Value};

use super::{DeviceData, Outcome, Update};
use crate::Packet;

pub const NOTIFICATION: &str = "kdeconnect.notification";
pub const REQUEST: &str = "kdeconnect.notification.request";
pub const REPLY: &str = "kdeconnect.notification.reply";
pub const ACTION: &str = "kdeconnect.notification.action";

/// One message of a chat notification.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub sender: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Notification {
    pub id: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub time: i64,
    pub dismissable: bool,
    /// Present when the app supports inline replies (messaging apps).
    pub reply_id: Option<String>,
    pub actions: Vec<String>,
    /// Already on the phone before we connected; shown in the list but not popped up.
    pub silent: bool,
    pub icon_hash: Option<String>,
    /// Local path once the icon payload has been downloaded.
    pub icon_path: Option<String>,
    /// The messages a chat app's notification holds, oldest first (`extractConversation`).
    #[serde(skip)]
    pub conversation: Vec<Line>,
    /// The group's name, for a group chat only.
    #[serde(skip)]
    pub group_name: Option<String>,
}

/// A phone shows a few dozen at most; past this the oldest is forgotten so a broken or hostile
/// peer can't grow memory without bound.
const MAX_NOTIFICATIONS: usize = 500;
/// Android shows at most three action buttons; a little slack for other senders.
const MAX_ACTIONS: usize = 8;
/// Android keeps 25 messages in one notification.
const MAX_LINES: usize = 100;

pub(super) fn handle(data: &mut DeviceData, p: &Packet, out: &mut Outcome) {
    let Some(id) = p.str("id").map(String::from) else {
        return;
    };
    if p.bool("isCancel") == Some(true) {
        data.notifications.remove(&id);
        out.updates.push(Update::NotificationRemoved { id });
        return;
    }
    let n = Notification {
        app: p.str("appName").unwrap_or("").into(),
        title: p.str("title").unwrap_or("").into(),
        text: p
            .str("text")
            .or_else(|| p.str("ticker"))
            .unwrap_or("")
            .into(),
        time: p.i64("time").unwrap_or(p.id),
        dismissable: p.bool("isClearable").unwrap_or(true),
        reply_id: p
            .str("requestReplyId")
            .filter(|s| !s.is_empty())
            .map(String::from),
        actions: p
            .body
            .get("actions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter(|t| !t.is_empty())
                    .take(MAX_ACTIONS)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default(),
        silent: p.bool("silent").unwrap_or(false),
        conversation: p
            .body
            .get("conversation")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .rev()
                    .take(MAX_LINES)
                    .rev()
                    .filter_map(|m| {
                        Some(Line {
                            sender: m.get("sender")?.as_str()?.into(),
                            content: m.get("content")?.as_str()?.into(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        group_name: p.str("groupName").map(String::from),
        icon_hash: p.str("payloadHash").map(String::from),
        icon_path: data
            .notifications
            .get(&id)
            .and_then(|old| old.icon_path.clone()),
        id: id.clone(),
    };
    if !data.notifications.contains_key(&id) && data.notifications.len() >= MAX_NOTIFICATIONS {
        let oldest = data
            .notifications
            .values()
            .min_by_key(|n| n.time)
            .map(|n| n.id.clone());
        if let Some(old) = oldest {
            data.notifications.remove(&old);
            out.updates.push(Update::NotificationRemoved { id: old });
        }
    }
    data.notifications.insert(id, n.clone());
    out.updates.push(Update::Notification(n));
}

pub fn dismiss(id: &str) -> Packet {
    Packet::new(REQUEST, json!({"cancel": id}))
}

pub fn reply(reply_id: &str, message: &str) -> Packet {
    Packet::new(
        REPLY,
        json!({"requestReplyId": reply_id, "message": message}),
    )
}

pub fn action(id: &str, action: &str) -> Packet {
    Packet::new(ACTION, json!({"key": id, "action": action}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle_one(data: &mut DeviceData, body: Value) -> Outcome {
        let mut out = Outcome::default();
        handle(data, &Packet::new(NOTIFICATION, body), &mut out);
        out
    }

    #[test]
    fn android_fields_and_hostile_input() {
        let mut data = DeviceData::default();
        // What NotificationsPlugin.kt sends: time as a string, lowercase MD5 hash, actions.
        handle_one(
            &mut data,
            json!({"id": "0|com.app|1|null|10", "appName": "App", "title": "Hi", "text": "there",
                "time": "1700000000000", "isClearable": true, "silent": false,
                "requestReplyId": "uuid", "actions": ["Mark as read", 5, ""],
                "payloadHash": "0123456789abcdef0123456789abcdef"}),
        );
        let n = &data.notifications["0|com.app|1|null|10"];
        assert_eq!(n.time, 1_700_000_000_000);
        assert_eq!(n.actions, ["Mark as read"]);
        assert_eq!(n.reply_id.as_deref(), Some("uuid"));
        // Contents blocked for the app on the phone: only the ticker or nothing at all.
        handle_one(&mut data, json!({"id": "b", "ticker": "App: new message"}));
        assert_eq!(data.notifications["b"].text, "App: new message");
        // Wrong types don't panic; a missing id is ignored.
        handle_one(
            &mut data,
            json!({"id": "c", "title": 3, "actions": "x", "time": [1]}),
        );
        assert!(handle_one(&mut data, json!({"title": "no id"}))
            .updates
            .is_empty());
        // Removal.
        let out = handle_one(&mut data, json!({"id": "b", "isCancel": true}));
        assert!(matches!(&out.updates[..], [Update::NotificationRemoved { id }] if id == "b"));
        assert!(!data.notifications.contains_key("b"));
    }

    #[test]
    fn notification_count_is_bounded() {
        let mut data = DeviceData::default();
        for i in 0..MAX_NOTIFICATIONS + 10 {
            handle_one(
                &mut data,
                json!({"id": format!("n{i}"), "time": i, "title": "t",
                    "actions": vec!["a"; 100]}),
            );
        }
        assert_eq!(data.notifications.len(), MAX_NOTIFICATIONS);
        assert!(!data.notifications.contains_key("n0"));
        assert_eq!(data.notifications["n509"].actions.len(), MAX_ACTIONS);
    }
}
