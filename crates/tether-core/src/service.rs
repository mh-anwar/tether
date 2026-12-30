//! The running service: listens, announces, keeps links alive, handles pairing and routes packets.

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::json;
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::{broadcast, mpsc},
    task::JoinHandle,
};
use tracing::{debug, info, warn};

use crate::{
    cache::{Cache, Snapshot},
    cert::{self, LocalCert},
    discovery,
    identity::{self, Identity, MAX_TCP_PORT, MIN_TCP_PORT, PROTOCOL_VERSION, UDP_PORT},
    link::{self, Link},
    packet::Packet,
    payload,
    plugins::{self, sftp, sms, DeviceData, Update},
    store::{Store, TrustedDevice},
    tls::TlsContext,
    Error, Result,
};

pub const PAIR: &str = "kdeconnect.pair";
/// kdeconnect-kde:core/backends/pairinghandler.cpp: requests expire after 30 s.
const PAIR_TIMEOUT: Duration = Duration::from_secs(30);
/// kdeconnect-kde:core/backends/pairinghandler.cpp: pair timestamps more than 30 min off are refused.
const PAIR_MAX_SKEW_SECS: i64 = 1800;
/// How often the maintenance loop runs while something is pending: a pair request that can expire,
/// a paired phone to redial, texts to cache, UDP 1716 to take over.
const TICK: Duration = Duration::from_secs(5);
/// With nothing pending, a safety net only: network changes and resume wake the loop at once
/// (`netwatch::Wakeups`). Where those can't be watched, the loop keeps the 5 s `TICK`.
const IDLE_TICK: Duration = Duration::from_secs(60);
/// While a paired device is away, announce and dial its last address this often.
const RECONNECT_EVERY: Duration = Duration::from_secs(15);
/// Tries of a redial that follows a start, a lost link or a network change, and the pause between
/// them. A phone in Wi-Fi power save often misses the first contact; waiting the full
/// `RECONNECT_EVERY` for the next made a restart take up to half a minute to reconnect.
const QUICK_TRIES: u32 = 3;
const QUICK_RETRY_AFTER: Duration = Duration::from_secs(2);
/// kdeconnect-kde:core/backends/lan/lanlinkprovider.cpp `MAX_UNPAIRED_CONNECTIONS`.
const MAX_UNPAIRED_LINKS: usize = 42;
/// Give the user time to find the device and start pairing. Reap on the next maintenance
/// tick so idle candidates cost no extra wakeups. Pending requests have their own timer.
const UNPAIRED_IDLE: Duration = Duration::from_secs(120);
/// With no paired device connected, announce occasionally so phones find us.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(120);
/// How long a phone may keep a connection we closed, waiting for a new one to replace it, before
/// it lets the computer go. kdeconnect-android 1.37.6 `LanLink.kt` `startListening` waits 300 ms
/// after a socket ends; a new connection within that time (or before the phone noticed the old one
/// end at all) goes to `LanLinkProvider.kt` `addOrUpdateLink`, which only swaps the socket
/// (`LanLink.reset`): `Device.addLink` doesn't run, plugins aren't created again, and the phone
/// doesn't send its battery and signal, which it only sends when its plugins start or the values
/// change (`BatteryPlugin.kt`, `ConnectivityReportPlugin.kt` `onCreate`). Kept well above 300 ms
/// for phones in Wi-Fi power save, which hear the end of a connection late.
const PHONE_LETS_GO: Duration = Duration::from_millis(1500);
/// On a new connection, a phone that started over sends its battery straight away, before it
/// even reads what we sent (`Device.kt` `addLink` creates the plugins before `LanLink.startListening`).
const FRESH_LINK_WAIT: Duration = Duration::from_secs(3);

/// Test-only duration override: active only when `TETHER_PORT` is set (integration/window tests),
/// so production timeouts never change.
fn test_duration_ms(var: &str, default: Duration) -> Duration {
    if std::env::var_os("TETHER_PORT").is_none() {
        return default;
    }
    std::env::var(var)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis)
        .unwrap_or(default)
}

fn pair_timeout() -> Duration {
    test_duration_ms("TETHER_TEST_PAIR_TIMEOUT_MS", PAIR_TIMEOUT)
}

fn tick_interval() -> Duration {
    test_duration_ms("TETHER_TEST_TICK_MS", TICK)
}

/// Tests that speed up the tick keep it fast at rest too.
fn idle_tick_interval() -> Duration {
    let fast = tick_interval();
    if fast < TICK {
        fast
    } else {
        IDLE_TICK
    }
}

fn phone_lets_go() -> Duration {
    test_duration_ms("TETHER_TEST_PHONE_LETS_GO_MS", PHONE_LETS_GO)
}

fn fresh_link_wait() -> Duration {
    test_duration_ms("TETHER_TEST_FRESH_LINK_WAIT_MS", FRESH_LINK_WAIT)
}

/// How often to broadcast our announcement: never while a paired device is connected, often while
/// paired devices are all away, now and then otherwise. A connected phone dials back on every
/// broadcast and the new link replaces the live one (protocol.md 1.1), so broadcasting every 2
/// minutes made a connected phone reconnect and resend its state each time. Upstream broadcasts only
/// at start and on network changes (`K:...lanlinkprovider.cpp` `onStart`, `onNetworkChange`); a new
/// phone announces itself when its app opens, and we dial it then. A second paired phone that is
/// away still gets its unicast announcement and redial every 15 s from `tick`.
fn announce_interval(paired_missing: bool, paired_connected: bool) -> Option<Duration> {
    if paired_connected {
        None
    } else if paired_missing {
        Some(RECONNECT_EVERY)
    } else {
        Some(ANNOUNCE_EVERY)
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub mdns: bool,
    pub data_dir: PathBuf,
    pub downloads_dir: PathBuf,
    pub device_name: String,
    pub device_type: String,
    /// Addresses to announce to directly, for networks without broadcast (VPNs, some Wi-Fi).
    pub manual_addresses: Vec<SocketAddr>,
    /// Features turned off in Settings: left out of our capabilities, never sent, dropped on arrival.
    pub features_off: Vec<plugins::Feature>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairState {
    Unpaired,
    RequestedByUs,
    RequestedByPeer,
    Paired,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceSummary {
    pub incoming_capabilities: Vec<String>,
    pub outgoing_capabilities: Vec<String>,
    pub readiness: Vec<crate::readiness::FeatureReadiness>,

    pub last_seen: Option<i64>,
    pub id: String,
    pub name: String,
    pub kind: String,
    pub pair: PairState,
    pub connected: bool,
    pub address: Option<String>,
    /// Shown on both screens while pairing.
    pub verification_key: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Device(DeviceSummary),
    Update { device_id: String, update: Update },
}

enum Pair {
    Unpaired { since: Instant },
    RequestedByUs { ts: i64, at: Instant },
    RequestedByPeer { ts: i64, at: Instant },
    Paired,
}

impl Pair {
    fn unpaired() -> Self {
        Self::Unpaired {
            since: Instant::now(),
        }
    }
}

struct IncomingShare {
    name: String,
    open: bool,
    count: i64,
    total: i64,
    /// The camera picture asked for with `take_photo`.
    photo: bool,
}

struct LinkHandle {
    gen: u64,
    tx: mpsc::Sender<Packet>,
    addr: SocketAddr,
    cert: Vec<u8>,
    tasks: [JoinHandle<()>; 2],
}

/// Never advance a user-initiated pairing if its packet didn't even reach the writer.
fn queue_packet(tx: &mpsc::Sender<Packet>, id: &str, packet: Packet) -> Result<()> {
    tx.try_send(packet).map_err(|e| match e {
        mpsc::error::TrySendError::Closed(_) => Error::NotConnected(id.into()),
        mpsc::error::TrySendError::Full(_) => {
            Error::Protocol("The phone is busy. Try again in a moment.".into())
        }
    })
}

impl Drop for LinkHandle {
    fn drop(&mut self) {
        // Aborting both halves drops the socket, which closes the connection.
        for t in &self.tasks {
            t.abort();
        }
    }
}

struct Dev {
    identity: Identity,
    trusted_cert: Option<Vec<u8>>,
    last_address: Option<SocketAddr>,
    link: Option<LinkHandle>,
    pair: Pair,
    data: DeviceData,
    last_dial: Option<Instant>,
    last_seen: Option<i64>,
    /// Texts or contacts changed since the last write of the on-disk cache.
    cache_dirty: bool,
    /// Callers waiting for the phone's file server to answer `sftp::request`.
    sftp_waiters: Vec<tokio::sync::oneshot::Sender<std::result::Result<sftp::Login, String>>>,
    /// Photos asked for and not answered yet; a `kdeconnect.photo` is only accepted against one.
    photos_wanted: u32,
    /// We already closed a connection once so the phone would start over (`start_over_if_silent`);
    /// never more than once a run, in case the phone's battery plugin is simply off.
    asked_to_start_over: bool,
    /// No announcements before this: the phone is letting go of a link we closed on purpose.
    letting_go_until: Option<Instant>,
}

impl Dev {
    fn new(identity: Identity) -> Self {
        Dev {
            identity,
            trusted_cert: None,
            last_address: None,
            link: None,
            pair: Pair::unpaired(),
            data: DeviceData::default(),
            last_dial: None,
            last_seen: None,
            cache_dirty: false,
            sftp_waiters: Vec::new(),
            photos_wanted: 0,
            asked_to_start_over: false,
            letting_go_until: None,
        }
    }

    fn connected(&self) -> bool {
        self.link.is_some()
    }

    fn link(&self) -> Result<&LinkHandle> {
        self.link
            .as_ref()
            .ok_or_else(|| Error::NotConnected(self.identity.device_id.clone()))
    }
}

struct Inner {
    config: Config,
    identity: Identity,
    cert: LocalCert,
    tls: TlsContext,
    store: Store,
    cache: Cache,
    devices: Mutex<HashMap<String, Dev>>,
    events: broadcast::Sender<Event>,
    next_gen: AtomicU64,
    discovery_recent: Mutex<HashMap<String, Instant>>,
    udp: Arc<UdpSocket>,
    /// False while another app (KDE Connect, Valent) holds UDP 1716; retried every tick.
    listening: AtomicBool,
    announce_now: tokio::sync::Notify,
    /// Something became pending (see `TICK`): the maintenance loop goes back to its short tick.
    maintenance_due: tokio::sync::Notify,
}

#[derive(Clone)]
pub struct Service {
    inner: Arc<Inner>,
}

/// Where one phone's contact pictures live; None for an id that could escape the folder.
fn contact_photo_dir(config: &Config, id: &str) -> Option<PathBuf> {
    identity::is_valid_device_id(id).then(|| config.data_dir.join("contact-photos").join(id))
}

/// Writes the pictures not on disk yet and deletes the ones no contact uses any more.
fn save_contact_photos(
    dir: &Path,
    new: &[(String, Vec<u8>)],
    keep: &std::collections::HashSet<String>,
) -> Result<()> {
    // One save at a time: each one's cleanup would delete another's half-written pictures.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    if new.is_empty() && !dir.exists() {
        return Ok(());
    }
    std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
        .create(dir)?;
    for (name, bytes) in new {
        let path = dir.join(name);
        if keep.contains(name) && !path.exists() {
            // In one step: a picture torn by a crash would be kept, since only missing ones are written.
            crate::cert::write_atomic_private(&path, bytes)?;
        }
    }
    for entry in std::fs::read_dir(dir)?.flatten() {
        if !keep.contains(entry.file_name().to_string_lossy().as_ref()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn now_secs() -> i64 {
    crate::packet::now_millis() / 1000
}

impl Service {
    pub async fn start(config: Config) -> Result<Service> {
        std::fs::create_dir_all(&config.data_dir)?;
        let device_id = load_or_create_id(&config.data_dir)?;
        let cert = LocalCert::load_or_create(&config.data_dir, &device_id)?;
        let tls = TlsContext::new(&cert)?;

        let (listener, tcp_port) = bind_tcp().await?;
        let (udp, udp_listening) = match discovery::bind() {
            Ok(s) => (Arc::new(s), true),
            Err(e) => {
                warn!("UDP {UDP_PORT} is busy ({e}); is KDE Connect or Valent running? Announcing only.");
                (Arc::new(discovery::bind_send_only().await?), false)
            }
        };

        let (incoming_capabilities, outgoing_capabilities) =
            plugins::capabilities_without(&config.features_off);
        let identity = Identity {
            device_id,
            device_name: identity::sanitize_name(&config.device_name),
            device_type: config.device_type.clone(),
            protocol_version: PROTOCOL_VERSION,
            incoming_capabilities,
            outgoing_capabilities,
            tcp_port: Some(tcp_port),
        };
        info!("device id {} on tcp {tcp_port}", identity.device_id);

        let store = Store::new(config.data_dir.join("devices"));
        let mut devices = HashMap::new();
        let cache = Cache::new(config.data_dir.join("cache"));
        for t in store.load_all() {
            let mut data = DeviceData::default();
            if let Some(snap) = cache.load(&t.identity.device_id) {
                snap.restore(&mut data);
            }
            if config.features_off.contains(&plugins::Feature::Messages) {
                // Not shown while Messages is off; the next cache write leaves them out.
                data.threads.clear();
            }
            let last_address = t.last_address.as_deref().and_then(|a| a.parse().ok());
            devices.insert(
                t.identity.device_id.clone(),
                Dev {
                    trusted_cert: t.cert_der(),
                    last_address,
                    pair: Pair::Paired,
                    data,
                    last_seen: t.last_seen,
                    ..Dev::new(t.identity)
                },
            );
        }

        let (events, _) = broadcast::channel(1024);
        let inner = Arc::new(Inner {
            config,
            identity,
            cert,
            tls,
            store,
            cache,
            devices: Mutex::new(devices),
            events,
            next_gen: AtomicU64::new(1),
            discovery_recent: Mutex::new(HashMap::new()),
            udp: udp.clone(),
            listening: AtomicBool::new(udp_listening),
            announce_now: tokio::sync::Notify::new(),
            maintenance_due: tokio::sync::Notify::new(),
        });

        tokio::spawn(accept_loop(inner.clone(), listener));
        if inner.config.mdns && !discovery::isolated() {
            tokio::spawn(mdns_loop(inner.clone()));
        }
        if udp_listening {
            tokio::spawn(udp_loop(inner.clone(), udp));
        }
        tokio::spawn(maintenance_loop(inner.clone()));
        Ok(Service { inner })
    }

    pub fn identity(&self) -> &Identity {
        &self.inner.identity
    }

    /// Whether a feature is on (Settings > Features); off ones are fixed until the service restarts.
    pub fn feature_on(&self, f: plugins::Feature) -> bool {
        !self.inner.config.features_off.contains(&f)
    }

    /// False while another KDE Connect app on this computer holds the discovery port, so phones
    /// may connect to it instead of us.
    pub fn discovery_listening(&self) -> bool {
        self.inner.listening.load(Ordering::Relaxed)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// Announce now, e.g. after the network changed or the computer woke up.
    pub fn refresh(&self) {
        self.inner.announce_now.notify_one();
    }

    /// Reaches a device by address: announces to it and also dials it directly, because on VPNs
    /// and NATed setups the device may hear us but be unable to connect back.
    pub fn add_manual_address(&self, addr: SocketAddr) {
        let inner = self.inner.clone();
        tokio::spawn(async move {
            let _ = inner
                .udp
                .send_to(&inner.identity.to_packet().to_line(), addr)
                .await;
            match link::connect(addr, &inner.identity, &inner.tls).await {
                Ok(l) => inner.on_link_at(l, Some(addr)),
                Err(e) => debug!("direct connect to {addr} failed: {e}"),
            }
        });
    }

    pub fn devices(&self) -> Vec<DeviceSummary> {
        let devs = self.inner.lock();
        let mut v: Vec<_> = devs.values().map(|d| self.inner.summary(d)).collect();
        v.sort_by(|a, b| b.connected.cmp(&a.connected).then(a.name.cmp(&b.name)));
        v
    }

    pub fn data_dir(&self) -> &Path {
        &self.inner.config.data_dir
    }

    /// Our certificate (DER) and TLS settings, for Tether's own connections that present the same
    /// identity (Tether Screen, see `screen`).
    pub fn cert_der(&self) -> &[u8] {
        &self.inner.cert.cert_der
    }

    pub fn tls(&self) -> &TlsContext {
        &self.inner.tls
    }

    pub fn key_pem(&self) -> String {
        self.inner.cert.key_pem()
    }

    /// The phone's last battery report, without copying the rest of its data (texts, contacts).
    pub fn battery(&self, id: &str) -> Option<plugins::Battery> {
        self.inner
            .lock()
            .get(id)
            .and_then(|d| d.data.battery.clone())
    }

    pub fn device_data(&self, id: &str) -> Result<DeviceData> {
        let devs = self.inner.lock();
        devs.get(id)
            .map(|d| {
                let mut data = d.data.clone();
                data.incoming_capabilities = d.identity.incoming_capabilities.clone();
                data.outgoing_capabilities = d.identity.outgoing_capabilities.clone();
                data.readiness = crate::readiness::phone_readiness(&d.identity);
                data
            })
            .ok_or_else(|| Error::UnknownDevice(id.into()))
    }

    pub fn threads(&self, id: &str) -> Result<Vec<sms::Message>> {
        let devs = self.inner.lock();
        let d = devs
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        Ok(sms::thread_heads(&d.data))
    }

    pub fn thread(&self, id: &str, thread_id: i64) -> Result<Vec<sms::Message>> {
        let devs = self.inner.lock();
        let d = devs
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        Ok(sms::thread(&d.data, thread_id))
    }

    pub fn thread_glances(&self, id: &str) -> Result<Vec<sms::Glance>> {
        let devs = self.inner.lock();
        let d = devs
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        Ok(sms::glances(&d.data))
    }

    pub fn search_messages(
        &self,
        id: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<sms::Message>> {
        let devs = self.inner.lock();
        let d = devs
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        Ok(sms::search(&d.data, query, limit))
    }

    /// The folder of `contacts`' picture files for this phone.
    pub fn contact_photo_dir(&self, id: &str) -> Option<PathBuf> {
        contact_photo_dir(&self.inner.config, id)
    }

    pub fn contacts(&self, id: &str) -> Result<Vec<(String, String, Option<String>)>> {
        let devs = self.inner.lock();
        let d = devs
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        Ok(d.data.contacts.all())
    }

    /// A call that went through this computer (Bluetooth) is over: it goes into the history of
    /// every connected phone, merged with the phone's own report of it when there is one.
    pub fn record_call(&self, rec: plugins::telephony::CallRecord) {
        let mut devs = self.inner.lock();
        for d in devs
            .values_mut()
            .filter(|d| matches!(d.pair, Pair::Paired) && d.link.is_some())
        {
            plugins::telephony::log_call(&mut d.data.call_log, rec.clone());
            d.cache_dirty = true;
            self.inner.maintenance_due.notify_one();
            self.inner.emit(Event::Update {
                device_id: d.identity.device_id.clone(),
                update: Update::CallLog {
                    calls: d.data.call_log.clone(),
                },
            });
        }
    }

    pub fn contact_name(&self, id: &str, number: &str) -> Option<String> {
        let devs = self.inner.lock();
        devs.get(id).and_then(|d| d.data.contacts.name_for(number))
    }

    pub fn pair(&self, id: &str) -> Result<()> {
        let ts = now_secs();
        let mut devs = self.inner.lock();
        let d = devs
            .get_mut(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        if matches!(d.pair, Pair::Paired) {
            return Ok(());
        }
        // kdeconnect-kde pairinghandler.cpp / kdeconnect-android PairingHandler.kt
        // `requestPairing`: the phone already asked, so this is an accept. A request of our own
        // would pair the phone (it is waiting for any pair:true) while we kept waiting for an
        // answer it never sends, then time out and unpair it again.
        if matches!(d.pair, Pair::RequestedByPeer { .. }) {
            drop(devs);
            return self.accept_pair(id);
        }
        queue_packet(
            &d.link()?.tx,
            id,
            Packet::new(PAIR, json!({"pair": true, "timestamp": ts})),
        )?;
        d.pair = Pair::RequestedByUs {
            ts,
            at: Instant::now(),
        };
        self.inner.maintenance_due.notify_one();
        let s = self.inner.summary(d);
        drop(devs);
        self.inner.emit(Event::Device(s));
        Ok(())
    }

    pub fn accept_pair(&self, id: &str) -> Result<()> {
        let mut devs = self.inner.lock();
        let d = devs
            .get_mut(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        if !matches!(d.pair, Pair::RequestedByPeer { .. }) {
            return Err(Error::Protocol(
                "no pairing request from this device".into(),
            ));
        }
        queue_packet(&d.link()?.tx, id, Packet::new(PAIR, json!({"pair": true})))?;
        self.inner.become_paired(d);
        let s = self.inner.summary(d);
        drop(devs);
        self.inner.emit(Event::Device(s));
        Ok(())
    }

    pub fn reject_pair(&self, id: &str) -> Result<()> {
        self.unpair(id)
    }

    pub fn unpair(&self, id: &str) -> Result<()> {
        let mut devs = self.inner.lock();
        let d = devs
            .get_mut(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        if let Some(l) = &d.link {
            let _ = l.tx.try_send(Packet::new(PAIR, json!({"pair": false})));
        }
        self.inner.become_unpaired(d);
        let s = self.inner.summary(d);
        let gone = d.link.is_none();
        if gone {
            devs.remove(id);
        }
        drop(devs);
        self.inner.emit(Event::Device(s));
        Ok(())
    }

    /// A picture message's full file: the cached copy if there is one, otherwise asks the phone
    /// and returns None; an `Attachment` update follows when it arrives.
    pub fn sms_attachment(
        &self,
        id: &str,
        part_id: i64,
        unique_identifier: &str,
    ) -> Result<Option<PathBuf>> {
        let path = self.inner.attachment_file(unique_identifier);
        if path.exists() {
            return Ok(Some(path));
        }
        self.send(id, sms::request_attachment(part_id, unique_identifier))?;
        Ok(None)
    }

    /// Copies a downloaded picture message into the downloads folder; returns where it went.
    pub fn save_attachment(&self, unique_identifier: &str) -> Result<PathBuf> {
        let from = self.inner.attachment_file(unique_identifier);
        self.save_to_downloads(&from, unique_identifier)
    }

    /// Copies `from` into the downloads folder as `name` (made safe and unique).
    pub fn save_to_downloads(&self, from: &Path, name: &str) -> Result<PathBuf> {
        let dir = &self.inner.config.downloads_dir;
        std::fs::create_dir_all(dir)?;
        let to = reserve_path(dir, &safe_file_name(name))?;
        if let Err(e) = std::fs::copy(from, &to) {
            let _ = std::fs::remove_file(&to);
            return Err(e.into());
        }
        Ok(to)
    }

    /// Sends a packet to a paired, connected device.
    pub fn send(&self, id: &str, p: Packet) -> Result<()> {
        let devs = self.inner.lock();
        let d = devs
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?;
        if !matches!(d.pair, Pair::Paired) {
            return Err(Error::NotPaired(id.into()));
        }
        let l = d.link()?;
        if let Some(f) = plugins::off_outgoing(&self.inner.config.features_off, &p.kind) {
            return Err(Error::FeatureOff(f.label()));
        }
        if !accepts(&d.identity, &p.kind) {
            return Err(Error::Unsupported(p.kind));
        }
        queue_packet(&l.tx, id, p)
    }

    /// Asks the phone to open its camera; the picture arrives as `Update::PhotoTaken`. Only phones
    /// that list `kdeconnect.photo.request` can do it (newer Android releases dropped it).
    pub fn take_photo(&self, id: &str) -> Result<()> {
        let supported = self
            .inner
            .lock()
            .get(id)
            .ok_or_else(|| Error::UnknownDevice(id.into()))?
            .identity
            .incoming_capabilities
            .iter()
            .any(|c| c == plugins::photo::REQUEST);
        if !supported {
            return Err(Error::Protocol(
                "this phone's KDE Connect app can't take photos for the computer".into(),
            ));
        }
        self.send(id, plugins::photo::request())?;
        // The user needs seconds to take the picture, so counting after the send is safe. Capped
        // so a phone that never answers can't let pictures in forever.
        if let Some(d) = self.inner.lock().get_mut(id) {
            d.photos_wanted = (d.photos_wanted + 1).min(3);
        }
        Ok(())
    }

    /// Asks the phone to start its file server and returns how to log in. Fails with the phone's
    /// own message, or `Timeout` when the phone doesn't answer (file access turned off there).
    pub async fn sftp_login(&self, id: &str) -> Result<sftp::Login> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut devs = self.inner.lock();
            let d = devs
                .get_mut(id)
                .ok_or_else(|| Error::UnknownDevice(id.into()))?;
            // Callers that timed out (file access off on the phone) or couldn't send are gone;
            // without this every Photos page refresh would leave one behind until the phone answers.
            d.sftp_waiters.retain(|w| !w.is_closed());
            d.sftp_waiters.push(tx);
        }
        self.send(id, sftp::request())?;
        match tokio::time::timeout(Duration::from_secs(15), rx).await? {
            Ok(Ok(login)) => Ok(login),
            Ok(Err(msg)) => Err(Error::Protocol(msg)),
            Err(_) => Err(Error::NotConnected(id.into())),
        }
    }

    /// Send any protocol payload using the paired link's certificate.
    pub async fn send_payload(&self, id: &str, packet: Packet, path: &Path) -> Result<u64> {
        self.send_payload_progress(id, packet, path, |_| {}).await
    }

    async fn send_payload_progress(
        &self,
        id: &str,
        mut packet: Packet,
        path: &Path,
        progress: impl FnMut(u64),
    ) -> Result<u64> {
        let file = tokio::fs::File::open(path).await?;
        let size = file.metadata().await?.len();
        let cert = {
            let devs = self.inner.lock();
            let d = devs
                .get(id)
                .ok_or_else(|| Error::UnknownDevice(id.into()))?;
            d.link
                .as_ref()
                .map(|l| l.cert.clone())
                .ok_or_else(|| Error::NotConnected(id.into()))?
        };
        packet.payload_size = Some(size as i64);
        // An empty file has no payload connection, as in kdeconnect-android and kdeconnect-kde
        // (`hasPayload` is `payloadSize != 0`). With transfer info, kdeconnect-kde connects, waits
        // for bytes that never come, and every file queued behind it in that share is never saved.
        if size == 0 {
            self.send(id, packet)?;
            return Ok(0);
        }
        let (listener, port) = payload::bind_payload_listener().await?;
        packet.payload_transfer_info = Some(
            json!({"port": port})
                .as_object()
                .cloned()
                .unwrap_or_default(),
        );
        self.send(id, packet)?;
        payload::serve_with_progress(listener, &self.inner.tls, &cert, file, progress).await
    }

    pub async fn share_files(&self, id: &str, paths: &[PathBuf]) -> Result<u64> {
        let mut total = 0u64;
        for path in paths {
            total = total.saturating_add(tokio::fs::metadata(path).await?.len());
        }
        // The batch total is only a progress hint. KDE desktops (26.08) don't list
        // share.request.update among the packets they take, so skip it there rather than fail.
        match self.send(id, plugins::share_batch(paths.len(), total)) {
            Err(Error::Unsupported(_)) => {}
            other => other?,
        }
        let mut sent = 0;
        for path in paths {
            sent += self.share_file_batch(id, path, paths.len(), total).await?;
        }
        Ok(sent)
    }

    /// Sends a file. Resolves once the phone has finished downloading it.
    pub async fn share_file(&self, id: &str, path: &Path) -> Result<u64> {
        self.share_files(id, &[path.to_path_buf()]).await
    }

    async fn share_file_batch(
        &self,
        id: &str,
        path: &Path,
        count: usize,
        total: u64,
    ) -> Result<u64> {
        let size = tokio::fs::metadata(path).await?.len();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let progress = |bytes| {
            self.inner.emit(Event::Update {
                device_id: id.into(),
                update: Update::TransferProgress {
                    name: name.clone(),
                    sending: true,
                    bytes,
                    total: size as i64,
                    number_of_files: count as i64,
                    total_payload_size: total as i64,
                },
            })
        };
        progress(0);
        let p = plugins::share_file_packet(&name, count, total);
        let mut last = std::time::Instant::now();
        match self
            .send_payload_progress(id, p, path, |bytes| {
                if last.elapsed() >= Duration::from_millis(150) || bytes == size {
                    last = std::time::Instant::now();
                    progress(bytes);
                }
            })
            .await
        {
            Ok(n) => {
                progress(n);
                Ok(n)
            }
            Err(e) => {
                self.inner.emit(Event::Update {
                    device_id: id.into(),
                    update: Update::TransferFailed {
                        name,
                        reason: e.to_string(),
                    },
                });
                Err(e)
            }
        }
    }
}

impl Inner {
    /// The peer takes this packet type and its feature isn't turned off here.
    fn may_send(&self, peer: &Identity, kind: &str) -> bool {
        accepts(peer, kind) && plugins::off_outgoing(&self.config.features_off, kind).is_none()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Dev>> {
        // A poisoned lock only means a panic elsewhere; the map itself is still usable.
        self.devices.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    fn summary(&self, d: &Dev) -> DeviceSummary {
        let (pair, ts) = match d.pair {
            Pair::Unpaired { .. } => (PairState::Unpaired, None),
            Pair::RequestedByUs { ts, .. } => (PairState::RequestedByUs, Some(ts)),
            Pair::RequestedByPeer { ts, .. } => (PairState::RequestedByPeer, Some(ts)),
            Pair::Paired => (PairState::Paired, None),
        };
        let verification_key = ts
            .and_then(|ts| cert::verification_key(&self.cert.cert_der, &d.link.as_ref()?.cert, ts));
        DeviceSummary {
            incoming_capabilities: d.identity.incoming_capabilities.clone(),
            outgoing_capabilities: d.identity.outgoing_capabilities.clone(),
            readiness: crate::readiness::phone_readiness(&d.identity),
            last_seen: d.last_seen,
            id: d.identity.device_id.clone(),
            name: d.identity.device_name.clone(),
            kind: d.identity.device_type.clone(),
            pair,
            connected: d.link.is_some(),
            address: d.link.as_ref().map(|l| l.addr.ip().to_string()),
            verification_key,
        }
    }

    fn request_initial_state(&self, peer: &Identity, link: &LinkHandle) {
        for packet in plugins::on_connected() {
            if self.may_send(peer, &packet.kind) {
                if let Err(e) = queue_packet(&link.tx, &peer.device_id, packet) {
                    debug!("could not request initial state: {e}");
                    break;
                }
            }
        }
    }

    fn become_paired(&self, d: &mut Dev) {
        d.pair = Pair::Paired;
        if let Some(l) = &d.link {
            d.trusted_cert = Some(l.cert.clone());
            self.request_initial_state(&d.identity, l);
        }
        self.persist(d);
    }

    fn become_unpaired(&self, d: &mut Dev) {
        d.pair = Pair::unpaired();
        d.trusted_cert = None;
        d.data = DeviceData::default();
        if let Err(e) = self.store.remove(&d.identity.device_id) {
            warn!("could not forget device: {e}");
        }
        d.cache_dirty = false;
        if let Err(e) = self.cache.remove(&d.identity.device_id) {
            warn!("could not delete cached texts: {e}");
        }
        if let Some(dir) = contact_photo_dir(&self.config, &d.identity.device_id) {
            if let Err(e) = std::fs::remove_dir_all(&dir) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    warn!("could not delete contact pictures: {e}");
                }
            }
        }
    }

    fn persist(&self, d: &Dev) {
        let Some(cert) = &d.trusted_cert else { return };
        let t = TrustedDevice {
            identity: d.identity.clone(),
            certificate: hex::encode(cert),
            last_address: d.last_address.map(|a| a.to_string()),
            last_seen: d.last_seen,
        };
        if let Err(e) = self.store.save(&t) {
            warn!("could not save device: {e}");
        }
    }

    fn on_link(self: &Arc<Self>, link: Link) {
        self.on_link_at(link, None)
    }

    /// `dialed` is the address we connected to; it beats the announced port when they differ
    /// (port forwarding, containers), so redials go to the address that actually worked.
    fn on_link_at(self: &Arc<Self>, link: Link, dialed: Option<SocketAddr>) {
        let Link {
            peer,
            peer_cert,
            addr,
            stream,
        } = link;
        let id = peer.device_id.clone();
        if id == self.identity.device_id {
            return;
        }
        let gen = self.next_gen.fetch_add(1, Ordering::Relaxed);
        let mut devs = self.lock();
        if let Some(d) = devs.get_mut(&id) {
            if let Some(trusted) = &d.trusted_cert {
                if *trusted != peer_cert {
                    // Someone else is using this id, or the phone was reset. Never silently re-trust.
                    warn!(
                        "{} presented a different certificate than at pairing; refusing",
                        d.identity.device_name
                    );
                    return;
                }
            }
            // kdeconnect-kde lanlinkprovider.cpp `addLink` and kdeconnect-android
            // LanLinkProvider.kt `addOrUpdateLink`: while a link is up, a new connection for the
            // same id must bring the same certificate, or it is closed and the live link kept.
            // Otherwise anyone on the network could knock an unpaired phone off, or slip their
            // certificate under a pairing whose code was checked against the real one.
            if d.link.as_ref().is_some_and(|l| l.cert != peer_cert) {
                warn!(
                    "a second connection for {} came with another certificate; refusing it",
                    d.identity.device_name
                );
                return;
            }
        } else if devs
            .values()
            .filter(|d| !matches!(d.pair, Pair::Paired) && d.link.is_some())
            .count()
            >= MAX_UNPAIRED_LINKS
        {
            // Bound open sockets and tasks even between idle sweeps.
            warn!("too many unpaired devices connected; refusing another");
            return;
        }

        let (rd, mut wr) = tokio::io::split(stream);
        let (tx, mut rx) = mpsc::channel::<Packet>(256);
        let writer = tokio::spawn({
            let inner = self.clone();
            let id = id.clone();
            async move {
                while let Some(p) = rx.recv().await {
                    if let Err(e) = link::write_packet(&mut wr, &p).await {
                        debug!("write failed: {e}");
                        break;
                    }
                }
                inner.link_lost(&id, gen);
            }
        });
        let reader = tokio::spawn({
            let inner = self.clone();
            let id = id.clone();
            async move {
                let mut rd = tokio::io::BufReader::new(rd);
                loop {
                    match link::read_line(&mut rd).await {
                        Ok(Some(line)) => match Packet::from_line(&line) {
                            Ok(p) => inner.on_packet(&id, gen, p),
                            Err(e) => debug!("skipping malformed packet: {e}"),
                        },
                        Ok(None) => break,
                        Err(e) => {
                            debug!("read failed: {e}");
                            break;
                        }
                    }
                }
                inner.link_lost(&id, gen);
            }
        });
        let handle = LinkHandle {
            gen,
            tx,
            addr,
            cert: peer_cert,
            tasks: [writer, reader],
        };

        let tcp_addr = dialed.or_else(|| {
            peer.tcp_port
                .filter(|p| (MIN_TCP_PORT..=MAX_TCP_PORT).contains(p))
                .map(|p| SocketAddr::new(addr.ip(), p))
        });
        let d = devs
            .entry(id.clone())
            .or_insert_with(|| Dev::new(peer.clone()));
        // A phone that dialed us sends no `tcpPort` (kdeconnect-android puts it only in the UDP
        // broadcast, `LanLinkProvider.kt` `broadcastUdpIdentityPacket`), so `tcp_addr` was empty
        // and no address was ever saved: after a restart the only way back was one broadcast,
        // and a lost one cost 15 s or more. Keep its address with the port we last knew, or the
        // port the phone listens on first.
        let tcp_addr = tcp_addr.unwrap_or_else(|| {
            let port = d
                .last_address
                .filter(|a| a.ip() == addr.ip())
                .map_or(MIN_TCP_PORT, |a| a.port());
            SocketAddr::new(addr.ip(), port)
        });
        d.identity = peer;
        d.last_seen = Some(crate::packet::now_millis());
        d.last_address = Some(tcp_addr);
        let paired = matches!(d.pair, Pair::Paired);
        if paired {
            self.request_initial_state(&d.identity, &handle);
        }
        // Replacing drops the old link, which closes it.
        d.link = Some(handle);
        if paired {
            self.persist(d);
        }
        let check_fresh = paired && self.expects_battery(d);
        info!("connected to {}", d.identity.device_name);
        let s = self.summary(d);
        drop(devs);
        self.emit(Event::Device(s));
        if check_fresh {
            let inner = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(fresh_link_wait()).await;
                inner.start_over_if_silent(&id, gen);
            });
        }
    }

    /// We have no battery for a phone that sends one, and haven't asked it to start over yet.
    /// Desktops are left out: one without a battery never sends it.
    fn expects_battery(&self, d: &Dev) -> bool {
        let sends = &d.identity.outgoing_capabilities;
        !d.asked_to_start_over
            && d.data.battery.is_none()
            && matches!(d.identity.device_type.as_str(), "phone" | "tablet")
            && (sends.is_empty() || sends.iter().any(|c| c == plugins::BATTERY))
    }

    /// A phone that took a new connection as a replacement for one it still had (after this
    /// service restarted, or the computer rebooted or crashed) keeps its plugins running and never
    /// sends the battery and signal we lost (see `PHONE_LETS_GO`). There is no packet that asks for
    /// them, so close the connection, give the phone time to let the computer go, and connect
    /// again: then it starts its plugins and sends everything, notifications included.
    fn start_over_if_silent(self: &Arc<Self>, id: &str, gen: u64) {
        let mut devs = self.lock();
        let Some(d) = devs.get_mut(id) else { return };
        if d.link.as_ref().map(|l| l.gen) != Some(gen) || !self.expects_battery(d) {
            return;
        }
        info!(
            "{} sent nothing on its own; reconnecting so it sends its battery and signal",
            d.identity.device_name
        );
        d.asked_to_start_over = true;
        // Dropping the link closes it. Its tasks are aborted, so `link_lost` (which would
        // announce at once, inside the phone's grace period) doesn't run.
        d.link = None;
        // Neither `tick` nor a timed announcement may reach the phone before it has let go; the
        // redial below does it after the wait.
        let lets_go = phone_lets_go();
        d.last_dial = Some(Instant::now());
        d.letting_go_until = Some(Instant::now() + lets_go);
        let addr = d.last_address;
        let s = self.summary(d);
        let media = clear_live_state(d);
        drop(devs);
        self.emit(Event::Device(s));
        self.emit(Event::Update {
            device_id: id.to_string(),
            update: media,
        });
        let inner = self.clone();
        let target = id.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(lets_go).await;
            inner.announce_now.notify_one();
            if let Some(addr) = addr {
                inner.redial(addr, target, QUICK_TRIES).await;
            }
        });
    }

    fn link_lost(&self, id: &str, gen: u64) {
        let mut devs = self.lock();
        let Some(d) = devs.get_mut(id) else { return };
        if d.link.as_ref().map(|l| l.gen) != Some(gen) {
            return; // an older link; a newer one already replaced it
        }
        d.last_seen = Some(crate::packet::now_millis());
        d.data.keyboard_active = None;
        d.link = None;
        self.persist(d);
        // Redial on the next tick rather than waiting out the redial interval.
        d.last_dial = None;
        if !matches!(d.pair, Pair::Paired) {
            let s = DeviceSummary {
                connected: false,
                ..self.summary(d)
            };
            devs.remove(id);
            drop(devs);
            self.emit(Event::Device(s));
            return;
        }
        info!("lost {}", d.identity.device_name);
        let s = self.summary(d);
        let media = clear_live_state(d);
        drop(devs);
        self.emit(Event::Device(s));
        self.emit(Event::Update {
            device_id: id.to_string(),
            update: media,
        });
        self.announce_now.notify_one();
    }

    fn on_packet(self: &Arc<Self>, id: &str, gen: u64, p: Packet) {
        let mut devs = self.lock();
        let Some(d) = devs.get_mut(id) else { return };
        if d.link.as_ref().map(|l| l.gen) != Some(gen) {
            return;
        }
        if p.kind == PAIR {
            self.on_pair_packet(d, &p);
            let s = self.summary(d);
            drop(devs);
            self.emit(Event::Device(s));
            return;
        }
        if !matches!(d.pair, Pair::Paired) {
            // kdeconnect-kde:core/device.cpp `privateReceivedPacket` and kdeconnect-android
            // Device.kt `onPacketReceived` call `unpair()`: the packet is dropped, the peer is told
            // we are not paired, and a pairing in progress here is cancelled with it. Keeping ours
            // would let a later accept send pair:true to a phone that has just been told no.
            debug!("dropping {} from unpaired device", p.kind);
            if let Some(l) = &d.link {
                let _ = l.tx.try_send(Packet::new(PAIR, json!({"pair": false})));
            }
            if !matches!(d.pair, Pair::Unpaired { .. }) {
                d.pair = Pair::unpaired();
                let s = self.summary(d);
                drop(devs);
                self.emit(Event::Device(s));
            }
            return;
        }

        if let Some(f) = plugins::off_incoming(&self.config.features_off, &p.kind) {
            // A phone that ignores our capabilities: nothing of a turned-off feature is kept.
            debug!("dropping {} ({} is off)", p.kind, f.label());
            return;
        }
        if p.kind == plugins::mpris::REQUEST || p.kind == plugins::notification::REQUEST {
            drop(devs);
            self.emit(Event::Update {
                device_id: id.into(),
                update: Update::DesktopRequest { packet: p },
            });
            return;
        }
        if p.kind == plugins::SHARE_UPDATE {
            d.data.share_count = p.i64("numberOfFiles");
            d.data.share_total = p.i64("totalPayloadSize");
            self.emit(Event::Update {
                device_id: id.into(),
                update: Update::TransferProgress {
                    name: String::new(),
                    sending: false,
                    bytes: 0,
                    total: 0,
                    number_of_files: p.i64("numberOfFiles").unwrap_or(1),
                    total_payload_size: p.i64("totalPayloadSize").unwrap_or(-1),
                },
            });
            return;
        }
        let Some(link) = d.link.as_ref() else { return };
        let (addr, cert) = (link.addr, link.cert.clone());

        if p.kind == sftp::SFTP {
            if let Some(answer) = sftp::parse(&p) {
                for w in d.sftp_waiters.drain(..) {
                    let _ = w.send(answer.clone());
                }
            }
            return;
        }

        if plugins::photo::is_cancel(&p) {
            if d.photos_wanted > 0 {
                d.photos_wanted -= 1;
                drop(devs);
                self.emit(Event::Update {
                    device_id: id.into(),
                    update: Update::PhotoCancelled,
                });
            }
            return;
        }

        // kdeconnect-kde networkpacket.h `hasPayload` is `payloadSize != 0`: an empty file comes
        // as a share.request with a filename and no payload at all.
        if p.kind == plugins::SHARE
            && p.payload_port().is_none()
            && p.payload_size.unwrap_or(0) == 0
        {
            if let Some(name) = p.str("filename") {
                tokio::spawn(
                    self.clone().receive_file(
                        id.to_string(),
                        None,
                        cert,
                        0,
                        IncomingShare {
                            name: name.to_string(),
                            open: p.bool("open").unwrap_or(false),
                            count: p
                                .i64("numberOfFiles")
                                .or(d.data.share_count)
                                .unwrap_or(1)
                                .max(1),
                            total: p
                                .i64("totalPayloadSize")
                                .or(d.data.share_total)
                                .unwrap_or(0),
                            photo: false,
                        },
                    ),
                );
                return;
            }
        }

        // Payload-bearing packets need the network; start the transfer outside the lock.
        if let Some(port) = p.payload_port() {
            let size = p.payload_size.unwrap_or(-1);
            let target = SocketAddr::new(addr.ip(), port);
            match p.kind.as_str() {
                plugins::SHARE => {
                    let name = p.str("filename").unwrap_or("file").to_string();
                    let open = p.bool("open").unwrap_or(false);
                    let count = p
                        .i64("numberOfFiles")
                        .or(d.data.share_count)
                        .unwrap_or(1)
                        .max(1);
                    let total = p
                        .i64("totalPayloadSize")
                        .or(d.data.share_total)
                        .unwrap_or(size);
                    self.emit(Event::Update {
                        device_id: id.into(),
                        update: Update::TransferProgress {
                            name: name.clone(),
                            sending: false,
                            bytes: 0,
                            total: size,
                            number_of_files: count,
                            total_payload_size: total,
                        },
                    });
                    tokio::spawn(self.clone().receive_file(
                        id.to_string(),
                        Some(target),
                        cert,
                        size,
                        IncomingShare {
                            name,
                            open,
                            count,
                            total,
                            photo: false,
                        },
                    ));
                    return;
                }
                plugins::photo::PHOTO => {
                    // Like kdeconnect-kde's photo plugin: a picture nobody asked for is dropped.
                    if d.photos_wanted == 0 {
                        return;
                    }
                    d.photos_wanted -= 1;
                    tokio::spawn(self.clone().receive_file(
                        id.to_string(),
                        Some(target),
                        cert,
                        size,
                        IncomingShare {
                            name: plugins::photo::file_name(&p),
                            open: false,
                            count: 1,
                            total: size,
                            photo: true,
                        },
                    ));
                    return;
                }
                plugins::sms::ATTACHMENT_FILE => {
                    if let Some(name) = p.str("filename") {
                        tokio::spawn(self.clone().receive_attachment(
                            id.to_string(),
                            name.to_string(),
                            target,
                            cert,
                            size,
                        ));
                    }
                    return;
                }
                plugins::mpris::MPRIS if p.bool("transferringAlbumArt") == Some(true) => {
                    if let (Some(player), Some(url)) = (p.str("player"), p.str("albumArtUrl")) {
                        tokio::spawn(self.clone().receive_art(
                            id.to_string(),
                            player.to_string(),
                            url.to_string(),
                            target,
                            cert,
                            size,
                        ));
                    }
                    return;
                }
                plugins::notification::NOTIFICATION => {
                    if let Some(hash) = p.str("payloadHash").filter(|h| is_safe_name(h)) {
                        let path = self
                            .config
                            .data_dir
                            .join("icons")
                            .join(format!("{hash}.png"));
                        if !path.exists() {
                            tokio::spawn(self.clone().receive_icon(
                                id.to_string(),
                                p.str("id").unwrap_or("").to_string(),
                                target,
                                cert,
                                size,
                                path,
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        let mut out = plugins::handle(&mut d.data, &p);
        // Contact pictures are written once the lock is released; packets from one phone are
        // handled in order, so a later card list never prunes a picture an earlier one wrote.
        let photos = (p.kind == plugins::contacts::RESPONSE_VCARDS
            || p.kind == plugins::contacts::RESPONSE_UIDS)
            .then(|| {
                (
                    std::mem::take(&mut out.contact_photos),
                    d.data.contacts.photo_files(),
                )
            });
        // A uid list can forget deleted contacts, so it changes the cache as much as new cards.
        if p.kind == plugins::sms::MESSAGES
            || p.kind == plugins::contacts::RESPONSE_VCARDS
            || p.kind == plugins::contacts::RESPONSE_UIDS
            || out
                .updates
                .iter()
                .any(|u| matches!(u, Update::CallLog { .. }))
        {
            d.cache_dirty = true;
            self.maintenance_due.notify_one();
        }
        // Fill in icons we already have on disk.
        if p.kind == plugins::notification::NOTIFICATION {
            if let Some(n) = p
                .str("id")
                .and_then(|nid| d.data.notifications.get_mut(nid))
            {
                if let Some(hash) = n.icon_hash.as_deref().filter(|h| is_safe_name(h)) {
                    let path = self
                        .config
                        .data_dir
                        .join("icons")
                        .join(format!("{hash}.png"));
                    if path.exists() {
                        n.icon_path = Some(path.to_string_lossy().into());
                    }
                }
            }
        }
        if let Some(l) = &d.link {
            for r in out
                .replies
                .into_iter()
                .filter(|r| self.may_send(&d.identity, &r.kind))
            {
                let _ = l.tx.try_send(r);
            }
        }
        let mut updates = out.updates;
        if p.kind == plugins::mpris::MPRIS && self.fill_art(d) {
            for u in &mut updates {
                if let Update::Media { .. } = u {
                    *u = plugins::mpris::media_update(&d.data.media);
                }
            }
        }
        if p.kind == plugins::notification::NOTIFICATION {
            // Re-read so the update carries the icon path filled in above.
            if let Some(n) = p.str("id").and_then(|nid| d.data.notifications.get(nid)) {
                for u in &mut updates {
                    if let Update::Notification(x) = u {
                        *x = n.clone();
                    }
                }
            }
        }
        // Emitted before the lock is released: an update built from the state read above must not
        // reach listeners after a later one (a notification's icon arriving in between).
        for u in updates {
            self.emit(Event::Update {
                device_id: id.to_string(),
                update: u,
            });
        }
        drop(devs);
        if let (Some((new, keep)), Some(dir)) = (photos, contact_photo_dir(&self.config, id)) {
            // A full contact sync writes hundreds of pictures: not on the connection's task.
            tokio::task::spawn_blocking(move || {
                if let Err(e) = save_contact_photos(&dir, &new, &keep) {
                    warn!("could not save contact pictures: {e}");
                }
            });
        }
    }

    fn on_pair_packet(&self, d: &mut Dev, p: &Packet) {
        let wants = p.bool("pair").unwrap_or(false);
        let link_tx = d.link.as_ref().map(|l| l.tx.clone());
        let reply = |pair: bool| {
            if let Some(tx) = &link_tx {
                let _ = tx.try_send(Packet::new(PAIR, json!({"pair": pair})));
            }
        };
        if !wants {
            if !matches!(d.pair, Pair::Unpaired { .. }) {
                info!("{} unpaired", d.identity.device_name);
                self.become_unpaired(d);
            }
            return;
        }
        match d.pair {
            // kdeconnect-android:PairingHandler.kt: a phone that lost our pairing (reset, reinstall)
            // sends a fresh request with a timestamp. Replying pair:true would make it unpair, so
            // drop our trust and treat it as a new request. Without a timestamp it's noise.
            Pair::Paired if p.i64("timestamp").is_none() => {}
            Pair::Paired => {
                info!("{} asked to pair again", d.identity.device_name);
                self.become_unpaired(d);
                self.on_pair_request(d, p, reply);
            }
            Pair::RequestedByUs { .. } => {
                info!("paired with {}", d.identity.device_name);
                self.become_paired(d);
            }
            Pair::Unpaired { .. } | Pair::RequestedByPeer { .. } => {
                self.on_pair_request(d, p, reply)
            }
        }
    }

    fn on_pair_request(&self, d: &mut Dev, p: &Packet, reply: impl Fn(bool)) {
        // A pair:true without a timestamp is a late accept of a request of ours that already
        // timed out; the phone now thinks it is paired, so tell it otherwise.
        let Some(ts) = p.i64("timestamp") else {
            debug!(
                "pair accept from {} with no request pending",
                d.identity.device_name
            );
            reply(false);
            return;
        };
        if !clock_close_enough(ts) {
            warn!(
                "pair request from {} refused: clocks differ by over 30 minutes",
                d.identity.device_name
            );
            reply(false);
            return;
        }
        d.pair = Pair::RequestedByPeer {
            ts,
            at: Instant::now(),
        };
        self.maintenance_due.notify_one();
    }

    async fn receive_file(
        self: Arc<Self>,
        id: String,
        // None for an empty file: there are no bytes to fetch.
        target: Option<SocketAddr>,
        cert: Vec<u8>,
        size: i64,
        share: IncomingShare,
    ) {
        let IncomingShare {
            name,
            open,
            count,
            total,
            photo,
        } = share;
        let dir = self.config.downloads_dir.clone();
        let result: Result<PathBuf> = async {
            tokio::fs::create_dir_all(&dir).await?;
            // The final name is claimed up front (an empty file, created exclusively) so two
            // transfers, or a file the user saves meanwhile, can never share or overwrite it.
            let path = reserve_path(&dir, &safe_file_name(&name))?;
            let mut partial = path.clone().into_os_string();
            partial.push(".part");
            let partial = PathBuf::from(partial);
            let fetched = async {
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&partial)
                    .await?;
                let Some(target) = target else {
                    tokio::fs::rename(&partial, &path).await?;
                    return Ok(());
                };
                let mut last = std::time::Instant::now();
                payload::fetch_with_progress(target, &self.tls, &cert, size, &mut f, |bytes| {
                    if last.elapsed() < Duration::from_millis(150) && bytes != size.max(0) as u64 {
                        return;
                    }
                    last = std::time::Instant::now();
                    self.emit(Event::Update {
                        device_id: id.clone(),
                        update: Update::TransferProgress {
                            name: name.clone(),
                            sending: false,
                            bytes,
                            total: size,
                            number_of_files: count,
                            total_payload_size: total,
                        },
                    });
                })
                .await?;
                tokio::fs::rename(&partial, &path).await?;
                Ok::<_, Error>(())
            }
            .await;
            match fetched {
                Ok(()) => Ok(path),
                Err(e) => {
                    let _ = tokio::fs::remove_file(&partial).await;
                    let _ = tokio::fs::remove_file(&path).await;
                    Err(e)
                }
            }
        }
        .await;
        let update = match result {
            Ok(path) if photo => Update::PhotoTaken {
                path: path.to_string_lossy().into(),
            },
            Ok(path) => Update::FileReceived {
                path: path.to_string_lossy().into(),
                open,
            },
            Err(e) => Update::TransferFailed {
                name,
                reason: e.to_string(),
            },
        };
        self.emit(Event::Update {
            device_id: id,
            update,
        });
    }

    fn art_file(&self, url: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        let hash = hex::encode(Sha256::digest(url.as_bytes()));
        self.config
            .data_dir
            .join("art")
            .join(format!("{}.jpg", &hash[..32]))
    }

    /// Points players at album art already on disk, and asks the phone once for missing art.
    /// Returns whether any player changed.
    fn fill_art(&self, d: &mut Dev) -> bool {
        let mut changed = false;
        let mut ask = vec![];
        for pl in d.data.media.values_mut() {
            if pl.art_url.is_empty() || pl.art_path.is_some() {
                continue;
            }
            let path = self.art_file(&pl.art_url);
            if path.exists() {
                pl.art_path = Some(path.to_string_lossy().into());
                changed = true;
            } else if !pl.art_requested {
                ask.push(pl.name.clone());
            }
        }
        if let Some(l) = &d.link {
            for name in ask {
                if let Some(pl) = d.data.media.get_mut(&name) {
                    // Marked only once it's queued, so a dropped request is retried next time.
                    pl.art_requested =
                        l.tx.try_send(plugins::mpris::request_art(&pl.name, &pl.art_url))
                            .is_ok();
                }
            }
        }
        changed
    }

    async fn receive_art(
        self: Arc<Self>,
        id: String,
        player: String,
        url: String,
        target: SocketAddr,
        cert: Vec<u8>,
        size: i64,
    ) {
        if !(0..=IMAGE_MAX).contains(&size) {
            // Leave art_requested set: asking again would get the same oversized cover.
            debug!("album art of {size} bytes refused");
            return;
        }
        let path = self.art_file(&url);
        let ok = async {
            let dir = path
                .parent()
                .ok_or(Error::Protocol("bad art path".into()))?;
            tokio::fs::create_dir_all(dir).await?;
            prune_dir(dir, 300).await;
            download_capped(&self, target, &cert, size, &path, IMAGE_MAX).await
        }
        .await;
        if let Err(e) = ok {
            debug!("album art download failed: {e}");
            // Let the next update for this song ask again.
            if let Some(pl) = self
                .lock()
                .get_mut(&id)
                .and_then(|d| d.data.media.get_mut(&player))
            {
                pl.art_requested = false;
            }
            return;
        }
        let mut devs = self.lock();
        let Some(d) = devs.get_mut(&id) else { return };
        let Some(pl) = d.data.media.get_mut(&player) else {
            return;
        };
        if pl.art_url != url {
            return; // the song changed while downloading
        }
        pl.art_path = Some(path.to_string_lossy().into());
        let u = plugins::mpris::media_update(&d.data.media);
        drop(devs);
        self.emit(Event::Update {
            device_id: id,
            update: u,
        });
    }

    fn attachment_file(&self, unique_identifier: &str) -> PathBuf {
        self.config
            .data_dir
            .join("attachments")
            .join(safe_file_name(unique_identifier))
    }

    async fn receive_attachment(
        self: Arc<Self>,
        id: String,
        unique_identifier: String,
        target: SocketAddr,
        cert: Vec<u8>,
        size: i64,
    ) {
        let path = self.attachment_file(&unique_identifier);
        let ok = async {
            let dir = path
                .parent()
                .ok_or(Error::Protocol("bad attachment path".into()))?;
            tokio::fs::create_dir_all(dir).await?;
            prune_dir(dir, 500).await;
            download_capped(&self, target, &cert, size, &path, ATTACHMENT_MAX).await
        }
        .await;
        let update = match ok {
            Ok(()) => Update::Attachment {
                unique_identifier,
                path: path.to_string_lossy().into(),
            },
            Err(e) => {
                debug!("attachment download failed: {e}");
                Update::TransferFailed {
                    name: unique_identifier,
                    reason: e.to_string(),
                }
            }
        };
        self.emit(Event::Update {
            device_id: id,
            update,
        });
    }

    async fn receive_icon(
        self: Arc<Self>,
        id: String,
        notif_id: String,
        target: SocketAddr,
        cert: Vec<u8>,
        size: i64,
        path: PathBuf,
    ) {
        let ok: Result<()> = async {
            if let Some(dir) = path.parent() {
                tokio::fs::create_dir_all(dir).await?;
                // Every app, and every chat whose picture is the icon, adds a file. Tether
                // Screen keeps its app icons in the same folder; those aren't counted.
                prune_dir_matching(dir, ICONS_KEPT, |name| !name.starts_with("screen-")).await;
            }
            download_capped(&self, target, &cert, size, &path, IMAGE_MAX).await
        }
        .await;
        if let Err(e) = ok {
            debug!("icon download failed: {e}");
            return;
        }
        let mut devs = self.lock();
        let Some(n) = devs
            .get_mut(&id)
            .and_then(|d| d.data.notifications.get_mut(&notif_id))
        else {
            return;
        };
        n.icon_path = Some(path.to_string_lossy().into());
        let n = n.clone();
        // Emitted under the lock so it can't overtake the notification's own update (which carries
        // no icon yet): the window would keep the letter badge.
        self.emit(Event::Update {
            device_id: id,
            update: Update::Notification(Notification { silent: true, ..n }),
        });
        drop(devs);
    }

    /// Expires pairing requests and redials paired devices that went away.
    /// A phone is letting go of a link we closed so it would start over (`start_over_if_silent`).
    fn letting_go(&self) -> bool {
        let now = Instant::now();
        self.lock()
            .values()
            .any(|d| d.letting_go_until.is_some_and(|t| t > now))
    }

    fn paired_connected(&self) -> bool {
        self.lock()
            .values()
            .any(|d| matches!(d.pair, Pair::Paired) && d.link.is_some())
    }

    /// Expires pair requests, saves texts, redials paired phones that are away.
    fn tick(self: &Arc<Self>) -> Tick {
        let idle = test_duration_ms("TETHER_TEST_UNPAIRED_IDLE_MS", UNPAIRED_IDLE);
        let mut dial = vec![];
        let mut any_missing = false;
        let mut any_pairing = false;
        let mut to_cache = vec![];
        let mut devs = self.lock();
        devs.retain(|_, d| {
            if let Pair::Unpaired { since } = d.pair {
                if since.elapsed() >= idle {
                    d.link = None;
                    self.emit(Event::Device(self.summary(d)));
                    return false;
                }
            }
            if d.cache_dirty && matches!(d.pair, Pair::Paired) {
                d.cache_dirty = false;
                to_cache.push((d.identity.device_id.clone(), Snapshot::of(&d.data)));
            }
            if let Pair::RequestedByUs { at, .. } | Pair::RequestedByPeer { at, .. } = d.pair {
                if at.elapsed() >= pair_timeout() {
                    // kdeconnect-kde:core/backends/pairinghandler.cpp `pairingTimeout` tells the peer.
                    if let Some(l) = &d.link {
                        let _ = l.tx.try_send(Packet::new(PAIR, json!({"pair": false})));
                    }
                    d.pair = Pair::unpaired();
                    self.emit(Event::Device(self.summary(d)));
                } else {
                    any_pairing = true;
                }
            }
            if matches!(d.pair, Pair::Paired) && d.link.is_none() {
                any_missing = true;
                let due = d.last_dial.is_none_or(|t| t.elapsed() >= RECONNECT_EVERY);
                if let (true, Some(addr)) = (due, d.last_address) {
                    // No dial since start, a lost link or a network change: try a few times in
                    // quick succession before settling into the slower interval.
                    let tries = if d.last_dial.is_none() {
                        QUICK_TRIES
                    } else {
                        1
                    };
                    d.last_dial = Some(Instant::now());
                    dial.push((addr, d.identity.device_id.clone(), tries));
                }
            }
            true
        });
        drop(devs);
        if !to_cache.is_empty() {
            let inner = self.clone();
            tokio::task::spawn_blocking(move || {
                for (id, snap) in to_cache {
                    if let Err(e) = inner.cache.save(&id, &snap) {
                        warn!("could not cache texts: {e}");
                    }
                }
            });
        }
        for (addr, target, tries) in dial {
            tokio::spawn(self.clone().redial(addr, target, tries));
        }
        Tick {
            missing: any_missing,
            pending: any_missing || any_pairing,
        }
    }

    /// Reach a paired device that is away at the address it last used, up to `tries` times.
    async fn redial(self: Arc<Self>, addr: SocketAddr, target: String, tries: u32) {
        for attempt in 1..=tries {
            if attempt > 1 {
                tokio::time::sleep(QUICK_RETRY_AFTER).await;
            }
            if self.lock().get(&target).is_none_or(Dev::connected) {
                return;
            }
            // Unicast our announcement too: the phone may be reachable but not listening on TCP
            // (Android stops its listener in some power states but still hears UDP).
            let _ = self
                .udp
                .send_to(
                    &self.identity.to_packet().to_line(),
                    SocketAddr::new(addr.ip(), UDP_PORT),
                )
                .await;
            // The phone drops a second UDP or TCP contact from one IP within 1 s (protocol.md,
            // pitfall 3). Give it time to dial us back, and only dial ourselves if it didn't.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            if self.lock().get(&target).is_none_or(Dev::connected) {
                return;
            }
            match link::connect_to(addr, &self.identity, &self.tls, Some(&target)).await {
                Ok(l) => return self.on_link_at(l, Some(addr)),
                Err(e) => debug!("redial {addr} (try {attempt} of {tries}) failed: {e}"),
            }
        }
    }

    /// After sleep or a network change: dial paired phones now. After a long sleep, drop links
    /// first; the phone has usually closed its side, and keepalive would take ~25 s to notice.
    fn reconnect_all(&self, drop_links: bool) {
        let mut lost = vec![];
        let mut devs = self.lock();
        for d in devs.values_mut() {
            d.last_dial = None;
            if drop_links && matches!(d.pair, Pair::Paired) {
                if let Some(l) = d.link.take() {
                    info!("dropping link to {} after sleep", d.identity.device_name);
                    drop(l);
                    lost.push((self.summary(d), clear_live_state(d)));
                }
            }
        }
        drop(devs);
        for (s, media) in lost {
            let device_id = s.id.clone();
            self.emit(Event::Device(s));
            self.emit(Event::Update {
                device_id,
                update: media,
            });
        }
    }

    async fn announce(&self) {
        let line = self.identity.to_packet().to_line();
        for target in discovery::broadcast_targets(&self.config.manual_addresses) {
            if let Err(e) = self.udp.send_to(&line, target).await {
                debug!("announce to {target} failed: {e}");
            }
        }
    }
}

use plugins::Notification;

async fn bind_tcp() -> Result<(TcpListener, u16)> {
    let ip = discovery::bind_ip()?;
    if std::env::var_os("TETHER_PORT").is_some() {
        let port = discovery::port()?;
        return Ok((TcpListener::bind((ip, port)).await?, port));
    }
    for port in MIN_TCP_PORT..=MAX_TCP_PORT {
        if let Ok(l) = TcpListener::bind((ip, port)).await {
            return Ok((l, port));
        }
    }
    Err(Error::Protocol("no free TCP port in 1716-1764".into()))
}

async fn accept_loop(inner: Arc<Inner>, listener: TcpListener) {
    loop {
        let (tcp, addr) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                warn!("accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        // Refuse excess sockets before spawning, so silent clients cannot create an unbounded queue.
        let Ok(slot) = inner.tls.handshake_slot() else {
            continue;
        };
        let inner = inner.clone();
        tokio::spawn(async move {
            match link::accept_with_slot(tcp, addr, &inner.identity, &inner.tls, slot).await {
                Ok(l) => inner.on_link(l),
                Err(e) => debug!("incoming from {addr} failed: {e}"),
            }
        });
    }
}

async fn udp_loop(inner: Arc<Inner>, udp: Arc<UdpSocket>) {
    let mut buf = vec![0u8; 64 * 1024];
    let mut recent = HashMap::new();
    loop {
        let (n, from) = match udp.recv_from(&mut buf).await {
            Ok(x) => x,
            Err(e) => {
                warn!("udp receive failed: {e}");
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
        };
        if rate_limited(&mut recent, from.ip(), Instant::now()) {
            continue;
        }
        let Ok(p) = Packet::from_line(&buf[..n]) else {
            continue;
        };
        let Ok(peer) = Identity::from_packet(&p) else {
            continue;
        };
        discovered(&inner, peer, from, Source::Udp);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Udp,
    Mdns,
}

/// kdeconnect-kde lanlinkprovider.cpp `rateLimitByIp`: one announcement per address every
/// 500 ms, and a full table refuses new addresses rather than growing.
const UDP_RATE_LIMIT: Duration = Duration::from_millis(500);
const UDP_RATE_TABLE: usize = 1024;

fn rate_limited(
    recent: &mut HashMap<std::net::IpAddr, Instant>,
    ip: std::net::IpAddr,
    now: Instant,
) -> bool {
    if recent
        .get(&ip)
        .is_some_and(|t| now.duration_since(*t) < UDP_RATE_LIMIT)
    {
        return true;
    }
    if recent.len() >= UDP_RATE_TABLE && !recent.contains_key(&ip) {
        recent.retain(|_, t| now.duration_since(*t) < UDP_RATE_LIMIT);
        if recent.len() >= UDP_RATE_TABLE {
            return true;
        }
    }
    recent.insert(ip, now);
    false
}

/// kdeconnect-android LanLinkProvider.kt `isAllowedAddress` (NetworkHelper.kt
/// `isPrivateAddress`): announcements only from loopback, private, link-local, CGNAT (Tailscale
/// and similar VPNs) or unique-local addresses, or from an address the user added by hand.
/// Anything else could make us dial out to the internet on a stranger's say-so.
fn allowed_source(ip: std::net::IpAddr, manual: &[SocketAddr]) -> bool {
    use std::net::IpAddr;
    if manual.iter().any(|m| m.ip() == ip) {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return allowed_source(IpAddr::V4(v4), manual);
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

fn discovered(inner: &Arc<Inner>, peer: Identity, from: SocketAddr, source: Source) {
    if !identity::is_valid_device_id(&peer.device_id) {
        return;
    }
    if !allowed_source(from.ip(), &inner.config.manual_addresses) {
        debug!(
            "ignoring an announcement from {}, not a local address",
            from.ip()
        );
        return;
    }
    if peer.device_id == inner.identity.device_id || peer.protocol_version < PROTOCOL_VERSION {
        return;
    }
    let Some(port) = peer
        .tcp_port
        .filter(|p| (MIN_TCP_PORT..=MAX_TCP_PORT).contains(p))
    else {
        return;
    };
    // A phone announces over UDP when its network changed or its app restarted, and then its end
    // of our link is gone even though ours may look fine for another half minute. Upstream
    // dials on every announcement (kdeconnect-kde lanlinkprovider.cpp `udpBroadcastReceived`,
    // kdeconnect-android LanLinkProvider.kt `udpPacketReceived`); the new link replaces the
    // old one. Only mDNS skips connected devices (kdeconnect-android MdnsDiscovery.kt), since
    // its answers repeat while nothing changed.
    let connected = source == Source::Mdns
        && inner
            .lock()
            .get(&peer.device_id)
            .is_some_and(|d| d.link.is_some());
    // Phones announce in bursts; one connection attempt per device every few seconds is plenty.
    let now = Instant::now();
    let mut recent = inner
        .discovery_recent
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    recent.retain(|_, t| now.duration_since(*t) < Duration::from_secs(5));
    if connected || recent.contains_key(&peer.device_id) {
        return;
    }
    if recent.len() >= 256 {
        return;
    }
    recent.insert(peer.device_id.clone(), now);
    drop(recent);
    let addr = SocketAddr::new(from.ip(), port);
    let inner = inner.clone();
    tokio::spawn(async move {
        let target = Some(peer.device_id.as_str());
        match link::connect_to(addr, &inner.identity, &inner.tls, target).await {
            Ok(l) => inner.on_link_at(l, Some(addr)),
            Err(e) => debug!("connect to {addr} failed: {e}"),
        }
    });
}
async fn mdns_loop(inner: Arc<Inner>) {
    // mDNS answers make us dial too; same wait as `maintenance_loop` after a restart.
    tokio::time::sleep(phone_lets_go()).await;
    loop {
        let (tx, mut rx) = mpsc::channel(32);
        let discovery = crate::mdns::run(inner.identity.clone(), tx);
        let receive = async {
            while let Some((peer, addr)) = rx.recv().await {
                discovered(&inner, peer, addr, Source::Mdns);
            }
        };
        tokio::select! { result = discovery => { if let Err(e) = result { warn!("mDNS discovery failed: {e}"); } }, _ = receive => {} }
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}

/// What `Inner::tick` found.
struct Tick {
    /// A paired device is away.
    missing: bool,
    /// The next tick has work to do (see `TICK`).
    pending: bool,
}

async fn maintenance_loop(inner: Arc<Inner>) {
    let mut watch = crate::netwatch::NetWatch::new();
    let mut wakeups = crate::netwatch::Wakeups::new();
    if !wakeups.complete() {
        info!("can't watch the network for changes here; checking every few seconds instead");
    }
    // After a restart the phone still holds our previous run's connection for a moment. Reaching
    // it within that time makes it reuse that connection and keep its battery and signal to itself
    // (see `PHONE_LETS_GO`), so wait before announcing or dialing. Phones that dial us are still
    // accepted meanwhile.
    tokio::time::sleep(phone_lets_go()).await;
    inner.announce().await;
    let mut last_announce = Instant::now();
    let mut next = tokio::time::Instant::now() + tick_interval();
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(next) => {}
            _ = inner.maintenance_due.notified() => {
                next = next.min(tokio::time::Instant::now() + tick_interval());
                continue;
            }
            _ = inner.announce_now.notified() => {
                inner.announce().await;
                last_announce = Instant::now();
            }
            _ = wakeups.changed() => {}
        }
        if !inner.listening.load(Ordering::Relaxed) {
            if let Ok(sock) = discovery::bind() {
                info!("UDP {UDP_PORT} is free now; listening for phones");
                inner.listening.store(true, Ordering::Relaxed);
                tokio::spawn(udp_loop(inner.clone(), Arc::new(sock)));
            }
        }
        let change = watch.poll();
        if change.woke || change.network {
            info!(
                "{}; looking for phones",
                if change.woke {
                    "woke from sleep"
                } else {
                    "network changed"
                }
            );
            inner.reconnect_all(change.woke);
            inner.announce().await;
            last_announce = Instant::now();
        }
        let tick = inner.tick();
        let every = announce_interval(tick.missing, inner.paired_connected());
        if every.is_some_and(|e| last_announce.elapsed() >= e) && !inner.letting_go() {
            inner.announce().await;
            last_announce = Instant::now();
        }
        let busy = tick.pending || !inner.listening.load(Ordering::Relaxed) || inner.letting_go();
        let mut wait = if busy || !wakeups.complete() {
            tick_interval()
        } else {
            idle_tick_interval()
        };
        if let Some(e) = every {
            wait = wait.min(e.saturating_sub(last_announce.elapsed()));
        }
        // A blocked announcement (the phone still letting go) would otherwise come due at once.
        let floor = tick_interval().min(Duration::from_secs(1));
        next = tokio::time::Instant::now() + wait.max(floor);
    }
}

fn load_or_create_id(dir: &Path) -> Result<String> {
    let path = dir.join("device_id");
    if let Ok(s) = std::fs::read_to_string(&path) {
        let s = s.trim().to_string();
        if identity::is_valid_device_id(&s) {
            return Ok(s);
        }
    }
    let id = identity::new_device_id();
    crate::cert::write_atomic_private(&path, id.as_bytes())?;
    Ok(id)
}

/// State that only holds while connected; the phone resends it on the next connection. Returns
/// the update telling listeners the players are gone.
fn clear_live_state(d: &mut Dev) -> Update {
    d.data.media.clear();
    plugins::mpris::media_update(&d.data.media)
}

const IMAGE_MAX: i64 = 8 * 1024 * 1024;
/// Notification icons kept on disk; the window shows the app's letter for one pruned meanwhile.
const ICONS_KEPT: usize = 1000;
/// MMS carriers cap messages at a few MB; leave room for RCS videos.
const ATTACHMENT_MAX: i64 = 200 * 1024 * 1024;

/// Downloads a payload of known, bounded size into `path` through a unique temporary file, so
/// two downloads of the same thing can't interleave. A missing or huge size is refused: a
/// negative size would mean "read until the sender stops".
async fn download_capped(
    inner: &Inner,
    target: SocketAddr,
    cert: &[u8],
    size: i64,
    path: &std::path::Path,
    max: i64,
) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if !(0..=max).contains(&size) {
        return Err(Error::Protocol(format!("refusing a {size} byte download")));
    }
    let tmp = path.with_extension(format!(
        "{}-{}.part",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let res = async {
        let mut f = tokio::fs::File::create(&tmp).await?;
        payload::fetch(target, &inner.tls, cert, size, &mut f).await?;
        tokio::fs::rename(&tmp, path).await?;
        Ok(())
    }
    .await;
    if res.is_err() {
        let _ = tokio::fs::remove_file(&tmp).await;
    }
    res
}

/// Keeps a cache folder to at most `keep` files, oldest removed first.
async fn prune_dir(dir: &std::path::Path, keep: usize) {
    prune_dir_matching(dir, keep, |_| true).await
}

/// Like `prune_dir`, counting (and removing) only the files whose name passes `counts`.
async fn prune_dir_matching(dir: &std::path::Path, keep: usize, counts: impl Fn(&str) -> bool) {
    let Ok(mut rd) = tokio::fs::read_dir(dir).await else {
        return;
    };
    let mut files = vec![];
    while let Ok(Some(e)) = rd.next_entry().await {
        if !counts(&e.file_name().to_string_lossy()) {
            continue;
        }
        if let Ok(m) = e.metadata().await {
            files.push((m.modified().ok(), e.path()));
        }
    }
    if files.len() <= keep {
        return;
    }
    files.sort();
    for (_, p) in files.iter().take(files.len() - keep) {
        let _ = tokio::fs::remove_file(p).await;
    }
}

fn is_safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// File names come from the phone: keep only the last path component and drop control characters.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_string();
    if cleaned.is_empty() {
        return "file".into();
    }
    // Linux allows 255 *bytes* per name; 200 characters of CJK or emoji are 600-800, and the
    // download failed with "File name too long". Leaves room for " (9999)" and ".part".
    const MAX_BYTES: usize = 200;
    if cleaned.len() <= MAX_BYTES {
        return cleaned;
    }
    let (stem, ext) = match cleaned.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, format!(".{e}")),
        _ => (cleaned.as_str(), String::new()),
    };
    let mut out = String::new();
    for c in stem.chars() {
        if out.len() + c.len_utf8() + ext.len() > MAX_BYTES {
            break;
        }
        out.push(c);
    }
    out + &ext
}

/// kdeconnect-kde core/device.cpp `Device::sendPacket` and kdeconnect-android Device.kt
/// `supportsPacketType`: only protocol packets and types the peer lists as incoming are sent; the
/// peer would drop anything else unanswered. A peer that listed nothing (an older or minimal
/// implementation) gets everything, as on Android while capabilities are unknown.
pub(crate) fn accepts(peer: &Identity, kind: &str) -> bool {
    kind == PAIR
        || kind == identity::IDENTITY
        || peer.incoming_capabilities.is_empty()
        || peer.incoming_capabilities.iter().any(|c| c == kind)
}

/// Pair requests carry the sender's clock; untrusted, so no arithmetic that can overflow.
pub(crate) fn clock_close_enough(ts: i64) -> bool {
    now_secs().abs_diff(ts) <= PAIR_MAX_SKEW_SECS.unsigned_abs()
}

/// Claims `name` in `dir`, or "name (1).ext", "name (2).ext"..., by creating it exclusively.
fn reserve_path(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    let candidates = std::iter::once(dir.join(name))
        .chain((1..10_000).map(|i| dir.join(format!("{stem} ({i}){ext}"))));
    for p in candidates {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "too many files with this name",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_writer_is_not_a_disconnected_phone() -> Result<()> {
        let (tx, rx) = mpsc::channel(1);
        let send = || queue_packet(&tx, "phone", Packet::new(PAIR, json!({"pair":true})));
        send()?;
        assert!(matches!(send(), Err(Error::Protocol(_))));
        drop(rx);
        assert!(matches!(send(), Err(Error::NotConnected(_))));
        Ok(())
    }

    #[test]
    fn no_broadcasts_while_a_paired_phone_is_connected() {
        assert_eq!(announce_interval(false, true), None);
        assert_eq!(announce_interval(true, true), None);
        assert_eq!(announce_interval(true, false), Some(RECONNECT_EVERY));
        assert_eq!(announce_interval(false, false), Some(ANNOUNCE_EVERY));
    }

    #[tokio::test]
    async fn icon_cache_is_pruned_without_touching_other_files() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("tether-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let t0 = std::time::SystemTime::now() - Duration::from_secs(3600);
        for (i, name) in ["a.png", "b.png", "c.png", "screen-com.x.png", "d.png"]
            .iter()
            .enumerate()
        {
            let f = std::fs::File::create(dir.join(name))?;
            f.set_modified(t0 + Duration::from_secs(i as u64 * 60))?;
        }
        prune_dir_matching(&dir, 2, |n| !n.starts_with("screen-")).await;
        let mut left: Vec<String> = std::fs::read_dir(&dir)?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(left, ["c.png", "d.png", "screen-com.x.png"]);
        Ok(())
    }

    #[test]
    fn file_names_cannot_escape() {
        assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_file_name("..\\x.txt"), "x.txt");
        assert_eq!(safe_file_name(".bashrc"), "bashrc");
        assert_eq!(safe_file_name(""), "file");
        assert_eq!(safe_file_name("photo.jpg"), "photo.jpg");
        let long = format!("{}.jpeg", "照片".repeat(100));
        let safe = safe_file_name(&long);
        assert!(safe.len() <= 200, "{}", safe.len());
        assert!(safe.starts_with("照片") && safe.ends_with(".jpeg"));
        assert!(safe_file_name(&"a".repeat(300)).len() <= 200);
    }

    #[test]
    fn announcements_are_limited_per_address() {
        let mut recent = HashMap::new();
        let ip: std::net::IpAddr = [192, 168, 1, 20].into();
        let t0 = Instant::now();
        assert!(!rate_limited(&mut recent, ip, t0));
        assert!(rate_limited(
            &mut recent,
            ip,
            t0 + Duration::from_millis(100)
        ));
        assert!(!rate_limited(&mut recent, [192, 168, 1, 21].into(), t0));
        assert!(!rate_limited(
            &mut recent,
            ip,
            t0 + Duration::from_millis(600)
        ));
        // A full table of fresh entries refuses newcomers instead of growing.
        for i in 0..UDP_RATE_TABLE as u32 {
            rate_limited(
                &mut recent,
                std::net::Ipv4Addr::from(0x0a00_0000 + i).into(),
                t0,
            );
        }
        assert!(rate_limited(&mut recent, [172, 16, 0, 1].into(), t0));
        assert!(!rate_limited(
            &mut recent,
            [172, 16, 0, 1].into(),
            t0 + Duration::from_secs(1)
        ));
    }

    #[test]
    fn announcements_only_from_local_addresses() {
        let ok = |s: &str, manual: &[SocketAddr]| {
            allowed_source(
                s.parse().unwrap_or(std::net::Ipv4Addr::UNSPECIFIED.into()),
                manual,
            )
        };
        for local in [
            "127.0.0.1",
            "10.1.2.3",
            "172.20.0.5",
            "192.168.0.9",
            "169.254.3.3",
            "100.101.102.103",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.2",
        ] {
            assert!(ok(local, &[]), "{local}");
        }
        for public in ["8.8.8.8", "100.128.0.1", "2001:db8::1", "::ffff:1.1.1.1"] {
            assert!(!ok(public, &[]), "{public}");
        }
        let added: SocketAddr = ([203, 0, 113, 7], 1716).into();
        assert!(ok("203.0.113.7", &[added]));
    }

    #[test]
    fn only_types_the_peer_receives_are_sent() {
        let mut peer = Identity {
            device_id: identity::new_device_id(),
            device_name: "Phone".into(),
            device_type: "phone".into(),
            protocol_version: PROTOCOL_VERSION,
            incoming_capabilities: vec!["kdeconnect.ping".into()],
            outgoing_capabilities: vec!["kdeconnect.battery".into()],
            tcp_port: None,
        };
        assert!(accepts(&peer, "kdeconnect.ping"));
        assert!(accepts(&peer, PAIR));
        assert!(!accepts(&peer, "kdeconnect.findmyphone.request"));
        assert!(!accepts(&peer, "kdeconnect.sftp.request"));
        peer.incoming_capabilities.clear();
        assert!(accepts(&peer, "kdeconnect.findmyphone.request"));
    }

    #[test]
    fn pair_clock_check_survives_extreme_values() {
        assert!(clock_close_enough(now_secs()));
        assert!(!clock_close_enough(i64::MIN));
        assert!(!clock_close_enough(i64::MAX));
        assert!(!clock_close_enough(0));
    }

    #[test]
    fn reserved_names_never_collide() {
        let dir = std::env::temp_dir().join(format!("tether-reserve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = reserve_path(&dir, "photo.jpg").unwrap();
        let b = reserve_path(&dir, "photo.jpg").unwrap();
        let c = reserve_path(&dir, "photo.png").unwrap();
        assert_eq!(a.file_name().unwrap(), "photo.jpg");
        assert_eq!(b.file_name().unwrap(), "photo (1).jpg");
        assert_eq!(c.file_name().unwrap(), "photo.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protocol_timeout_defaults_match_upstream() {
        assert_eq!(PAIR_TIMEOUT, Duration::from_secs(30));
        assert_eq!(TICK, Duration::from_secs(5));
        assert_eq!(PHONE_LETS_GO, Duration::from_millis(1500));
        assert_eq!(FRESH_LINK_WAIT, Duration::from_secs(3));
    }
}
