//! Call events. kdeconnect-android:src/org/kde/kdeconnect/Plugins/TelephonyPlugin
//! This only reports calls; audio and answering go over Bluetooth (the tether crate's calls.rs).
//!
//! The events also feed a short call history for the window's Calls page. Android sends "ringing"
//! for an incoming call, "talking" once a call is off the hook (answered, or placed from the phone),
//! the last event again with `isCancel` when the line goes idle, and then "missedCall" if the last
//! event was "ringing" (TelephonyPlugin.kt `callBroadcastReceived`). It can't tell a declined call
//! from a missed one, so neither can we.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{DeviceData, Outcome, Update};
use crate::Packet;

pub const TELEPHONY: &str = "kdeconnect.telephony";
pub const REQUEST_MUTE: &str = "kdeconnect.telephony.request_mute";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    Ringing,
    Talking,
    Missed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Call {
    pub state: CallState,
    pub number: Option<String>,
    pub name: Option<String>,
}

/// Calls kept per phone: weeks of ordinary use, small enough to cache with the texts.
pub const MAX_LOG: usize = 200;
/// Two reports of one call (the phone's and Bluetooth's, or a cancel and its "missedCall") start
/// within this of each other.
const SAME_CALL_MS: i64 = 120_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallKind {
    Incoming,
    Outgoing,
    Missed,
    /// Turned down from this computer (Bluetooth knows; the phone reports it as missed).
    Declined,
}

impl CallKind {
    /// Which report wins when two describe one call: answered beats declined beats missed.
    fn weight(self) -> u8 {
        match self {
            CallKind::Missed => 0,
            CallKind::Declined => 1,
            CallKind::Incoming | CallKind::Outgoing => 2,
        }
    }
}

/// Who reported a call: the phone (KDE Connect), this computer (Bluetooth), or both of them.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    #[default]
    Phone,
    Computer,
    Both,
}

/// One finished call in the history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CallRecord {
    pub kind: CallKind,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Unix milliseconds when it started ringing or was placed.
    pub at: i64,
    /// Seconds on the call; 0 when nobody answered.
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub via: Via,
}

/// The call the phone is reporting right now, until its line goes idle.
#[derive(Debug, Clone)]
pub struct OpenCall {
    number: Option<String>,
    name: Option<String>,
    at: i64,
    incoming: bool,
    answered: Option<i64>,
    /// Stopped ringing unanswered; Android follows with "missedCall", which records it.
    rang_out: bool,
}

impl OpenCall {
    fn finish(self, now: i64) -> CallRecord {
        let (kind, duration) = match self.answered {
            Some(t) if self.incoming => (CallKind::Incoming, now - t),
            Some(t) => (CallKind::Outgoing, now - t),
            None => (CallKind::Missed, 0),
        };
        CallRecord {
            kind,
            number: self.number,
            name: self.name,
            at: self.at,
            duration: u64::try_from(duration / 1000).unwrap_or(0),
            via: Via::Phone,
        }
    }
}

fn same_number(a: &str, b: &str) -> bool {
    let (a, b) = (super::contacts::normalize(a), super::contacts::normalize(b));
    let (ta, tb) = (super::contacts::tail(&a), super::contacts::tail(&b));
    a == b || (ta.len() >= 7 && ta == tb)
}

/// Two reports of one call: one from the phone and one from this computer, close in time. Two
/// reports from the same side are two calls, however close (someone calling again at once).
fn same_call(a: &CallRecord, b: &CallRecord) -> bool {
    a.via != b.via
        && a.via != Via::Both
        && b.via != Via::Both
        && (a.at - b.at).abs() <= SAME_CALL_MS
        && match (&a.number, &b.number) {
            (Some(x), Some(y)) => same_number(x, y),
            // Android leaves the number out of calls placed on the phone without the call log
            // permission; Bluetooth knows it. Only the same direction can be the same call.
            _ => a.kind == b.kind && a.kind == CallKind::Outgoing,
        }
}

/// Adds a finished call to the history, newest first, merging it into a report of the same call.
pub fn log_call(log: &mut Vec<CallRecord>, rec: CallRecord) {
    if let Some(old) = log.iter_mut().find(|o| same_call(o, &rec)) {
        old.at = old.at.min(rec.at);
        old.duration = old.duration.max(rec.duration);
        // An answered call isn't missed, whichever report said so first.
        if rec.kind.weight() > old.kind.weight() {
            old.kind = rec.kind;
        }
        if old.number.is_none() {
            old.number = rec.number;
        }
        if old.name.is_none() {
            old.name = rec.name;
        }
        old.via = Via::Both;
    } else {
        log.push(rec);
    }
    log.sort_by_key(|r| std::cmp::Reverse(r.at));
    log.truncate(MAX_LOG);
}

/// Follows the phone's events for one call and returns it once it is over.
fn track(
    data: &mut DeviceData,
    state: &CallState,
    cancel: bool,
    number: &Option<String>,
    name: &Option<String>,
    now: i64,
) -> Option<CallRecord> {
    let missed = |o: OpenCall| CallRecord {
        kind: CallKind::Missed,
        duration: 0,
        ..o.finish(now)
    };
    if cancel {
        return match data.call_open.take() {
            // Unanswered: "missedCall" comes next and records it, so it isn't counted twice.
            Some(o) if o.answered.is_none() => {
                data.call_open = Some(OpenCall {
                    rang_out: true,
                    ..o
                });
                None
            }
            o => o.map(|o| o.finish(now)),
        };
    }
    // A call that rang out and never got its "missedCall" (an older phone app) is still missed.
    let flushed = if !matches!(state, CallState::Missed)
        && data.call_open.as_ref().is_some_and(|o| o.rang_out)
    {
        data.call_open.take().map(missed)
    } else {
        None
    };
    let open = |incoming, answered| OpenCall {
        number: number.clone(),
        name: name.clone(),
        at: now,
        incoming,
        answered,
        rang_out: false,
    };
    match state {
        CallState::Ringing => {
            let same = data.call_open.as_ref().is_some_and(|o| {
                o.number
                    .as_deref()
                    .zip(number.as_deref())
                    .is_none_or(|(a, b)| same_number(a, b))
            });
            if same {
                return flushed;
            }
            // A new call rang before the last one's idle event: that one is over.
            let done = data.call_open.take().map(|o| o.finish(now));
            data.call_open = Some(open(true, None));
            flushed.or(done)
        }
        CallState::Talking => {
            match &mut data.call_open {
                Some(o) => {
                    o.answered.get_or_insert(now);
                    if o.number.is_none() {
                        o.number.clone_from(number);
                    }
                }
                None => data.call_open = Some(open(false, Some(now))),
            }
            flushed
        }
        CallState::Missed => Some(match data.call_open.take() {
            Some(o) => missed(o),
            None => CallRecord {
                kind: CallKind::Missed,
                number: number.clone(),
                name: name.clone(),
                at: now,
                duration: 0,
                via: Via::Phone,
            },
        }),
    }
}

pub(super) fn handle(data: &mut DeviceData, p: &Packet, out: &mut Outcome) {
    handle_at(data, p, out, crate::packet::now_millis());
}

fn handle_at(data: &mut DeviceData, p: &Packet, out: &mut Outcome, now: i64) {
    let state = match p.str("event") {
        Some("ringing") => CallState::Ringing,
        Some("talking") => CallState::Talking,
        Some("missedCall") => CallState::Missed,
        _ => return, // "sms" events are legacy; texts arrive via the SMS plugin
    };
    let cancel = p.bool("isCancel") == Some(true);
    let number = p
        .str("phoneNumber")
        .filter(|n| !n.trim().is_empty())
        .map(String::from);
    // Without the contacts permission Android puts the number in `contactName`
    // (TelephonyPlugin.kt), so that is no name; our own contacts may know one.
    let name = p
        .str("contactName")
        .filter(|n| !n.trim().is_empty() && Some(*n) != number.as_deref())
        .map(String::from)
        .or_else(|| number.as_deref().and_then(|n| data.contacts.name_for(n)));
    if let Some(rec) = track(data, &state, cancel, &number, &name, now) {
        log_call(&mut data.call_log, rec);
        out.updates.push(Update::CallLog {
            calls: data.call_log.clone(),
        });
    }
    if cancel {
        data.call = None;
        out.updates.push(Update::CallEnded);
        return;
    }
    let call = Call {
        state,
        number,
        name,
    };
    data.call = (call.state != CallState::Missed).then(|| call.clone());
    out.updates.push(Update::Call(call));
}

pub fn mute_ringer() -> Packet {
    Packet::new(REQUEST_MUTE, json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_in_contact_name_is_not_a_name() {
        let mut data = DeviceData::default();
        let p = Packet::new(
            TELEPHONY,
            json!({"event": "ringing", "phoneNumber": "+1555", "contactName": "+1555"}),
        );
        let mut out = Outcome::default();
        handle(&mut data, &p, &mut out);
        let call = data.call.clone().map(|c| (c.number, c.name));
        assert_eq!(call, Some((Some("+1555".into()), None)));
        let p = Packet::new(
            TELEPHONY,
            json!({"event": "ringing", "phoneNumber": "+1555", "contactName": "Ann"}),
        );
        handle(&mut data, &p, &mut out);
        assert_eq!(data.call.and_then(|c| c.name).as_deref(), Some("Ann"));
        // isCancel arrives as the string "true".
        let mut data = DeviceData::default();
        let p = Packet::new(TELEPHONY, json!({"event": "talking", "isCancel": "true"}));
        handle(&mut data, &p, &mut out);
        assert!(data.call.is_none());
        assert!(matches!(out.updates.last(), Some(Update::CallEnded)));
    }

    fn event(data: &mut DeviceData, body: serde_json::Value, now: i64) {
        handle_at(
            data,
            &Packet::new(TELEPHONY, body),
            &mut Outcome::default(),
            now,
        );
    }

    fn kinds(data: &DeviceData) -> Vec<(CallKind, Option<&str>, i64, u64)> {
        data.call_log
            .iter()
            .map(|c| (c.kind, c.number.as_deref(), c.at, c.duration))
            .collect()
    }

    #[test]
    fn history_follows_the_phone_events() {
        let mut data = DeviceData::default();
        // Answered: ringing, talking, then the cancel of "talking" when the line goes idle.
        event(
            &mut data,
            json!({"event": "ringing", "phoneNumber": "+15550001"}),
            1_000,
        );
        event(
            &mut data,
            json!({"event": "talking", "phoneNumber": "+15550001"}),
            6_000,
        );
        event(
            &mut data,
            json!({"event": "talking", "phoneNumber": "+15550001", "isCancel": "true"}),
            96_000,
        );
        assert_eq!(
            kinds(&data),
            vec![(CallKind::Incoming, Some("+15550001"), 1_000, 90)]
        );
        // Missed: the cancel of "ringing", then "missedCall"; one entry, not two.
        event(
            &mut data,
            json!({"event": "ringing", "phoneNumber": "5550002"}),
            200_000,
        );
        event(
            &mut data,
            json!({"event": "ringing", "phoneNumber": "5550002", "isCancel": true}),
            220_000,
        );
        event(
            &mut data,
            json!({"event": "missedCall", "phoneNumber": "5550002"}),
            220_100,
        );
        // Placed on the phone without the call log permission: "talking" with no number.
        event(&mut data, json!({"event": "talking"}), 300_000);
        event(
            &mut data,
            json!({"event": "talking", "isCancel": "true"}),
            330_000,
        );
        assert_eq!(
            kinds(&data),
            vec![
                (CallKind::Outgoing, None, 300_000, 30),
                (CallKind::Missed, Some("5550002"), 200_000, 0),
                (CallKind::Incoming, Some("+15550001"), 1_000, 90),
            ]
        );
        let mut out = Outcome::default();
        handle_at(
            &mut data,
            &Packet::new(
                TELEPHONY,
                json!({"event": "missedCall", "phoneNumber": "5550009"}),
            ),
            &mut out,
            900_000,
        );
        assert!(out
            .updates
            .iter()
            .any(|u| matches!(u, Update::CallLog { calls } if calls.len() == 4)));
    }

    #[test]
    fn two_reports_of_one_call_merge() {
        let mut log = vec![];
        let rec = |kind, number: Option<&str>, at, duration, via| CallRecord {
            kind,
            number: number.map(String::from),
            name: None,
            at,
            duration,
            via,
        };
        // The phone reports it missed; Bluetooth knows it was turned down here.
        log_call(
            &mut log,
            rec(
                CallKind::Missed,
                Some("+1 555 000 0003"),
                10_000,
                0,
                Via::Phone,
            ),
        );
        log_call(
            &mut log,
            rec(
                CallKind::Declined,
                Some("5550000003"),
                11_000,
                0,
                Via::Computer,
            ),
        );
        assert_eq!(log.len(), 1);
        assert_eq!((log[0].kind, log[0].via), (CallKind::Declined, Via::Both));
        // A call back at once from the same number is a call of its own.
        log_call(
            &mut log,
            rec(
                CallKind::Incoming,
                Some("5550000003"),
                40_000,
                20,
                Via::Computer,
            ),
        );
        assert_eq!(log.len(), 2);
        // The phone's outgoing call without a number and Bluetooth's with one are the same call.
        log_call(
            &mut log,
            rec(CallKind::Outgoing, None, 500_000, 40, Via::Phone),
        );
        log_call(
            &mut log,
            rec(
                CallKind::Outgoing,
                Some("5550004"),
                499_000,
                38,
                Via::Computer,
            ),
        );
        assert_eq!(log.len(), 3);
        assert_eq!(
            (log[0].number.as_deref(), log[0].at, log[0].duration),
            (Some("5550004"), 499_000, 40)
        );
        // The list stays bounded, newest first.
        for i in 0..(MAX_LOG as i64 + 10) {
            log_call(
                &mut log,
                rec(
                    CallKind::Missed,
                    Some("5551234"),
                    1_000_000 + i * 1_000,
                    0,
                    Via::Phone,
                ),
            );
        }
        assert_eq!(log.len(), MAX_LOG);
        assert!(log.windows(2).all(|w| w[0].at >= w[1].at));
    }

    #[test]
    fn missed_without_its_missed_event_still_counts() {
        let mut data = DeviceData::default();
        event(
            &mut data,
            json!({"event": "ringing", "phoneNumber": "5550005"}),
            1_000,
        );
        event(
            &mut data,
            json!({"event": "ringing", "phoneNumber": "5550005", "isCancel": "true"}),
            9_000,
        );
        assert!(data.call_log.is_empty());
        // The same number rings again at once: the first call is missed, the second is new.
        event(
            &mut data,
            json!({"event": "ringing", "phoneNumber": "5550005"}),
            20_000,
        );
        event(
            &mut data,
            json!({"event": "talking", "phoneNumber": "5550005"}),
            25_000,
        );
        event(
            &mut data,
            json!({"event": "talking", "isCancel": "true"}),
            85_000,
        );
        assert_eq!(
            kinds(&data),
            vec![
                (CallKind::Incoming, Some("5550005"), 20_000, 60),
                (CallKind::Missed, Some("5550005"), 1_000, 0),
            ]
        );
    }
}
