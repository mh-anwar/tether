//! Contacts, used to put names on threads and calls.
//! kdeconnect-android plugins/contacts/ContactsPlugin.kt: the phone sends vCards exported by
//! Android's own `ContactsContract.Contacts.CONTENT_VCARD_URI` (vCard 2.1, so non-ASCII names come
//! quoted-printable with a charset parameter).
//!
//! Like kdeconnect-kde plugins/contacts/contactsplugin.cpp `handleResponseUIDsTimestamps`, we keep
//! each card by uid with the phone's timestamp, ask only for new or changed cards and forget the
//! ones the phone no longer lists, so deleted contacts don't keep labelling numbers.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{DeviceData, Outcome, Update};
use crate::Packet;

pub const REQUEST_UIDS: &str = "kdeconnect.contacts.request_all_uids_timestamps";
pub const REQUEST_VCARDS: &str = "kdeconnect.contacts.request_vcards_by_uid";
pub const RESPONSE_UIDS: &str = "kdeconnect.contacts.response_uids_timestamps";
pub const RESPONSE_VCARDS: &str = "kdeconnect.contacts.response_vcards";

/// Far more than any phone holds; stops a broken or hostile peer from growing memory and the
/// on-disk cache without bound.
const MAX_CONTACTS: usize = 50_000;
const MAX_UID_LEN: usize = 64;
const MAX_NUMBERS: usize = 32;
const MAX_NAME_CHARS: usize = 256;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
struct Card {
    /// The phone's timestamp for this contact, so unchanged cards aren't fetched again.
    #[serde(default)]
    stamp: i64,
    name: String,
    numbers: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Contacts {
    /// Normalized number -> display name, rebuilt from `cards`. Caches written before cards were
    /// kept by uid have only this; it is replaced by the first full set of cards.
    #[serde(default)]
    by_number: HashMap<String, String>,
    #[serde(default)]
    cards: HashMap<String, Card>,
    /// Timestamps from the last uid list for cards we asked for and haven't received yet.
    #[serde(skip)]
    pending: HashMap<String, i64>,
}

impl Contacts {
    pub fn name_for(&self, number: &str) -> Option<String> {
        let n = normalize(number);
        if n.is_empty() {
            return None;
        }
        self.by_number.get(&n).cloned().or_else(|| {
            // Match on the last 9 digits so "+1 555 123 4567" finds "5551234567".
            let tail = tail(&n);
            self.by_number
                .iter()
                .find(|(k, _)| tail.len() >= 7 && tail == super::contacts::tail(k))
                .map(|(_, v)| v.clone())
        })
    }

    /// (name, number) pairs sorted by name, for pickers.
    pub fn all(&self) -> Vec<(String, String)> {
        let mut v: Vec<_> = self
            .by_number
            .iter()
            .map(|(n, name)| (name.clone(), n.clone()))
            .collect();
        v.sort();
        v
    }

    pub fn len(&self) -> usize {
        self.by_number.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_number.is_empty()
    }

    fn rebuild(&mut self) {
        self.by_number.clear();
        // Sorted by uid so a number shared by two contacts always gets the same name.
        let mut cards: Vec<_> = self.cards.iter().collect();
        cards.sort_by(|a, b| a.0.cmp(b.0));
        for (_, c) in cards {
            for n in &c.numbers {
                self.by_number
                    .entry(n.clone())
                    .or_insert_with(|| c.name.clone());
            }
        }
    }

    /// Handles the phone's uid list: forgets cards it no longer has and returns the uids whose
    /// card is new or changed.
    fn sync_uids(&mut self, listed: &[(String, i64)]) -> Vec<String> {
        let keep: HashSet<&str> = listed.iter().map(|(u, _)| u.as_str()).collect();
        let before = self.cards.len();
        self.cards.retain(|uid, _| keep.contains(uid.as_str()));
        if self.cards.len() != before || (listed.is_empty() && !self.by_number.is_empty()) {
            self.rebuild();
        }
        self.pending.clear();
        let mut wanted = vec![];
        for (uid, stamp) in listed {
            if self.cards.get(uid).map(|c| c.stamp) != Some(*stamp) {
                self.pending.insert(uid.clone(), *stamp);
                wanted.push(uid.clone());
            }
        }
        wanted
    }

    fn add_cards(&mut self, cards: impl IntoIterator<Item = (String, Option<Card>)>) {
        for (uid, card) in cards {
            let stamp = self.pending.remove(&uid).unwrap_or(0);
            match card {
                Some(card) if self.cards.len() < MAX_CONTACTS || self.cards.contains_key(&uid) => {
                    self.cards.insert(uid, Card { stamp, ..card });
                }
                // No usable name or number: drop any older version of it.
                None => {
                    self.cards.remove(&uid);
                }
                Some(_) => {}
            }
        }
        self.rebuild();
    }
}

fn normalize(n: &str) -> String {
    n.chars().filter(|c| c.is_ascii_digit()).collect()
}

fn tail(n: &str) -> &str {
    let len = n.len();
    &n[len.saturating_sub(9)..]
}

/// Uid strings from `uids`, bounded and de-duplicated.
fn uids(p: &Packet) -> Vec<String> {
    let mut seen = HashSet::new();
    p.body
        .get("uids")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|u| !u.is_empty() && u.len() <= MAX_UID_LEN)
                .filter(|u| seen.insert(*u))
                .take(MAX_CONTACTS)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn handle(data: &mut DeviceData, p: &Packet, out: &mut Outcome) {
    // Without a uid list the packet is malformed; an empty list would forget every contact.
    if !p.body.get("uids").is_some_and(Value::is_array) {
        return;
    }
    let uids = uids(p);
    if p.kind == RESPONSE_UIDS {
        // Android sends each timestamp as a number; tolerate strings too.
        let listed: Vec<(String, i64)> = uids
            .into_iter()
            .map(|u| {
                let stamp = p.i64(&u).unwrap_or(0);
                (u, stamp)
            })
            .collect();
        let wanted = data.contacts.sync_uids(&listed);
        if !wanted.is_empty() {
            out.replies
                .push(Packet::new(REQUEST_VCARDS, json!({"uids": wanted})));
        }
        // The phone answered, so the window can count contacts as working even when no card changed.
        out.updates.push(Update::Contacts {
            count: data.contacts.len(),
        });
        return;
    }
    let cards: Vec<(String, Option<Card>)> = uids
        .into_iter()
        .filter_map(|uid| {
            let card = p.str(&uid)?;
            let card = parse_vcard(card);
            Some((uid, card))
        })
        .collect();
    data.contacts.add_cards(cards);
    out.updates.push(Update::Contacts {
        count: data.contacts.len(),
    });
}

/// Name and numbers of one vCard (2.1, 3.0 or 4.0). `None` when it has no name or no number.
fn parse_vcard(card: &str) -> Option<Card> {
    let mut name = None;
    let mut structured = None;
    let mut numbers: Vec<String> = vec![];
    for line in logical_lines(card) {
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let mut params = key.split(';');
        let prop = params.next().unwrap_or("");
        // "item1.TEL" groups are allowed by the spec.
        let prop = prop.rsplit('.').next().unwrap_or("").to_ascii_uppercase();
        if !matches!(prop.as_str(), "FN" | "N" | "TEL") {
            continue;
        }
        let value = decode_value(params, raw);
        match prop.as_str() {
            "FN" => {
                let v = unescape(value.trim());
                if !v.trim().is_empty() {
                    name = Some(v.trim().to_string());
                }
            }
            "N" => structured = Some(name_from_n(&value)),
            _ => {
                let n = normalize(&value);
                if !n.is_empty() && !numbers.contains(&n) && numbers.len() < MAX_NUMBERS {
                    numbers.push(n);
                }
            }
        }
    }
    let name = name.or(structured.filter(|n| !n.is_empty()))?;
    if numbers.is_empty() {
        return None;
    }
    Some(Card {
        stamp: 0,
        name: name.chars().take(MAX_NAME_CHARS).collect(),
        numbers,
    })
}

/// Joins folded lines (RFC 6350 3.2: CRLF followed by a space or tab) and vCard 2.1
/// quoted-printable soft line breaks (a value ending in `=` continues on the next line).
fn logical_lines(card: &str) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let mut qp_continues = false;
    for raw in card.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(last) = lines.last_mut() {
            if qp_continues {
                last.pop(); // the soft-break '='
                last.push_str(raw);
                qp_continues = is_qp(last) && last.ends_with('=');
                continue;
            }
            if let Some(rest) = raw.strip_prefix([' ', '\t']) {
                last.push_str(rest);
                qp_continues = is_qp(last) && last.ends_with('=');
                continue;
            }
        }
        lines.push(raw.to_string());
        qp_continues = is_qp(raw) && raw.ends_with('=');
    }
    lines
}

fn is_qp(line: &str) -> bool {
    line.split_once(':').is_some_and(|(k, _)| {
        k.split(';').skip(1).any(|p| {
            let p = p.trim().to_ascii_uppercase();
            p == "QUOTED-PRINTABLE" || p == "ENCODING=QUOTED-PRINTABLE"
        })
    })
}

/// Applies ENCODING=QUOTED-PRINTABLE and CHARSET= from the parameters.
fn decode_value<'a>(params: impl Iterator<Item = &'a str>, raw: &str) -> String {
    let mut qp = false;
    let mut charset = String::from("UTF-8");
    for p in params {
        let p = p.trim();
        let upper = p.to_ascii_uppercase();
        if upper == "QUOTED-PRINTABLE" || upper == "ENCODING=QUOTED-PRINTABLE" {
            qp = true;
        } else if let Some(c) = upper.strip_prefix("CHARSET=") {
            charset = c.trim_matches('"').to_string();
        }
    }
    if !qp {
        return raw.to_string();
    }
    let bytes = decode_qp(raw);
    match charset.as_str() {
        // Latin-1 maps byte for byte onto the first 256 code points.
        "ISO-8859-1" | "LATIN1" | "WINDOWS-1252" | "US-ASCII" => {
            bytes.iter().map(|&b| char::from(b)).collect()
        }
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn decode_qp(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            let hex = b
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok());
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// vCard 3.0/4.0 text escapes: `\,` `\;` `\\` `\n`.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push(' '),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// "Family;Given;Middle;Prefix;Suffix" -> "Prefix Given Middle Family Suffix".
fn name_from_n(value: &str) -> String {
    let mut parts: Vec<String> = vec![];
    let mut cur = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ';' => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    parts.push(cur);
    let get = |i: usize| parts.get(i).map(|s| s.trim()).unwrap_or("");
    [get(3), get(1), get(2), get(0), get(4)]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contacts_from(card: &str) -> Contacts {
        let mut c = Contacts::default();
        c.add_cards([("1".to_string(), parse_vcard(card))]);
        c
    }

    #[test]
    fn vcard_lookup() {
        let c =
            contacts_from("BEGIN:VCARD\nFN:Sam Lee\nTEL;TYPE=CELL:+1 (555) 123-4567\nEND:VCARD");
        assert_eq!(c.name_for("5551234567").as_deref(), Some("Sam Lee"));
        assert_eq!(c.name_for("+15551234567").as_deref(), Some("Sam Lee"));
        assert_eq!(c.name_for("999"), None);
    }

    #[test]
    fn android_vcards_decode_quoted_printable_folding_and_fallbacks() {
        // What Android's VCardComposer writes for a non-ASCII name, with a soft line break.
        let card = "BEGIN:VCARD\r\nVERSION:2.1\r\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0;=E4=B8=89;;;\r\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0=E4=B8=\r\n=89\r\nTEL;CELL:+86 10 1234 5678\r\nTEL;HOME:010-8765-4321\r\nEND:VCARD\r\n";
        let c = parse_vcard(card).unwrap();
        assert_eq!(c.name, "张三");
        assert_eq!(c.numbers, ["861012345678", "01087654321"]);

        // Latin-1 charset, folded TEL line, item group, escapes, vCard 4 tel: URI.
        let card = "BEGIN:VCARD\nVERSION:3.0\nFN;CHARSET=ISO-8859-1;QUOTED-PRINTABLE:Ren=E9e\nitem1.TEL;TYPE=CELL:+1 555\n 123 4567\nTEL;VALUE=uri:tel:+44-20-7946-0000\nEND:VCARD";
        let c = parse_vcard(card).unwrap();
        assert_eq!(c.name, "Renée");
        assert_eq!(c.numbers, ["15551234567", "442079460000"]);
        let c = parse_vcard("BEGIN:VCARD\nFN:Lee\\, Sam\nTEL:1\nEND:VCARD").unwrap();
        assert_eq!(c.name, "Lee, Sam");

        // No FN: the structured name stands in.
        let c = parse_vcard("BEGIN:VCARD\nN:Doe;Jane;;Dr.;\nTEL:555\nEND:VCARD").unwrap();
        assert_eq!(c.name, "Dr. Jane Doe");
        // No name or no number: nothing to label with.
        assert!(parse_vcard("BEGIN:VCARD\nTEL:555\nEND:VCARD").is_none());
        assert!(parse_vcard("BEGIN:VCARD\nFN:Nobody\nEND:VCARD").is_none());
        // Broken escapes and quoted-printable don't panic.
        let _ = parse_vcard("FN;QUOTED-PRINTABLE:=ZZ=E2=\nTEL:1=\\");
        assert!(parse_vcard("FN:\\\nTEL:=").is_none());
    }

    #[test]
    fn uid_sync_fetches_changes_and_forgets_deleted_contacts() {
        let mut data = DeviceData::default();
        let uids = |pairs: &[(&str, i64)]| {
            let mut b = json!({"uids": pairs.iter().map(|p| p.0).collect::<Vec<_>>()});
            for (u, t) in pairs {
                b[*u] = json!(t);
            }
            Packet::new(RESPONSE_UIDS, b)
        };
        let cards = |pairs: &[(&str, &str, &str)]| {
            let mut b = json!({"uids": pairs.iter().map(|p| p.0).collect::<Vec<_>>()});
            for (u, name, tel) in pairs {
                b[*u] = json!(format!("BEGIN:VCARD\nFN:{name}\nTEL:{tel}\nEND:VCARD"));
            }
            Packet::new(RESPONSE_VCARDS, b)
        };
        let out = super::super::handle(&mut data, &uids(&[("1", 10), ("2", 20)]));
        assert_eq!(out.replies[0].body["uids"], json!(["1", "2"]));
        super::super::handle(
            &mut data,
            &cards(&[("1", "Ann", "111"), ("2", "Bob", "222")]),
        );
        assert_eq!(data.contacts.name_for("222").as_deref(), Some("Bob"));

        // Unchanged: nothing asked. Bob changed, Ann deleted, Cy new.
        let out = super::super::handle(&mut data, &uids(&[("1", 10), ("2", 20)]));
        assert!(out.replies.is_empty());
        let out = super::super::handle(&mut data, &uids(&[("2", 21), ("3", 30)]));
        assert_eq!(out.replies[0].body["uids"], json!(["2", "3"]));
        assert_eq!(data.contacts.name_for("111"), None);
        super::super::handle(
            &mut data,
            &cards(&[("2", "Robert", "222"), ("3", "Cy", "333")]),
        );
        assert_eq!(data.contacts.name_for("222").as_deref(), Some("Robert"));
        let out = super::super::handle(&mut data, &uids(&[("2", 21), ("3", 30)]));
        assert!(out.replies.is_empty());

        // Hostile input: wrong types and oversized uids are ignored without panicking.
        let bad = Packet::new(
            RESPONSE_UIDS,
            json!({"uids": [1, null, "x".repeat(1000), "2"], "2": "21"}),
        );
        let out = super::super::handle(&mut data, &bad);
        assert!(out.replies.is_empty());
        assert_eq!(data.contacts.name_for("333"), None);
        super::super::handle(
            &mut data,
            &Packet::new(RESPONSE_VCARDS, json!({"uids": "2", "2": 5})),
        );
        super::super::handle(&mut data, &Packet::new(RESPONSE_UIDS, json!({"uids": {}})));
        assert_eq!(data.contacts.name_for("222").as_deref(), Some("Robert"));
    }

    #[test]
    fn caches_from_before_uids_keep_names_until_cards_arrive() {
        let mut c: Contacts =
            serde_json::from_value(json!({"by_number": {"555": "Old"}})).unwrap_or_default();
        assert_eq!(c.sync_uids(&[("1".into(), 5)]), ["1"]);
        assert_eq!(c.name_for("555").as_deref(), Some("Old"));
        c.add_cards([("1".to_string(), parse_vcard("FN:New\nTEL:777"))]);
        assert_eq!(c.name_for("555"), None);
        assert_eq!(c.name_for("777").as_deref(), Some("New"));
    }
}
