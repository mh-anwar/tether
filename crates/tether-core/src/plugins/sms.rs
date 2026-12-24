//! Text messages. kdeconnect-android:src/org/kde/kdeconnect/Plugins/SMSPlugin
//! The phone answers `request_conversations` with the newest message of every thread, and
//! `request_conversation` with a page of one thread.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};

use super::{DeviceData, Outcome, Update};
use crate::Packet;

pub const MESSAGES: &str = "kdeconnect.sms.messages";
pub const REQUEST: &str = "kdeconnect.sms.request";
pub const REQUEST_CONVERSATIONS: &str = "kdeconnect.sms.request_conversations";
pub const REQUEST_CONVERSATION: &str = "kdeconnect.sms.request_conversation";
pub const REQUEST_ATTACHMENT: &str = "kdeconnect.sms.request_attachment";
pub const ATTACHMENT_FILE: &str = "kdeconnect.sms.attachment_file";

/// Android `Telephony.Sms.MESSAGE_TYPE_*`.
pub const TYPE_INBOX: i64 = 1;
pub const TYPE_SENT: i64 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Address {
    pub address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Attachment {
    #[serde(default, deserialize_with = "lenient_i64")]
    pub part_id: i64,
    #[serde(default, deserialize_with = "lenient_string")]
    pub mime_type: String,
    /// Base64 thumbnail sent inline by the phone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoded_thumbnail: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    pub unique_identifier: String,
}

/// Fields are read leniently (numbers as strings, null for absent, one bad attachment skipped):
/// kdeconnect-kde's conversationmessage.cpp reads them through QVariant conversions, so other
/// senders get away with it there too.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    #[serde(rename = "_id", default, deserialize_with = "lenient_i64")]
    pub id: i64,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub thread_id: i64,
    #[serde(default, deserialize_with = "lenient_string")]
    pub body: String,
    #[serde(default, deserialize_with = "lenient_addresses")]
    pub addresses: Vec<Address>,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub date: i64,
    #[serde(rename = "type", default, deserialize_with = "lenient_i64")]
    pub kind: i64,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub read: i64,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub sub_id: i64,
    #[serde(default, deserialize_with = "lenient_i64")]
    pub event: i64,
    #[serde(default, deserialize_with = "lenient_attachments")]
    pub attachments: Vec<Attachment>,
}

/// Bounds on what one message may carry, so a hostile phone can't make us keep huge lists.
const MAX_ADDRESSES: usize = 256;
const MAX_ATTACHMENTS: usize = 64;

fn lenient_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
            .unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        Value::Bool(b) => i64::from(b),
        _ => 0,
    })
}

fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

fn lenient_addresses<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Address>, D::Error> {
    let Value::Array(list) = Value::deserialize(d)? else {
        return Ok(vec![]);
    };
    Ok(list
        .into_iter()
        .filter_map(|v| match v {
            Value::Object(mut o) => match o.remove("address") {
                Some(Value::String(a)) => Some(a),
                _ => None,
            },
            // Older senders put plain strings in the list.
            Value::String(a) => Some(a),
            _ => None,
        })
        .take(MAX_ADDRESSES)
        .map(|address| Address { address })
        .collect())
}

fn lenient_attachments<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Attachment>, D::Error> {
    let Value::Array(list) = Value::deserialize(d)? else {
        return Ok(vec![]);
    };
    Ok(list
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .take(MAX_ATTACHMENTS)
        .collect())
}

pub(super) fn handle(data: &mut DeviceData, p: &Packet, out: &mut Outcome) {
    let Some(list) = p.body.get("messages").and_then(Value::as_array) else {
        return;
    };
    // Parse one by one so a single odd message doesn't drop the whole batch. Android thread ids
    // start at 1; without one a message can't be placed in a conversation.
    let messages: Vec<Message> = list
        .iter()
        .filter_map(|v| serde_json::from_value::<Message>(v.clone()).ok())
        .filter(|m| m.thread_id > 0)
        .collect();
    for m in &messages {
        data.threads
            .entry(m.thread_id)
            .or_default()
            .insert(m.id, m.clone());
    }
    if !messages.is_empty() {
        out.updates.push(Update::Messages { messages });
    }
}

/// Newest message of each thread, newest thread first.
pub fn thread_heads(data: &DeviceData) -> Vec<Message> {
    let mut v: Vec<Message> = data
        .threads
        .values()
        .filter_map(|t| t.values().max_by_key(|m| m.date).cloned())
        .collect();
    v.sort_by_key(|m| std::cmp::Reverse(m.date));
    v
}

pub fn thread(data: &DeviceData, thread_id: i64) -> Vec<Message> {
    let mut v: Vec<Message> = data
        .threads
        .get(&thread_id)
        .map(|t| t.values().cloned().collect())
        .unwrap_or_default();
    v.sort_by_key(|m| m.date);
    v
}

/// A conversation in short, for telling strangers and spam apart without copying every text.
#[derive(Debug, Clone)]
pub struct Glance {
    pub thread_id: i64,
    pub addresses: Vec<String>,
    /// Whether anything in it was sent from this phone.
    pub wrote: bool,
    /// The newest received texts, at most `GLANCE_TEXTS`.
    pub recent: Vec<String>,
}

const GLANCE_TEXTS: usize = 5;

pub fn glances(data: &DeviceData) -> Vec<Glance> {
    data.threads
        .iter()
        .filter_map(|(&thread_id, t)| {
            let newest = t.values().max_by_key(|m| m.date)?;
            let mut received: Vec<&Message> = t.values().filter(|m| m.kind == TYPE_INBOX).collect();
            received.sort_by_key(|m| std::cmp::Reverse(m.date));
            Some(Glance {
                thread_id,
                addresses: newest.addresses.iter().map(|a| a.address.clone()).collect(),
                wrote: t.values().any(|m| m.kind != TYPE_INBOX),
                recent: received
                    .iter()
                    .take(GLANCE_TEXTS)
                    .map(|m| m.body.clone())
                    .collect(),
            })
        })
        .collect()
}

/// Texts on this computer (every conversation) whose body contains `query`, ignoring case;
/// newest first, at most `limit`. Only what the phone has sent so far: KDE Connect has no search
/// on the phone.
pub fn search(data: &DeviceData, query: &str, limit: usize) -> Vec<Message> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let mut v: Vec<Message> = data
        .threads
        .values()
        .flat_map(|t| t.values())
        .filter(|m| m.body.to_lowercase().contains(&q))
        .cloned()
        .collect();
    v.sort_by_key(|m| std::cmp::Reverse(m.date));
    v.truncate(limit);
    v
}

/// Sends a text. Protocol version 2 of the request uses an address list (group messages).
pub fn send(addresses: &[String], body: &str, sub_id: Option<i64>) -> Packet {
    let addrs: Vec<Value> = addresses.iter().map(|a| json!({"address": a})).collect();
    let mut b = json!({"version": 2, "addresses": addrs, "messageBody": body});
    if let (Some(id), Some(obj)) = (sub_id, b.as_object_mut()) {
        obj.insert("subID".into(), json!(id));
    }
    Packet::new(REQUEST, b)
}

pub fn request_conversations() -> Packet {
    Packet::new(REQUEST_CONVERSATIONS, json!({}))
}

/// Older messages of one thread: up to `count` messages dated before `before` (ms).
pub fn request_conversation(thread_id: i64, before: Option<i64>, count: Option<i64>) -> Packet {
    let mut b = json!({"threadID": thread_id});
    if let Some(obj) = b.as_object_mut() {
        if let Some(t) = before {
            obj.insert("rangeStartTimestamp".into(), json!(t));
        }
        if let Some(n) = count {
            obj.insert("numberToRequest".into(), json!(n));
        }
    }
    Packet::new(REQUEST_CONVERSATION, b)
}

pub fn request_attachment(part_id: i64, unique_identifier: &str) -> Packet {
    Packet::new(
        REQUEST_ATTACHMENT,
        json!({"part_id": part_id, "unique_identifier": unique_identifier}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_messages_and_skips_bad_ones() {
        let p = Packet::from_line(
            br#"{"id":1,"type":"kdeconnect.sms.messages","body":{"messages":[
              {"_id":5,"thread_id":2,"body":"hello","addresses":[{"address":"+1555"}],"date":1000,"type":1,"read":0},
              {"_id":"oops","thread_id":[]},
              {"_id":6,"thread_id":2,"body":"later","addresses":[{"address":"+1555"}],"date":2000,"type":2,"read":1}
            ]}}"#,
        );
        let Ok(p) = p else { panic!("parse") };
        let mut d = DeviceData::default();
        let mut out = Outcome::default();
        handle(&mut d, &p, &mut out);
        let heads = thread_heads(&d);
        assert_eq!(heads.len(), 1);
        assert_eq!(heads[0].body, "later");
        assert_eq!(thread(&d, 2).len(), 2);
        let found = search(&d, "  HEL ", 10);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].body, "hello");
        assert_eq!(search(&d, "l", 10)[0].body, "later", "newest first");
        assert_eq!(search(&d, "l", 1).len(), 1);
        assert!(search(&d, " ", 10).is_empty());
    }

    #[test]
    fn lenient_fields_and_mms() {
        let p = Packet::new(
            MESSAGES,
            json!({"version": 2, "messages": [
                {"_id": "7", "thread_id": "3", "body": null, "date": 1.7e12, "type": "1", "read": true,
                 "sub_id": -1, "event": 3,
                 "addresses": [{"address": "+1555"}, "+1666", {"address": 5}, 7],
                 "attachments": [
                    {"part_id": 11, "mime_type": "image/jpeg", "encoded_thumbnail": "AAAA",
                     "unique_identifier": "u1"},
                    "junk",
                    {"part_id": "12", "mime_type": "image/png", "unique_identifier": "u2"}
                 ]},
                {"_id": 8, "thread_id": 3, "body": "x", "addresses": "nope", "attachments": {}}
            ]}),
        );
        let mut d = DeviceData::default();
        let mut out = Outcome::default();
        handle(&mut d, &p, &mut out);
        let t = thread(&d, 3);
        assert_eq!(t.len(), 2);
        let m = t
            .iter()
            .find(|m| m.id == 7)
            .cloned()
            .unwrap_or_else(|| panic!("no 7"));
        assert_eq!(
            (m.body.as_str(), m.date, m.kind, m.read, m.sub_id, m.event),
            ("", 1_700_000_000_000, 1, 1, -1, 3)
        );
        let addrs: Vec<&str> = m.addresses.iter().map(|a| a.address.as_str()).collect();
        assert_eq!(addrs, ["+1555", "+1666"]);
        assert_eq!(m.attachments.len(), 2);
        assert_eq!(m.attachments[1].part_id, 12);
        // A huge address list is cut down.
        let many: Vec<Value> = (0..1000)
            .map(|i| json!({"address": format!("{i}")}))
            .collect();
        let p = Packet::new(
            MESSAGES,
            json!({"messages": [{"_id": 9, "thread_id": 4, "addresses": many}]}),
        );
        handle(&mut d, &p, &mut out);
        assert_eq!(thread(&d, 4)[0].addresses.len(), MAX_ADDRESSES);
    }
}
