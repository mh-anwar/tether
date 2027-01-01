//! Phone apps through Tether Screen, the optional companion app (docs/companion-app.md): no
//! Developer options or wireless debugging. Pairing sends a link over the KDE Connect connection;
//! afterwards we connect to the app's own TLS port at the phone's KDE Connect address, list and
//! start apps, and show the shared screen in one "Phone screen" window (`tether-app --phone-screen`),
//! fed by a small local server (`http`). Used instead of adb when switched on and the phone answers.

mod http;

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tether_core::{
    screen::{self, ConnectError, PairLink, PhoneHello, KIND_FRAME, KIND_JSON},
    PairState, Service,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot, watch},
};
use tracing::{debug, info, warn};

use crate::apps::PhoneApp;

/// The newest frame (a JPEG); None until sharing starts.
pub(crate) type Frame = Option<Arc<Vec<u8>>>;

/// What the phone's Tether Screen trusts us with, in `$XDG_DATA_HOME/tether/screen.json` (0600).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct Pairing {
    /// The KDE Connect id of the phone the link went to.
    pub(crate) phone: String,
    secret: String,
    /// The app's certificate, pinned at the first connection after pairing.
    #[serde(default)]
    pub(crate) phone_fp: Option<String>,
    #[serde(default)]
    pub(crate) phone_name: Option<String>,
}

fn pairing_file(svc: &Service) -> PathBuf {
    svc.data_dir().join("screen.json")
}

fn load(svc: &Service) -> Option<Pairing> {
    serde_json::from_slice(&std::fs::read(pairing_file(svc)).ok()?).ok()
}

/// The pairing with the phone's app, also used by two-factor codes (`crate::codes`).
pub(crate) fn pairing(svc: &Service) -> Option<Pairing> {
    load(svc)
}

fn save(svc: &Service, p: &Pairing) -> Result<()> {
    crate::config::write_atomic(&pairing_file(svc), &serde_json::to_vec_pretty(p)?)
}

/// Switched on in Settings, or the only way there is (a Flatpak without adb and scrcpy).
pub fn enabled() -> bool {
    crate::config::Config::load().is_ok_and(|c| c.screen_companion)
        || crate::apps::adb_unavailable()
}

enum Outgoing {
    Message(Value),
    // Only request a turn. The pending agent call retains the input until the writer is ready.
    AgentTurn(oneshot::Sender<oneshot::Sender<Value>>),
}

/// One connection to the phone app.
pub(crate) struct Link {
    out: mpsc::UnboundedSender<Outgoing>,
    waiters: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    frames: Mutex<watch::Receiver<Frame>>,
    /// off, asking, on, denied, stopped.
    sharing: watch::Receiver<String>,
    /// Windows showing the stream; sharing runs while there is at least one.
    watchers: AtomicUsize,
    pub hello: PhoneHello,
    phone: String,
}

impl Link {
    fn alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed) && !self.out.is_closed()
    }

    fn send(&self, v: Value) {
        let _ = self.out.send(Outgoing::Message(v));
    }

    /// A request whose answer must say `ok`; its `error` otherwise.
    pub(crate) async fn request(&self, v: Value, wait: Duration) -> Result<Value> {
        let reply = self.call(v, wait).await?;
        if reply["ok"] != true {
            bail!(
                "{}",
                reply["error"]
                    .as_str()
                    .unwrap_or("The Tether app on your phone couldn't do that.")
            );
        }
        Ok(reply)
    }

    /// A request and the phone's answer as it is, `ok` or not.
    pub(crate) async fn call(&self, mut v: Value, wait: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        v["id"] = json!(id);
        let (tx, rx) = oneshot::channel();
        // Dropping a cancelled agent call must also discard its slot for a late phone reply.
        struct Waiting<'a>(&'a Link, u64);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                lock(&self.0.waiters).remove(&self.1);
            }
        }
        lock(&self.waiters).insert(id, tx);
        let _waiting = Waiting(self, id);
        self.send(v);
        let reply = tokio::time::timeout(wait, rx).await;
        reply
            .map_err(|_| anyhow!("The Tether app on your phone didn't answer in time."))?
            .map_err(|_| anyhow!("The connection to the Tether app on your phone was lost."))
    }

    pub(crate) fn frames(&self) -> watch::Receiver<Frame> {
        lock(&self.frames).clone()
    }

    pub(crate) fn sharing(&self) -> String {
        self.sharing.borrow().clone()
    }

    /// A window started watching: ask the phone to share (it asks "Start now" if needed).
    pub(crate) fn watch(&self) {
        let mut frames = lock(&self.frames);
        if self.watchers.fetch_add(1, Ordering::Relaxed) == 0 {
            // Android can keep a projection alive briefly after the last window closed.
            // Require a frame delivered to this window before accepting agent requests.
            frames.mark_unchanged();
            self.share(true);
        }
    }

    pub(crate) fn unwatch(&self) {
        if self.watchers.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.share(false);
        }
    }

    pub(crate) fn share(&self, on: bool) {
        self.send(json!({"type": "stream", "on": on, "maxSize": 1600}));
    }

    pub(crate) fn watching(&self) -> bool {
        self.watchers.load(Ordering::Relaxed) != 0
    }

    pub(crate) fn shared_frame(&self) -> Frame {
        let frames = self.frames();
        if !self.watching() || self.sharing() != "on" || !frames.has_changed().ok()? {
            return None;
        }
        let frame = frames.borrow();
        frame.clone()
    }

    pub(crate) async fn agent_input(&self, input: &Value) -> Result<()> {
        let message = sanitize_input(input).ok_or_else(|| anyhow!("Invalid phone input."))?;
        let mut session = self.sharing.clone();
        session.borrow_and_update();
        let (turn, ready) = oneshot::channel();
        let lost = || anyhow!("The Phone screen connection ended.");
        self.out
            .send(Outgoing::AgentTurn(turn))
            .map_err(|_| lost())?;
        let send = tokio::time::timeout(Duration::from_secs(2), ready)
            .await
            .map_err(|_| anyhow!("Phone screen is busy. No input was sent."))?
            .map_err(|_| lost())?;
        // Pending::run serializes this handoff with permission changes. Dropping a
        // cancelled call skips its turn, even if access is turned back on immediately.
        if self.shared_frame().is_none() || session.has_changed().unwrap_or(true) {
            bail!("Screen sharing changed. No input was sent.");
        }
        send.send(message).map_err(|_| lost())
    }

    /// Input from the window, checked here so the phone only ever gets well-formed messages.
    pub(crate) fn input(&self, v: &Value) -> Result<()> {
        self.send(sanitize_input(v).ok_or_else(|| anyhow!("not valid input"))?);
        Ok(())
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keeps only the input messages the protocol defines, with coordinates clamped to the screen.
pub(crate) fn sanitize_input(v: &Value) -> Option<Value> {
    let unit = |k: &str| {
        v[k].as_f64()
            .filter(|f| f.is_finite())
            .map(|f| f.clamp(0.0, 1.0))
    };
    match v["type"].as_str()? {
        t @ ("tap" | "longpress") => Some(json!({"type": t, "x": unit("x")?, "y": unit("y")?})),
        "swipe" => Some(json!({
            "type": "swipe",
            "x1": unit("x1")?, "y1": unit("y1")?, "x2": unit("x2")?, "y2": unit("y2")?,
            "ms": v["ms"].as_u64().unwrap_or(300).clamp(20, 3000),
        })),
        "key" => {
            let k = v["key"].as_str()?;
            ["back", "home", "recents", "enter", "backspace"]
                .contains(&k)
                .then(|| json!({"type": "key", "key": k}))
        }
        "text" => {
            let t = v["text"].as_str()?;
            (!t.is_empty() && t.chars().count() <= 4096).then(|| json!({"type": "text", "text": t}))
        }
        _ => None,
    }
}

struct State {
    link: Option<Arc<Link>>,
    /// Plain words for the Apps page; cleared by a good connection.
    error: Option<String>,
    last_try: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State {
    link: None,
    error: None,
    last_try: None,
});

/// Serialises connection attempts.
static CONNECTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) fn last_error() -> Option<String> {
    lock(&STATE).error.clone()
}

pub(crate) fn current() -> Option<Arc<Link>> {
    lock(&STATE).link.clone().filter(|l| l.alive())
}

/// Where the phone app listens: the phone's KDE Connect address, port 1765. `TETHER_SCREEN_ADDR`
/// replaces it (tests, an emulator behind `adb forward`).
fn phone_addr(svc: &Service, phone: &str) -> Option<SocketAddr> {
    if let Some(a) = std::env::var("TETHER_SCREEN_ADDR")
        .ok()
        .and_then(|a| a.parse().ok())
    {
        return Some(a);
    }
    let port = std::env::var("TETHER_SCREEN_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(screen::PORT);
    let dev = svc
        .devices()
        .into_iter()
        .find(|d| d.id == phone && d.connected)?;
    let addr = dev.address?;
    let ip = addr
        .parse::<SocketAddr>()
        .map(|s| s.ip())
        .or_else(|_| addr.parse())
        .ok()?;
    Some(SocketAddr::new(ip, port))
}

fn plain_error(e: &ConnectError, confirmed: bool) -> String {
    match e {
        ConnectError::Unreachable if confirmed => {
            "The Tether app on your phone isn't answering. Open it on the phone: it shows what to turn on.".into()
        }
        ConnectError::Unreachable => {
            "Waiting for the Tether app on your phone. Install it, open the pairing link, and follow its steps.".into()
        }
        ConnectError::NotPaired if confirmed => {
            "The Tether app on your phone no longer knows this computer. Send a new pairing link.".into()
        }
        ConnectError::NotPaired => {
            "On your phone, tap the KDE Connect notification to open the pairing link, then tap Allow.".into()
        }
        ConnectError::WrongPhone => {
            "The Tether app on your phone has a new identity, perhaps after a reinstall. Send a new pairing link to trust it.".into()
        }
        ConnectError::BadProof => {
            "Something answered for the Tether app but couldn't prove it's your phone. Send a new pairing link.".into()
        }
        // The details are in the debug log; they mean nothing to the person reading this.
        ConnectError::Other(_) => {
            "Couldn't connect to the Tether app on your phone. Tether keeps trying.".into()
        }
    }
}

/// Returns a live connection, connecting now if needed.
pub(crate) async fn link(svc: &Service) -> Result<Arc<Link>> {
    if let Some(l) = current() {
        return Ok(l);
    }
    let _guard = CONNECTING.lock().await;
    if let Some(l) = current() {
        return Ok(l);
    }
    lock(&STATE).last_try = Some(Instant::now());
    let r = connect(svc).await;
    let mut s = lock(&STATE);
    match r {
        Ok(l) => {
            s.error = None;
            s.link = Some(l.clone());
            Ok(l)
        }
        Err(e) => {
            s.error = Some(e.to_string());
            Err(e)
        }
    }
}

/// Asks the phone app to turn Wireless debugging back on; false when it can't (an older app, or one
/// that was never given the permission, see `apps::allow_debugging`).
pub(crate) async fn turn_on_debugging(svc: &Service) -> bool {
    if load(svc).is_none() {
        return false;
    }
    let Ok(l) = link(svc).await else { return false };
    if !l.hello.has("debugging") {
        return false;
    }
    match l
        .request(json!({"type": "debugging"}), Duration::from_secs(5))
        .await
    {
        Ok(_) => true,
        Err(e) => {
            debug!("wireless debugging not turned on: {e:#}");
            false
        }
    }
}

/// Starts a connection attempt in the background unless one ran in the last few seconds, so the
/// Apps page's polling notices the phone app without waiting on it.
pub(crate) fn poke(svc: &Service) {
    let cooldown = if std::env::var_os("TETHER_SCREEN_ADDR").is_some() {
        std::env::var("TETHER_TEST_SCREEN_POKE_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis)
            .unwrap_or(Duration::from_secs(4))
    } else if load(svc).is_some_and(|p| p.phone_fp.is_none()) {
        // Waiting for the user to tap the pairing notification on the phone.
        Duration::from_secs(1)
    } else {
        Duration::from_secs(4)
    };
    if current().is_some()
        || lock(&STATE)
            .last_try
            .is_some_and(|t| t.elapsed() < cooldown)
        || CONNECTING.try_lock().is_err()
    {
        return;
    }
    let svc = svc.clone();
    tokio::spawn(async move {
        let _ = link(&svc).await;
    });
}

async fn connect(svc: &Service) -> Result<Arc<Link>> {
    let mut pairing =
        load(svc).ok_or_else(|| anyhow!("The Tether app on your phone isn't paired yet."))?;
    let addr = phone_addr(svc, &pairing.phone)
        .ok_or_else(|| anyhow!("Your phone isn't connected. Phone apps work when it is."))?;
    let desktop_fp = screen::fingerprint(svc.cert_der());
    let c = screen::connect(
        addr,
        svc.tls(),
        &desktop_fp,
        &svc.identity().device_name,
        &pairing.secret,
        pairing.phone_fp.as_deref(),
    )
    .await
    .map_err(|e| {
        debug!("tether screen at {addr}: {e}");
        anyhow!("{}", plain_error(&e, pairing.phone_fp.is_some()))
    })?;
    if pairing.phone_fp.as_deref() != Some(&c.phone_fp)
        || pairing.phone_name.as_deref() != Some(&c.hello.name)
    {
        if pairing.phone_fp.is_none() {
            info!("tether screen paired with {}", c.hello.model);
        }
        pairing.phone_fp = Some(c.phone_fp.clone());
        pairing.phone_name = Some(c.hello.name.clone());
        save(svc, &pairing)?;
    }
    Ok(start_link(c.stream, c.hello, pairing.phone))
}

fn start_link<S>(stream: S, hello: PhoneHello, phone: String) -> Arc<Link>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (rd, wr) = tokio::io::split(stream);
    let (out, out_rx) = mpsc::unbounded_channel();
    let (frame_tx, frames) = watch::channel(None);
    let (share_tx, sharing) = watch::channel("off".to_string());
    let link = Arc::new(Link {
        out,
        waiters: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
        alive: AtomicBool::new(true),
        frames: Mutex::new(frames),
        sharing,
        watchers: AtomicUsize::new(0),
        hello,
        phone,
    });
    let writer = tokio::spawn(write_loop(wr, out_rx));
    let weak = Arc::downgrade(&link);
    tokio::spawn(async move {
        let r = read_loop(rd, &weak, frame_tx, share_tx).await;
        debug!("tether screen connection ended: {r:?}");
        writer.abort();
        if let Some(l) = weak.upgrade() {
            l.alive.store(false, Ordering::Relaxed);
            lock(&l.waiters).clear();
        }
    });
    link
}

async fn write_loop<W: AsyncWrite + Unpin>(mut wr: W, mut rx: mpsc::UnboundedReceiver<Outgoing>) {
    let mut ping = tokio::time::interval(PING);
    loop {
        let v = tokio::select! {
            v = rx.recv() => match v {
                Some(Outgoing::Message(v)) => v,
                Some(Outgoing::AgentTurn(turn)) => {
                    let (send, input) = oneshot::channel();
                    if turn.send(send).is_err() { continue; }
                    let Ok(v) = input.await else { continue };
                    v
                }
                None => break,
            },
            _ = ping.tick() => json!({"type": "ping", "id": 0}),
        };
        if screen::write_json(&mut wr, &v).await.is_err() {
            break;
        }
    }
}

/// How often we ping the phone, and how long a silence means it's gone (off the network, asleep,
/// or the app stopped) even when TCP hasn't noticed: the window then says so and reconnects, instead
/// of showing a frozen picture. The phone answers a ping at once, ahead of any queued picture. (The
/// app gives up on a silent computer after 45 s, so pings must come more often than that.)
const PING: Duration = Duration::from_secs(5);
const SILENCE: Duration = Duration::from_secs(15);

async fn read_loop<R: AsyncRead + Unpin>(
    mut rd: R,
    link: &std::sync::Weak<Link>,
    frames: watch::Sender<Frame>,
    sharing: watch::Sender<String>,
) -> Result<()> {
    loop {
        let (kind, body) = tokio::time::timeout(SILENCE, screen::read_frame(&mut rd)).await??;
        match kind {
            KIND_FRAME => {
                frames.send_replace(Some(Arc::new(body)));
            }
            KIND_JSON => {
                // A message this version doesn't understand is no reason to drop the picture.
                let Ok(v) = serde_json::from_slice::<Value>(&body) else {
                    debug!("tether screen: a message that isn't JSON");
                    continue;
                };
                match v["type"].as_str().unwrap_or("") {
                    "result" => {
                        let Some(l) = link.upgrade() else { break };
                        let id = v["id"].as_u64().unwrap_or(0);
                        let waiter = lock(&l.waiters).remove(&id);
                        if let Some(tx) = waiter {
                            let _ = tx.send(v);
                        }
                    }
                    "state" => {
                        let s = v["state"].as_str().unwrap_or("off");
                        if ["off", "asking", "on", "denied", "stopped"].contains(&s) {
                            if s != "on" {
                                frames.send_replace(None);
                            }
                            sharing.send_replace(s.to_string());
                        }
                    }
                    // Phone errors may echo text from the focused field.
                    "error" => warn!("tether screen: the phone reported an error"),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Sends a fresh pairing link to the phone through KDE Connect. Any earlier pairing is replaced.
pub fn pair(svc: &Service, device: &str) -> Result<Value> {
    let dev = svc
        .devices()
        .into_iter()
        .find(|d| d.id == device)
        .ok_or_else(|| anyhow!("No phone with that id"))?;
    if dev.pair != PairState::Paired || !dev.connected {
        bail!("Connect your phone with KDE Connect first.");
    }
    let secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let link = PairLink {
        id: svc.identity().device_id.clone(),
        name: svc.identity().device_name.clone(),
        fp: screen::fingerprint(svc.cert_der()),
        secret: secret.clone(),
    };
    forget_link();
    save(
        svc,
        &Pairing {
            phone: device.to_string(),
            secret,
            phone_fp: None,
            phone_name: None,
        },
    )?;
    svc.send(device, tether_core::plugins::share_url(&link.to_url()))?;
    lock(&STATE).error = None;
    Ok(json!({"sent": true}))
}

fn forget_link() {
    let mut s = lock(&STATE);
    s.link = None;
    s.error = None;
    s.last_try = None;
}

/// Forgets the pairing on this computer (the phone keeps its entry until removed there).
pub fn forget(svc: &Service) -> Result<Value> {
    forget_link();
    crate::apps::windows::close_screen_windows();
    match std::fs::remove_file(pairing_file(svc)) {
        Ok(()) => Ok(json!(true)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!(true)),
        Err(e) => Err(e.into()),
    }
}

/// For the Apps page; never waits on the network.
pub fn status(svc: &Service) -> Value {
    let on = enabled();
    let pairing = load(svc);
    if on && pairing.is_some() {
        poke(svc);
    }
    let link = current();
    // The app also answers for two-factor codes with its accessibility service off; then it can't
    // share the screen.
    let screen_on = link.as_ref().is_some_and(|l| l.hello.has("screen"));
    let s = lock(&STATE);
    json!({
        "enabled": on,
        "paired": pairing.is_some(),
        "confirmed": pairing.as_ref().is_some_and(|p| p.phone_fp.is_some()),
        "phone": pairing.as_ref().map(|p| p.phone.clone()),
        "connected": screen_on,
        "phoneName": link.as_ref().map(|l| l.hello.name.clone())
            .or_else(|| pairing.as_ref().and_then(|p| p.phone_name.clone())),
        "android": link.as_ref().map(|l| l.hello.sdk).filter(|s| *s > 0),
        "sharing": link.as_ref().map(|l| l.sharing()),
        "error": if screen_on {
            None
        } else if link.is_some() {
            Some(SCREEN_OFF.to_string())
        } else {
            s.error.clone()
        },
    })
}

const SCREEN_OFF: &str = "The Tether app on your phone answers, but screen sharing is off. Open the app on the phone and turn Tether on in Accessibility settings.";

/// Whether the Apps page should go through Tether Screen: switched on and the phone app answers
/// with screen sharing on.
pub async fn active(svc: &Service) -> bool {
    enabled() && load(svc).is_some() && link(svc).await.is_ok_and(|l| l.hello.has("screen"))
}

fn icon_dir(svc: &Service) -> PathBuf {
    svc.data_dir().join("icons")
}

fn icon_file(svc: &Service, package: &str) -> PathBuf {
    icon_dir(svc).join(format!("screen-{package}.png"))
}

/// Keep the connection selected for an agent through listing and launch. A reconnect
/// or a new pairing must never redirect that launch to a different phone.
pub(crate) async fn agent_link(svc: &Service, device: &str) -> Result<Option<Arc<Link>>> {
    if !enabled() || pairing(svc).is_none() {
        return Ok(None);
    }
    let l = link(svc).await?;
    if l.phone != device {
        bail!("The Tether app is paired with a different phone. Check the Apps page.");
    }
    if !l.hello.has("screen") {
        bail!(SCREEN_OFF);
    }
    Ok(Some(l))
}

pub(crate) async fn launchers(l: &Link) -> Result<Vec<PhoneApp>> {
    let reply = l
        .request(json!({"type": "apps"}), Duration::from_secs(20))
        .await?;
    let mut apps: Vec<PhoneApp> = reply["apps"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| {
                    let package = v["package"].as_str()?;
                    crate::apps::valid_package(package).then(|| PhoneApp {
                        name: v["name"].as_str().unwrap_or(package).to_string(),
                        package: package.to_string(),
                        system: false,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    apps.sort_by_key(|a| a.name.to_lowercase());
    Ok(apps)
}

pub async fn list(svc: &Service) -> Result<Value> {
    let l = link(svc).await?;
    let apps = launchers(&l).await?;
    fetch_icons(svc, &l, &apps).await;
    let out: Vec<Value> = apps
        .iter()
        .map(|a| {
            let icon = icon_file(svc, &a.package);
            json!({
                "name": a.name,
                "package": a.package,
                "system": a.system,
                "icon": icon.exists().then(|| icon.to_string_lossy().into_owned()),
            })
        })
        .collect();
    Ok(json!(out))
}

/// Fetches the icons not on disk yet, for a few seconds at most; the rest come on a later visit.
async fn fetch_icons(svc: &Service, l: &Arc<Link>, apps: &[PhoneApp]) {
    let missing: Vec<String> = apps
        .iter()
        .map(|a| a.package.clone())
        .filter(|p| !icon_file(svc, p).exists())
        .collect();
    if missing.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(icon_dir(svc));
    let deadline = Instant::now() + Duration::from_secs(6);
    for pkg in missing {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let Ok(reply) = l
            .request(json!({"type": "icon", "package": pkg}), left)
            .await
        else {
            continue;
        };
        let png = reply["png"].as_str().and_then(decode_base64);
        if let Some(png) = png.filter(|p| p.starts_with(b"\x89PNG")) {
            let _ = std::fs::write(icon_file(svc, &pkg), png);
        }
    }
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Starts an app on the phone (when `package` is given) and makes sure the Phone screen window is
/// open. Every app shares that one window: Tether Screen can only share the phone's own display.
pub async fn open(svc: &Service, package: Option<&str>) -> Result<Value> {
    let l = link(svc).await?;
    open_on(svc, &l, package).await
}

pub(crate) async fn open_on(svc: &Service, l: &Link, package: Option<&str>) -> Result<Value> {
    if package.is_some_and(|p| !crate::apps::valid_package(p)) {
        bail!("not an app package name");
    }
    if let Some(pkg) = package {
        l.request(
            json!({"type": "launch", "package": pkg}),
            Duration::from_secs(10),
        )
        .await?;
    }
    let opened = crate::apps::windows::open_screen_window(&l.phone, || spawn_window(svc, l))?;
    Ok(
        json!({"opened": true, "alreadyOpen": !opened && package.is_none(), "sharedScreen": package.is_some()}),
    )
}

/// The window's process: `tether-app --phone-screen`, next to our binary. It learns the local
/// server's address and token from its environment, which other users can't read (unlike argv).
fn spawn_window(svc: &Service, l: &Link) -> Result<tokio::process::Child> {
    let server = http::server_for(svc)?;
    let exe = std::env::var_os("TETHER_APP_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            let me = std::env::current_exe().ok()?;
            Some(me.parent()?.join("tether-app")).filter(|p| p.exists())
        })
        .unwrap_or_else(|| PathBuf::from("tether-app"));
    let (w, h) = window_size(l.hello.width, l.hello.height);
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("--phone-screen")
        .env("TETHER_SCREEN_URL", format!("http://{}", server.addr))
        .env("TETHER_SCREEN_TOKEN", &server.token)
        .env("TETHER_SCREEN_TITLE", "Phone screen")
        .env("TETHER_SCREEN_SIZE", format!("{w}x{h}"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::apps::windows::die_with_parent(&mut cmd);
    cmd.spawn()
        .map_err(|e| anyhow!("Couldn't open the Phone screen window: {e}"))
}

/// A window about 820 px tall with the phone's proportions, plus the button bar.
fn window_size(w: u32, h: u32) -> (u32, u32) {
    const TALL: u32 = 820;
    const BAR: u32 = 52;
    if w == 0 || h == 0 {
        return (400, TALL + BAR);
    }
    let width = (TALL as u64 * w as u64 / h as u64) as u32;
    (width.clamp(280, 1100), TALL + BAR)
}

#[cfg(test)]
mod tests;
