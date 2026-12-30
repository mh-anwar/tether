//! Phone calls through this computer: answer, decline, hang up and dial, with the call's sound on the
//! computer's speakers and microphone. KDE Connect only reports calls, so this goes over Bluetooth
//! hands-free (HFP) with the computer as the headset, the way Phone Link does it.
//!
//! PipeWire 1.4+ speaks HFP itself and publishes each connected phone on the session bus as
//! `org.pipewire.Telephony` (pipewire spa/plugins/bluez5/telephony.c): an ObjectManager at
//! `/org/pipewire/Telephony` lists audio gateways (`.../agN`, AudioGateway1 + AudioGatewayTransport1),
//! and each gateway is an ObjectManager for its calls (`.../agN/callM`, Call1). BlueZ on the system
//! bus says whether the phone is paired at all, so the window can explain what is missing.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use tether_core::{
    packet::now_millis,
    plugins::telephony::{CallKind, CallRecord, Via},
    PairState, Service,
};
use tokio::sync::Notify;
use tracing::{debug, info};
use zbus::{Connection, OwnedObjectPath};

use crate::bus::{self, flag, text, Props, Signals};

const TELEPHONY: &str = "org.pipewire.Telephony";
const ROOT: &str = "/org/pipewire/Telephony";
const AG: &str = "org.pipewire.Telephony.AudioGateway1";
const AG_TRANSPORT: &str = "org.pipewire.Telephony.AudioGatewayTransport1";
const CALL: &str = "org.pipewire.Telephony.Call1";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";
/// Handsfree Audio Gateway: the phone's side of HFP, listed in a phone's BlueZ UUIDs.
const HFP_AG_UUID: &str = "0000111f-0000-1000-8000-00805f9b34fb";
/// PipeWire refuses longer dial strings (validate_phone_number in spa/plugins/bluez5/telephony.c).
const MAX_NUMBER: usize = 80;
/// Keypad presses arrive one or a few at a time; a pasted PIN or extension is the longest real use.
const MAX_TONES: usize = 32;
/// How long a ringing call KDE Connect reported may take to show up over Bluetooth as well.
const RINGS_HERE_WITHIN: Duration = Duration::from_secs(2);

type Objects = HashMap<OwnedObjectPath, HashMap<String, Props>>;

/// What the window shows. `blocker` is None when calls work; otherwise a code the window turns into
/// setup steps: "service" (no PipeWire telephony), "bluetooth" (no Bluetooth service or adapter),
/// "adapter_off", "pair" (phone not paired over Bluetooth), "connect" (paired, not connected for calls).
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub blocker: Option<&'static str>,
    /// The phone's Bluetooth name, once one is known.
    pub phone: Option<String>,
    /// True while the call's sound runs through this computer (the HFP audio link is up).
    pub audio_here: bool,
    /// Whether this computer can mute its microphone (wpctl or pactl found); the window hides Mute
    /// otherwise.
    pub can_mute: bool,
    /// True while a call is live and this computer's microphone is muted, by Tether or the desktop.
    pub muted: bool,
    pub calls: Vec<Call>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Call {
    /// The call's D-Bus path; the window hands it back to answer or hang up this call.
    pub id: String,
    pub number: String,
    pub name: Option<String>,
    /// incoming, waiting, dialing, alerting, active or held (PipeWire's call states).
    pub state: String,
    pub incoming: bool,
    /// Unix milliseconds when the call was answered, for the window's timer.
    pub since: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
struct Gateway {
    path: OwnedObjectPath,
    address: String,
    transport: String,
    calls: Vec<RawCall>,
}

#[derive(Debug, Clone, PartialEq)]
struct RawCall {
    path: String,
    number: String,
    name: String,
    state: String,
}

#[derive(Debug, Clone, PartialEq)]
enum Bluetooth {
    /// BlueZ isn't on the system bus, or there is no adapter.
    Missing,
    Off,
    Devices(Vec<BtDevice>),
}

#[derive(Debug, Clone, PartialEq)]
struct BtDevice {
    address: String,
    name: String,
    paired: bool,
    connected: bool,
    hfp: bool,
}

/// Same-name matching between the KDE Connect name and the Bluetooth name: Samsung and most phones
/// use the device name for both, but spacing and case can differ.
fn same_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let (a, b) = (norm(a), norm(b));
    !a.is_empty() && a == b
}

/// Picks the phone among paired Bluetooth devices: one named like a KDE Connect phone first, then
/// any phone offering HFP, connected ones before the rest.
fn pick_phone<'a>(devices: &'a [BtDevice], names: &[String]) -> Option<&'a BtDevice> {
    let phones: Vec<_> = devices.iter().filter(|d| d.paired && d.hfp).collect();
    phones
        .iter()
        .find(|d| names.iter().any(|n| same_name(n, &d.name)))
        .or_else(|| phones.iter().find(|d| d.connected))
        .or_else(|| phones.first())
        .copied()
}

/// What's in the way, the phone's name and which gateway to use. A gateway means HFP is up, which
/// beats anything BlueZ says.
fn summarize<'a>(
    gateways: Option<&'a [Gateway]>,
    bt: &Bluetooth,
    names: &[String],
) -> (Option<&'static str>, Option<String>, Option<&'a Gateway>) {
    let devices = match bt {
        Bluetooth::Devices(d) => d.as_slice(),
        _ => &[],
    };
    let phone = pick_phone(devices, names);
    if let Some(gws) = gateways.filter(|g| !g.is_empty()) {
        let gw = phone
            .and_then(|p| {
                gws.iter()
                    .find(|g| g.address.eq_ignore_ascii_case(&p.address))
            })
            .or_else(|| {
                // A gateway BlueZ didn't list (or BlueZ unreadable): match it by the KDE Connect name.
                gws.iter().find(|g| {
                    devices
                        .iter()
                        .find(|d| d.address.eq_ignore_ascii_case(&g.address))
                        .is_some_and(|d| names.iter().any(|n| same_name(n, &d.name)))
                })
            })
            .unwrap_or(&gws[0]);
        let name = devices
            .iter()
            .find(|d| d.address.eq_ignore_ascii_case(&gw.address))
            .map(|d| d.name.clone());
        return (None, name, Some(gw));
    }
    let blocker = if gateways.is_none() {
        "service"
    } else {
        match bt {
            Bluetooth::Missing => "bluetooth",
            Bluetooth::Off => "adapter_off",
            Bluetooth::Devices(_) if phone.is_none() => "pair",
            Bluetooth::Devices(_) => "connect",
        }
    };
    (Some(blocker), phone.map(|p| p.name.clone()), None)
}

/// Every phone's calls, the chosen phone's first. PipeWire lists each phone connected for calls as its
/// own gateway (agN, telephony.c), and a call ringing on a second phone must still show and be
/// answerable: its actions go to its own gateway (`ag_of`).
fn all_calls(gateways: &[Gateway], chosen: Option<&Gateway>) -> Vec<RawCall> {
    let first = chosen.map(|g| &g.path);
    chosen
        .into_iter()
        .chain(gateways.iter().filter(|g| Some(&g.path) != first))
        .flat_map(|g| g.calls.iter().cloned())
        .collect()
}

/// The call people mean when they say "the call": the one being talked on, else the first.
fn current_call(calls: &[RawCall]) -> Option<&RawCall> {
    let live = || calls.iter().filter(|c| c.state != "disconnected");
    live()
        .find(|c| c.state == "active")
        .or_else(|| live().next())
}

/// Whether the current call's sound runs through this computer. With calls on two phones, one
/// phone's sound being here says nothing about the other's.
fn sound_here(gateways: &[Gateway], calls: &[RawCall]) -> bool {
    let on = |g: &Gateway| g.transport == "active";
    match current_call(calls).and_then(|c| ag_of(&c.path).ok()) {
        Some(ag) => gateways.iter().any(|g| g.path == ag && on(g)),
        None => gateways.iter().any(on),
    }
}

/// Whether two ways of writing a number (with and without the country code) are one caller.
fn same_number(a: &str, b: &str) -> bool {
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    let (a, b) = (digits(a), digits(b));
    a == b || (a.len().min(b.len()) >= 7 && (a.ends_with(&b) || b.ends_with(&a)))
}

/// The gateway a call belongs to: PipeWire puts calls at `<gateway>/callN` (telephony.c).
fn ag_of(call: &str) -> Result<OwnedObjectPath> {
    call.rsplit_once('/')
        .and_then(|(ag, _)| OwnedObjectPath::try_from(ag.to_owned()).ok())
        .ok_or_else(|| anyhow!("That call has ended"))
}

/// Remembers per call what PipeWire doesn't say: its direction and when it was answered.
#[derive(Default)]
struct Tracker {
    seen: HashMap<String, (bool, Option<i64>)>,
}

impl Tracker {
    fn calls(
        &mut self,
        raw: &[RawCall],
        lookup: &dyn Fn(&str) -> Option<String>,
        now: i64,
    ) -> Vec<Call> {
        let live: Vec<_> = raw.iter().filter(|c| c.state != "disconnected").collect();
        self.seen
            .retain(|path, _| live.iter().any(|c| &c.path == path));
        live.into_iter()
            .map(|c| {
                let entry = self.seen.entry(c.path.clone()).or_insert_with(|| {
                    // A call first seen already answered (Tether started mid-call) has an unknown
                    // direction; "outgoing" keeps the window from offering Answer.
                    (matches!(c.state.as_str(), "incoming" | "waiting"), None)
                });
                if entry.1.is_none() && matches!(c.state.as_str(), "active" | "held") {
                    entry.1 = Some(now);
                }
                let name =
                    lookup(&c.number).or_else(|| (!c.name.is_empty()).then(|| c.name.clone()));
                Call {
                    id: c.path.clone(),
                    number: c.number.clone(),
                    name,
                    state: c.state.clone(),
                    incoming: entry.0,
                    since: entry.1,
                }
            })
            .collect()
    }
}

/// Notes when each call started, so a finished one can go into the phone's call history.
#[derive(Default)]
struct History {
    live: HashMap<String, (Call, i64)>,
}

impl History {
    /// The calls that ended since the last status, as history records.
    /// A call's mark in `declined` goes with it: PipeWire gives its path to the next call.
    fn ended(
        &mut self,
        calls: &[Call],
        declined: &mut HashSet<String>,
        now: i64,
    ) -> Vec<CallRecord> {
        for c in calls {
            self.live
                .entry(c.id.clone())
                .and_modify(|e| e.0 = c.clone())
                .or_insert_with(|| (c.clone(), now));
        }
        let gone: Vec<String> = self
            .live
            .keys()
            .filter(|id| !calls.iter().any(|c| &c.id == *id))
            .cloned()
            .collect();
        gone.into_iter()
            .filter_map(|id| self.live.remove(&id))
            .map(|(c, at)| {
                let turned_down = declined.remove(&c.id);
                let kind = match (c.since, c.incoming) {
                    (Some(_), true) => CallKind::Incoming,
                    (_, false) => CallKind::Outgoing,
                    (None, true) if turned_down => CallKind::Declined,
                    (None, true) => CallKind::Missed,
                };
                CallRecord {
                    kind,
                    number: Some(c.number).filter(|n| !n.is_empty()),
                    name: c.name,
                    at,
                    duration: c
                        .since
                        .map(|s| u64::try_from((now - s) / 1000).unwrap_or(0))
                        .unwrap_or(0),
                    via: Via::Computer,
                }
            })
            .collect()
    }
}

/// Keeps the dial string to what HFP's ATD accepts, so a pasted "(555) 123-4567" works and nothing
/// else rides along into the AT command.
pub fn clean_number(input: &str) -> Result<String> {
    let mut out = String::new();
    for c in input.trim().chars() {
        match c {
            '0'..='9' | '*' | '#' => out.push(c),
            '+' if out.is_empty() => out.push(c),
            ' ' | '-' | '(' | ')' | '.' | '/' | '\u{a0}' => {}
            _ => bail!("That isn't a phone number"),
        }
    }
    if out.is_empty() || out == "+" {
        bail!("Enter a phone number");
    }
    if out.len() > MAX_NUMBER {
        bail!("That number is too long");
    }
    Ok(out)
}

/// The keys HFP can send during a call (AT+VTS takes one DTMF character each: 0-9, *, #, A-D).
pub fn clean_tones(input: &str) -> Result<String> {
    let out: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if out.is_empty() {
        bail!("Press a key to send");
    }
    if let Some(c) = out
        .chars()
        .find(|c| !matches!(c, '0'..='9' | '*' | '#' | 'A'..='D'))
    {
        bail!("{c} isn't a key on a phone keypad");
    }
    if out.len() > MAX_TONES {
        bail!("That's too many keys at once");
    }
    Ok(out)
}

type Lookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;
type Names = Box<dyn Fn() -> Vec<String> + Send + Sync>;

struct Inner {
    status: Status,
    tracker: Tracker,
    gateway: Option<OwnedObjectPath>,
    /// Tether muted the microphone for the current call, so it unmutes it once the calls end. A
    /// microphone muted before the call stays muted.
    muted_by_us: bool,
}

pub struct Watcher {
    session: Option<Connection>,
    system: Option<Connection>,
    lookup: Lookup,
    names: Names,
    mic: mic::Mic,
    popups: Mutex<popup::Popups>,
    inner: Mutex<Inner>,
    poke: Notify,
    changed: tokio::sync::watch::Sender<Status>,
    /// One refresh at a time. The watch loop and a call action (`after_action`) both re-read; run side
    /// by side, the one that read first could land last and put back a state already gone (a ringing
    /// call that was just answered pops up again, `tether call` shows the old state).
    round: tokio::sync::Mutex<()>,
    /// Exists while Tether has the microphone muted for a call, so a Tether that crashed or restarted
    /// mid-call still gives it back afterwards. In the state folder, not the runtime one: WirePlumber
    /// keeps the mute across reboots, so the marker has to as well.
    mute_marker: Option<PathBuf>,
    /// The pop-ups on screen, for the next Tether to close: their buttons only work for the one that
    /// showed them. In the runtime folder: the ids mean nothing after a new login.
    popup_marker: Option<PathBuf>,
    /// Ringing calls turned down from here, so the history says "Declined" rather than "Missed".
    declined: Mutex<HashSet<String>>,
}

static WATCHER: OnceLock<Arc<Watcher>> = OnceLock::new();

pub async fn run(svc: Service) {
    let session = bus::session().await.ok();
    let system = bus::system().await.ok();
    let (a, b, history_svc) = (svc.clone(), svc.clone(), svc);
    let lookup: Lookup = Box::new(move |number| {
        a.devices()
            .iter()
            .filter(|d| matches!(d.pair, PairState::Paired))
            .find_map(|d| a.contact_name(&d.id, number))
    });
    let names: Names = Box::new(move || {
        b.devices()
            .into_iter()
            .filter(|d| matches!(d.pair, PairState::Paired))
            .map(|d| d.name)
            .collect()
    });
    let w = Arc::new(Watcher::new(
        session,
        system,
        lookup,
        names,
        mic::Mic::detect(),
        mute_marker(),
        crate::socket_path()
            .parent()
            .map(|d| d.join("call-popups.json")),
    ));
    let _ = WATCHER.set(w.clone());
    let mut changes = w.subscribe();
    let hw = w.clone();
    tokio::spawn(async move {
        let mut history = History::default();
        while changes.changed().await.is_ok() {
            let status = changes.borrow_and_update().clone();
            let ended = match hw.declined.lock() {
                Ok(mut declined) => history.ended(&status.calls, &mut declined, now_millis()),
                Err(_) => vec![],
            };
            for rec in ended {
                history_svc.record_call(rec);
            }
            let mut v = serde_json::to_value(&status).unwrap_or(Value::Null);
            v["event"] = json!("calls");
            crate::api::ui_event(v);
        }
    });
    w.watch().await;
}

fn mute_marker() -> Option<PathBuf> {
    dirs::state_dir()
        .or_else(dirs::data_dir)
        .map(|d| d.join("tether").join("mic-muted-for-call"))
}

fn watcher() -> Result<&'static Arc<Watcher>> {
    WATCHER.get().context("Calls aren't ready yet")
}

/// True when calls can be made through this computer.
pub fn ready() -> bool {
    WATCHER.get().is_some_and(|w| w.status().blocker.is_none())
}

/// Whether the ringing call KDE Connect just reported rings over Bluetooth too, where it gets a
/// pop-up with Answer and Decline from here. Asked per call: with two phones, only one of them may
/// be connected for calls. The two reports race, so this waits a moment for the other one.
pub async fn rings_here(number: Option<&str>) -> bool {
    match WATCHER.get() {
        Some(w) => w.rings_here(number).await,
        None => false,
    }
}

/// The calls as the tray shows them; None until the watcher runs.
pub fn current() -> Option<Status> {
    WATCHER.get().map(|w| w.status())
}

pub fn is_ringing(c: &Call) -> bool {
    popup::ringing(c)
}

pub fn status() -> Value {
    WATCHER
        .get()
        .map(|w| serde_json::to_value(w.status()).unwrap_or(Value::Null))
        .unwrap_or_else(|| {
            json!(Status {
                blocker: Some("service"),
                ..Default::default()
            })
        })
}

pub async fn answer(id: Option<&str>) -> Result<()> {
    watcher()?.answer(id).await
}

pub async fn hangup(id: Option<&str>) -> Result<()> {
    watcher()?.hangup(id).await
}

pub async fn dial(number: &str) -> Result<()> {
    watcher()?.dial(number).await
}

pub async fn audio_here() -> Result<()> {
    watcher()?.audio_here().await
}

pub async fn mute(muted: bool) -> Result<()> {
    watcher()?.mute(muted).await
}

pub async fn swap(id: Option<&str>) -> Result<()> {
    watcher()?.swap(id).await
}

pub async fn tones(tones: &str) -> Result<()> {
    watcher()?.tones(tones).await
}

impl Watcher {
    fn new(
        session: Option<Connection>,
        system: Option<Connection>,
        lookup: Lookup,
        names: Names,
        mic: mic::Mic,
        mute_marker: Option<PathBuf>,
        popup_marker: Option<PathBuf>,
    ) -> Self {
        let muted_by_us = mute_marker.as_ref().is_some_and(|m| m.exists());
        if muted_by_us {
            info!("calls: the microphone was muted for a call before a restart; it's given back once calls end");
        }
        Self {
            session,
            system,
            lookup,
            names,
            mic,
            popups: Mutex::default(),
            inner: Mutex::new(Inner {
                status: Status {
                    blocker: Some("service"),
                    ..Default::default()
                },
                tracker: Tracker::default(),
                gateway: None,
                muted_by_us,
            }),
            poke: Notify::new(),
            changed: tokio::sync::watch::channel(Status::default()).0,
            round: tokio::sync::Mutex::new(()),
            mute_marker,
            popup_marker,
            declined: Mutex::default(),
        }
    }

    fn subscribe(&self) -> tokio::sync::watch::Receiver<Status> {
        self.changed.subscribe()
    }

    pub fn status(&self) -> Status {
        self.inner
            .lock()
            .map(|i| i.status.clone())
            .unwrap_or_default()
    }

    async fn rings_here(&self, number: Option<&str>) -> bool {
        if self.status().blocker.is_some() {
            return false;
        }
        let want = number.map(str::to_owned);
        let mut calls = self.subscribe();
        let rings = calls.wait_for(move |s| {
            s.calls.iter().any(|c| {
                popup::ringing(c)
                    && match want.as_deref() {
                        Some(n) if !c.number.is_empty() => same_number(n, &c.number),
                        _ => true,
                    }
            })
        });
        let found = tokio::time::timeout(RINGS_HERE_WITHIN, rings).await;
        matches!(found, Ok(Ok(_)))
    }

    /// Re-reads everything on any signal from PipeWire's telephony service or BlueZ, and when
    /// either appears or goes (PipeWire restarts, Bluetooth turned on). A minute's tick is the
    /// fallback: a full re-read can't drift the way applying single signals can.
    async fn watch(&self) {
        self.close_old_popups().await;
        let rules = |name| [bus::from_sender(name), bus::owner_changes(name)];
        let follow = |rules: [_; 2]| rules.into_iter().flatten().collect();
        let mut tel = Signals::watch(self.session.as_ref(), follow(rules(TELEPHONY))).await;
        let mut bt = Signals::watch(self.system.as_ref(), follow(rules(BLUEZ))).await;
        let clicked = bus::from_sender(bus::NOTIFICATIONS).into_iter().collect();
        let mut clicks = Signals::watch(self.session.as_ref(), clicked).await;
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut reread = true;
        loop {
            if reread {
                tel.drain();
                bt.drain();
                self.refresh().await;
            }
            reread = tokio::select! {
                _ = tel.next() => true,
                _ = bt.next() => true,
                m = clicks.next() => self.clicked(m).await,
                _ = tick.tick() => true,
                _ = self.poke.notified() => true,
            };
        }
    }

    /// Ringing pop-ups from before a restart: this Tether never gets their clicks, and it shows one
    /// of its own for a call that still rings.
    async fn close_old_popups(&self) {
        let (Some(conn), Some(path)) = (&self.session, &self.popup_marker) else {
            return;
        };
        let ids = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<u32>>(&b).ok());
        for id in ids.into_iter().flatten() {
            bus::close_notification(conn, id).await;
        }
        self.note_popups();
    }

    fn note_popups(&self) {
        let Some(path) = &self.popup_marker else {
            return;
        };
        let ids = self
            .popups
            .lock()
            .map(|p| p.on_screen())
            .unwrap_or_default();
        let done = if ids.is_empty() {
            remove_if_there(path).map_err(Into::into)
        } else {
            crate::config::write_atomic(path, json!(ids).to_string().as_bytes())
        };
        if let Err(e) = done {
            tracing::warn!("calls: couldn't note the pop-ups on screen: {e}");
        }
    }

    /// A button on a call pop-up. The server tells every client about every click, so only ids of
    /// our own pop-ups count. True when it was one of those.
    async fn clicked(&self, m: zbus::Message) -> bool {
        if m.header().member().map(|m| m.as_str()) != Some("ActionInvoked") {
            return false;
        }
        let Ok((id, action)) = m.body().deserialize::<(u32, String)>() else {
            return false;
        };
        let Some(call) = self.popups.lock().ok().and_then(|p| p.call_for(id)) else {
            return false;
        };
        let done = match action.as_str() {
            "answer" => self.answer(Some(&call)).await,
            "decline" => self.hangup(Some(&call)).await,
            "text" => {
                let number = self.find(Some(&call), |_| true).map(|c| c.number);
                let done = self.hangup(Some(&call)).await;
                if let Ok(number) = number {
                    crate::tray::open_window_with(json!({"event": "compose", "number": number}))
                        .await;
                }
                done
            }
            "default" => {
                crate::tray::open_window().await;
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(e) = done {
            tracing::warn!("calls: {action} from the pop-up failed: {e}");
        }
        true
    }

    async fn update_popups(&self, calls: &[Call]) {
        let Some(conn) = &self.session else { return };
        let Ok((show, close)) = self.popups.lock().map(|mut p| p.diff(calls)) else {
            return;
        };
        if show.is_empty() && close.is_empty() {
            return;
        }
        for id in close {
            bus::close_notification(conn, id).await;
        }
        for c in show {
            if let Some(n) = popup::show(conn, &c).await {
                if !self.popups.lock().is_ok_and(|mut p| p.shown(&c.id, n)) {
                    bus::close_notification(conn, n).await;
                }
            }
        }
        self.note_popups();
    }

    async fn refresh(&self) {
        let _round = self.round.lock().await;
        let gateways = match &self.session {
            Some(c) => match read_gateways(c).await {
                Ok(g) => g,
                // A slow or failed read isn't "no calls": acting on it would close the ringing
                // pop-up and give back a muted microphone mid-call. Keep what's shown; the next
                // signal or tick reads again.
                Err(e) => {
                    debug!("calls: couldn't read the calls, keeping the last state: {e}");
                    return;
                }
            },
            None => None,
        };
        let bt = match &self.system {
            Some(c) => read_bluetooth(c).await,
            None => Bluetooth::Missing,
        };
        let names = (self.names)();
        let (blocker, phone, gw) = summarize(gateways.as_deref(), &bt, &names);
        let raw = all_calls(gateways.as_deref().unwrap_or(&[]), gw);
        let live = raw.iter().any(|c| c.state != "disconnected");
        let muted = self.settle_mic(live).await;
        let now = now_millis();
        let changed = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            let calls = inner.tracker.calls(&raw, &*self.lookup, now);
            let status = Status {
                blocker,
                phone,
                audio_here: sound_here(gateways.as_deref().unwrap_or(&[]), &raw),
                can_mute: self.mic.available(),
                muted,
                calls,
            };
            inner.gateway = gw.map(|g| g.path.clone());
            if status == inner.status {
                return;
            }
            if status.blocker != inner.status.blocker {
                info!("calls: {}", status.blocker.unwrap_or("ready"));
            }
            inner.status = status.clone();
            status
        };
        // Pop-ups first, so a click can't arrive before its id is known.
        self.update_popups(&changed.calls).await;
        self.changed.send_replace(changed);
        crate::tray::refresh();
    }

    fn session(&self) -> Result<&Connection> {
        self.session.as_ref().context("No desktop session bus")
    }

    fn gateway(&self) -> Result<OwnedObjectPath> {
        self.inner
            .lock()
            .ok()
            .and_then(|i| i.gateway.clone())
            .ok_or_else(|| anyhow!("Your phone isn't connected for calls"))
    }

    /// The call to act on: the one asked for, which must be live, or else the first matching `pick`.
    fn find(&self, id: Option<&str>, pick: impl Fn(&Call) -> bool) -> Result<Call> {
        let status = self.status();
        match id {
            Some(id) => status.calls.into_iter().find(|c| c.id == id),
            None => status.calls.into_iter().find(|c| pick(c)),
        }
        .ok_or_else(|| anyhow!("That call has ended"))
    }

    /// Re-reads at once, so whoever asked (the window, `tether call`) sees the result in the reply's
    /// wake; a second round follows in case PipeWire updates its objects a moment after replying.
    async fn after_action(&self) {
        self.refresh().await;
        self.poke.notify_one();
    }

    async fn call_method(&self, path: &str, iface: &str, method: &str) -> Result<()> {
        self.session()?
            .call_method(Some(TELEPHONY), path, Some(iface), method, &())
            .await
            .map_err(friendly)?;
        self.after_action().await;
        Ok(())
    }

    pub async fn answer(&self, id: Option<&str>) -> Result<()> {
        let call = self.find(id, |c| matches!(c.state.as_str(), "incoming" | "waiting"))?;
        if call.state == "waiting" {
            // A second call while talking: HFP answers it by holding the first (AT+CHLD=2).
            // PipeWire's Call1.Answer refuses anything but "incoming" (telephony.c).
            let gw = ag_of(&call.id)?;
            return self.call_method(gw.as_str(), AG, "HoldAndAnswer").await;
        }
        self.call_method(&call.id, CALL, "Answer").await
    }

    /// Hangs up one call (declining it if it's ringing), or every call when none is named.
    pub async fn hangup(&self, id: Option<&str>) -> Result<()> {
        if id.is_none() {
            // PipeWire's HangupAll never replies when there's no call (hfp_hf_hangup_all sends
            // nothing), so asking with none would hang until the timeout.
            let mut ags: Vec<_> = self
                .status()
                .calls
                .iter()
                .filter_map(|c| ag_of(&c.id).ok())
                .collect();
            ags.dedup();
            if ags.is_empty() {
                bail!("There's no call to hang up");
            }
            // Every phone is asked, also when one of them refuses.
            let mut done = Ok(());
            for gw in ags {
                done = done.and(self.call_method(gw.as_str(), AG, "HangupAll").await);
            }
            return done;
        }
        let call = self.find(id, |_| true)?;
        // Noted before asking: the call can be gone from the next status before Hangup replies.
        let declining = popup::ringing(&call);
        if declining {
            if let Ok(mut d) = self.declined.lock() {
                d.insert(call.id.clone());
            }
        }
        let done = self.call_method(&call.id, CALL, "Hangup").await;
        if done.is_err() && declining {
            if let Ok(mut d) = self.declined.lock() {
                d.remove(&call.id);
            }
        }
        done
    }

    pub async fn dial(&self, number: &str) -> Result<()> {
        let number = clean_number(number)?;
        let gw = self.gateway()?;
        self.session()?
            .call_method(
                Some(TELEPHONY),
                gw.as_str(),
                Some(AG),
                "Dial",
                &(number.as_str(),),
            )
            .await
            .map_err(friendly)?;
        self.after_action().await;
        Ok(())
    }

    /// The microphone's mute while a call is live (read each round, so muting from the desktop shows
    /// too). Once the calls end, gives back a microphone Tether muted: left muted, the next video
    /// call would start silent with no sign why.
    async fn settle_mic(&self, live: bool) -> bool {
        if live {
            return self.mic.muted().await.unwrap_or(false);
        }
        if !self.inner.lock().is_ok_and(|i| i.muted_by_us) {
            return false;
        }
        match self.mic.set(false).await {
            Ok(()) => {
                info!("calls: microphone unmuted after the call");
                if let Ok(mut i) = self.inner.lock() {
                    i.muted_by_us = false;
                }
                self.mark_muted(false);
            }
            // PipeWire restarting ends the calls and this too: still ours to give back, on a later
            // round or by the next Tether.
            Err(e) => tracing::warn!("calls: couldn't unmute the microphone yet: {e}"),
        }
        false
    }

    fn mark_muted(&self, muted: bool) {
        let Some(m) = &self.mute_marker else { return };
        let done = if muted {
            m.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(m, b""))
        } else {
            remove_if_there(m)
        };
        if let Err(e) = done {
            tracing::warn!("calls: couldn't note the microphone mute: {e}");
        }
    }

    pub async fn mute(&self, muted: bool) -> Result<()> {
        if self.status().calls.is_empty() {
            bail!("There's no call to mute");
        }
        // One round at a time: a call ending meanwhile must see this mute whole, not half done.
        let round = self.round.lock().await;
        let ours = self.inner.lock().is_ok_and(|i| i.muted_by_us);
        if muted && !ours && self.mic.muted().await == Some(true) {
            // Muted from the desktop already: not Tether's to turn on again after the call.
            return Ok(());
        }
        self.mic.set(muted).await?;
        if let Ok(mut i) = self.inner.lock() {
            // Unmuting by hand hands the microphone back too: nothing to restore after the call.
            i.muted_by_us = muted;
        }
        self.mark_muted(muted);
        drop(round);
        // Re-read now rather than on the next round, so whoever asked sees the new state at once.
        self.refresh().await;
        Ok(())
    }

    /// Two calls at once: the held one becomes active and the active one goes on hold (AT+CHLD=2,
    /// sent by PipeWire's SwapCalls, which needs a held call; its HoldAndAnswer refuses unless a call
    /// is waiting, see hfp_hf_swap_calls / hfp_hf_hold_and_answer in spa/plugins/bluez5/backend-native.c).
    /// PipeWire has no way to hold a single call, so there is no Hold button.
    pub async fn swap(&self, id: Option<&str>) -> Result<()> {
        let held = self
            .find(id, |c| c.state == "held")
            .ok()
            .filter(|c| c.state == "held")
            .ok_or_else(|| anyhow!("There's no call on hold to switch to"))?;
        let gw = ag_of(&held.id)?;
        self.call_method(gw.as_str(), AG, "SwapCalls").await
    }

    /// Keypad presses during a call, for phone menus ("press 1") and PINs. The phone plays them into
    /// the call; PipeWire sends one AT+VTS per key.
    pub async fn tones(&self, tones: &str) -> Result<()> {
        let tones = clean_tones(tones)?;
        let active = self
            .status()
            .calls
            .into_iter()
            .find(|c| c.state == "active")
            .ok_or_else(|| anyhow!("Keys can only be sent once the call is answered"))?;
        let gw = ag_of(&active.id)?;
        // One key per call: PipeWire puts the whole string into a single AT+VTS (backend-native.c,
        // hfp_hf_send_tones), but HFP's AT+VTS takes one DTMF key. Each reply comes after the phone's
        // OK, so the keys go out in order.
        let mut buf = [0u8; 4];
        for key in tones.chars() {
            self.session()?
                .call_method(
                    Some(TELEPHONY),
                    gw.as_str(),
                    Some(AG),
                    "SendTones",
                    &(&*key.encode_utf8(&mut buf),),
                )
                .await
                .map_err(friendly)?;
        }
        Ok(())
    }

    /// Moves the call's sound from the phone to this computer (PipeWire sends AT+BCC).
    pub async fn audio_here(&self) -> Result<()> {
        // The phone with the call, which may not be the one calls are dialled from.
        let calls = self.status().calls;
        let current = calls.iter().find(|c| c.state == "active").or(calls.first());
        let gw = match current {
            Some(c) => ag_of(&c.id)?,
            None => self.gateway()?,
        };
        self.call_method(gw.as_str(), AG_TRANSPORT, "Activate")
            .await
    }
}

fn friendly(e: zbus::Error) -> anyhow::Error {
    debug!("telephony call failed: {e}");
    let (name, detail) = match &e {
        zbus::Error::MethodError(name, msg, _) => (name.to_string(), msg.clone()),
        zbus::Error::FDO(f) => (
            zbus::DBusError::name(f.as_ref()).to_string(),
            zbus::DBusError::description(f.as_ref()).map(str::to_owned),
        ),
        _ => (String::new(), None),
    };
    // PipeWire's error names and what triggers them: telephony_error_to_dbus and its callers in
    // spa/plugins/bluez5/telephony.c and backend-native.c. Their descriptions are developer text
    // ("The current state does not allow this method call"), so only the phone's own CME reason
    // is passed on.
    match name.strip_prefix("org.pipewire.Telephony.Error.") {
        Some("InvalidState") => anyhow!("The call has changed meanwhile. Try again."),
        Some("InProgress") => anyhow!("Your phone is still busy with the last request. Try again."),
        Some("NotSupported") => anyhow!("Your phone doesn't support that over Bluetooth"),
        Some("InvalidFormat") => anyhow!("That isn't a phone number or keypad key"),
        Some("CME") => match detail.filter(|m| !m.is_empty()) {
            Some(msg) => anyhow!("Your phone said no: {msg}"),
            None => anyhow!("Your phone said no"),
        },
        Some(_) => anyhow!("Your phone said no"),
        // Not PipeWire's own error: the bus itself, or an older PipeWire.
        None => match name.strip_prefix("org.freedesktop.DBus.Error.") {
            Some("UnknownObject") => anyhow!("That call has ended"),
            Some("Failed") => match detail.filter(|m| !m.is_empty()) {
                Some(msg) => anyhow!("Your phone said no: {msg}"),
                None => anyhow!("Your phone said no"),
            },
            _ => anyhow!("Your phone didn't respond. Check that it's connected over Bluetooth."),
        },
    }
}

fn remove_if_there(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

async fn managed(conn: &Connection, dest: &str, path: &str) -> zbus::Result<Objects> {
    // Plain method calls: a Proxy would also fetch and watch properties these objects don't have.
    conn.call_method(
        Some(dest),
        path,
        Some(OBJECT_MANAGER),
        "GetManagedObjects",
        &(),
    )
    .await?
    .body()
    .deserialize()
}

/// PipeWire is there but didn't answer in time (busy, or the bus is): worth asking again rather than
/// taking as "no calls".
fn transient(e: &zbus::Error) -> bool {
    use zbus::fdo::Error as F;
    match e {
        zbus::Error::InputOutput(_) => true,
        zbus::Error::FDO(f) => matches!(**f, F::NoReply(_) | F::Timeout(_) | F::TimedOut(_)),
        _ => false,
    }
}

/// Ok(None) when PipeWire's telephony service isn't on the bus (old PipeWire, or turned off); an
/// error when it is but didn't answer in time.
async fn read_gateways(conn: &Connection) -> zbus::Result<Option<Vec<Gateway>>> {
    let objects = match managed(conn, TELEPHONY, ROOT).await {
        Ok(o) => o,
        Err(e) if transient(&e) => return Err(e),
        Err(_) => return Ok(None),
    };
    let mut gateways = Vec::new();
    for (path, ifaces) in objects {
        let Some(ag) = ifaces.get(AG) else { continue };
        let transport = ifaces
            .get(AG_TRANSPORT)
            .map(|t| text(t, "State"))
            .unwrap_or_default();
        let calls = match managed(conn, TELEPHONY, path.as_str()).await {
            Ok(c) => c,
            Err(e) if transient(&e) => return Err(e),
            // Gone between the two reads (the phone just disconnected; the next signal says so).
            Err(_) => Objects::new(),
        };
        let mut calls: Vec<RawCall> = calls
            .into_iter()
            .filter_map(|(p, i)| {
                let c = i.get(CALL)?;
                Some(RawCall {
                    path: p.to_string(),
                    number: text(c, "LineIdentification"),
                    name: text(c, "Name"),
                    state: text(c, "State"),
                })
            })
            .collect();
        calls.sort_by(|a, b| a.path.cmp(&b.path));
        gateways.push(Gateway {
            path,
            address: text(ag, "Address"),
            transport,
            calls,
        });
    }
    gateways.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Some(gateways))
}

async fn read_bluetooth(conn: &Connection) -> Bluetooth {
    let Ok(objects) = managed(conn, BLUEZ, "/").await else {
        return Bluetooth::Missing;
    };
    let adapters: Vec<_> = objects.values().filter_map(|i| i.get(ADAPTER)).collect();
    if adapters.is_empty() {
        return Bluetooth::Missing;
    }
    if !adapters.iter().any(|a| flag(a, "Powered")) {
        return Bluetooth::Off;
    }
    let mut devices: Vec<BtDevice> = objects
        .values()
        .filter_map(|i| i.get(DEVICE))
        .map(|d| {
            let uuids = d
                .get("UUIDs")
                .and_then(|v| v.try_clone().ok())
                .and_then(|v| Vec::<String>::try_from(v).ok())
                .unwrap_or_default();
            let name = Some(text(d, "Alias"))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| text(d, "Name"));
            BtDevice {
                address: text(d, "Address"),
                name,
                paired: flag(d, "Paired"),
                connected: flag(d, "Connected"),
                hfp: uuids.iter().any(|u| u.eq_ignore_ascii_case(HFP_AG_UUID)),
            }
        })
        .collect();
    devices.sort_by(|a, b| a.address.cmp(&b.address));
    Bluetooth::Devices(devices)
}

mod mic;
mod popup;

#[cfg(test)]
mod tests;
