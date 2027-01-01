//! Phone apps on the desktop: each phone app opens in its own window. KDE Connect can't carry screen
//! contents, so this uses Android's wireless debugging (adb) and scrcpy, which starts the app on a
//! virtual display and streams it (`--new-display --start-app`, scrcpy 3.0+). See docs/decisions.md.
//!
//! Setup is one QR scan: we show `WIFI:T:ADB;S:<name>;P:<password>;;` (the format Android Studio
//! uses), the phone then advertises `_adb-tls-pairing._tcp` under that name, and we `adb pair` with
//! the password. After that the phone advertises `_adb-tls-connect._tcp` and we `adb connect`.

pub mod helper;
pub mod menu;
pub mod pairing;
pub mod windows;

use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use tether_core::Service;
use tracing::{info, warn};

use crate::exec::{is_executable, run, run_env};

/// Android 10: the first version where scrcpy can start an app on a virtual display of its own.
const VIRTUAL_DISPLAY_SDK: u32 = 29;

#[derive(Default)]
struct Apps {
    phase: Phase,
    error: Option<String>,
    /// Name and password of the QR code currently shown.
    qr: Option<(String, String)>,
    /// Bumped on every new pairing attempt so a stale one stops.
    attempt: u64,
    last_autoconnect: Option<Instant>,
    autoconnect_running: bool,
    last_connect_sweep: Option<Instant>,
    apps: Option<(String, Vec<PhoneApp>)>,
    /// Code pairing: the phone's pairing address once we've spotted it, so only the code is typed.
    code_addr: Option<SocketAddr>,
    /// What the last look for the phone found, logged when it changes so a failure can be diagnosed.
    last_seen: Vec<Mdns>,
}

#[derive(Default, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Idle,
    /// QR code on screen, waiting for the phone to scan it.
    Waiting,
    Pairing,
    Connecting,
    Downloading,
}

static STATE: Mutex<Apps> = Mutex::new(Apps {
    phase: Phase::Idle,
    error: None,
    qr: None,
    attempt: 0,
    last_autoconnect: None,
    autoconnect_running: false,
    last_connect_sweep: None,
    apps: None,
    code_addr: None,
    last_seen: Vec::new(),
});

fn state() -> std::sync::MutexGuard<'static, Apps> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn set(phase: Phase, error: Option<String>) {
    let mut s = state();
    s.phase = phase;
    s.error = error;
}

/// Like `set`, but only while `attempt` is still the current pairing attempt, so a slow, stale task
/// can't overwrite a newer one (a fresh QR code, a cancel).
fn set_if(attempt: u64, phase: Phase, error: Option<String>) -> bool {
    let mut s = state();
    if s.attempt != attempt {
        return false;
    }
    s.phase = phase;
    s.error = error;
    true
}

/// Starts a new pairing attempt, which stops any older one, and returns its number. `phase: None` goes
/// back to idle, except that a helper download carries on.
fn new_attempt(phase: Option<Phase>, qr: Option<(String, String)>) -> u64 {
    let mut s = state();
    s.attempt += 1;
    s.qr = qr;
    s.code_addr = None;
    s.last_connect_sweep = None;
    s.error = None;
    match phase {
        Some(p) => s.phase = p,
        None if s.phase != Phase::Downloading => s.phase = Phase::Idle,
        None => {}
    }
    s.attempt
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhoneApp {
    pub name: String,
    pub package: String,
    pub system: bool,
}

#[derive(Debug, PartialEq)]
struct AdbDevice {
    serial: String,
    online: bool,
    model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum MdnsKind {
    Pairing,
    Connect,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mdns {
    pub instance: String,
    pub kind: MdnsKind,
    pub addr: SocketAddr,
}

/// Finds a helper program: an explicit override (packagers, tests), then our downloaded copy, then
/// next to our own binary (bundles), then PATH.
fn tool(name: &str) -> Option<PathBuf> {
    let env = format!("TETHER_{}", name.to_uppercase());
    if let Some(p) = std::env::var_os(&env).filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return is_executable(&p).then_some(p);
    }
    let mut dirs = vec![helper::dir()];
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.push(d);
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter()
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

/// Whether wireless debugging is out of reach for good: a Flatpak built without adb and scrcpy
/// (Flathub's build has neither: it builds everything from source). The sandbox can't use the host's
/// copies, and downloading programs into it is refused, so Tether Screen is the only way to phone apps.
pub(crate) fn adb_unavailable() -> bool {
    crate::flatpak::active() && (tool("adb").is_none() || tool("scrcpy").is_none())
}

/// scrcpy finds adb through `$ADB`; point it at the one Tether uses, so a bundled or downloaded
/// adb isn't mixed with an older one on PATH (two adb servers on one port fight).
fn scrcpy_env() -> Vec<(&'static str, std::ffi::OsString)> {
    tool("adb")
        .map(|p| vec![("ADB", p.into_os_string())])
        .unwrap_or_default()
}

async fn adb(args: &[&str], timeout: Duration) -> Result<(bool, String)> {
    let prog = tool("adb").ok_or_else(|| anyhow!("adb isn't installed"))?;
    run(&prog, args, timeout).await
}

/// `adb devices -l`: "SERIAL  device product:x model:SM_S911B device:dm1q transport_id:1".
fn parse_devices(out: &str) -> Vec<AdbDevice> {
    out.lines()
        .filter(|l| !l.starts_with("List of") && !l.starts_with('*'))
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let serial = words.next()?.to_string();
            let status = words.next()?;
            let model = words
                .find_map(|w| w.strip_prefix("model:"))
                .map(|m| m.replace('_', " "));
            Some(AdbDevice {
                serial,
                online: status == "device",
                model,
            })
        })
        .collect()
}

/// `adb mdns services`: "instance<TAB>_adb-tls-connect._tcp<TAB>192.168.1.5:37199".
fn parse_mdns(out: &str) -> Vec<Mdns> {
    out.lines()
        .filter_map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let kind_at = words.iter().position(|w| w.contains("_adb-tls-"))?;
            let kind = if words[kind_at].contains("pairing") {
                MdnsKind::Pairing
            } else if words[kind_at].contains("connect") {
                MdnsKind::Connect
            } else {
                return None;
            };
            Some(Mdns {
                instance: words[..kind_at].join(" "),
                kind,
                addr: words.last()?.parse().ok()?,
            })
        })
        .collect()
}

/// `scrcpy --list-apps`: after a "List of apps:" log line, " * Name   package" for system apps and
/// " - Name   package" for the rest (scrcpy server/.../util/LogUtils.java, buildAppListMessage).
fn parse_apps(out: &str) -> Vec<PhoneApp> {
    out.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (system, rest) = match l.strip_prefix("* ") {
                Some(r) => (true, r),
                None => (false, l.strip_prefix("- ")?),
            };
            let rest = rest.trim_end();
            let (name, package) = rest.rsplit_once(' ')?;
            let name = name.trim();
            if name.is_empty() || !package.contains('.') {
                return None;
            }
            Some(PhoneApp {
                name: name.to_string(),
                package: package.to_string(),
                system,
            })
        })
        .collect()
}

/// `scrcpy --version`, remembered per binary (path and modification time): the Apps page asks
/// for status every few seconds and the answer only changes when scrcpy is replaced.
async fn scrcpy_version(prog: &Path) -> Option<u32> {
    static CACHE: Mutex<Option<(PathBuf, std::time::SystemTime, Option<u32>)>> = Mutex::new(None);
    let mtime = std::fs::metadata(prog).and_then(|m| m.modified()).ok()?;
    if let Some((p, t, v)) = &*CACHE.lock().unwrap_or_else(|e| e.into_inner()) {
        if p == prog && *t == mtime {
            return *v;
        }
    }
    let v = run(prog, &["--version"], Duration::from_secs(5))
        .await
        .ok()
        .and_then(|(_, out)| scrcpy_major(&out));
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((prog.to_path_buf(), mtime, v));
    v
}

fn scrcpy_major(version_out: &str) -> Option<u32> {
    let v = version_out.split_whitespace().nth(1)?;
    v.split('.').next()?.parse().ok()
}

/// IPs of the paired phones KDE Connect currently reaches, to pick the right adb device.
fn phone_ips(svc: &Service) -> Vec<String> {
    svc.devices()
        .into_iter()
        .filter(|d| d.connected)
        .filter_map(|d| d.address)
        .filter_map(|a| {
            a.parse::<SocketAddr>()
                .map(|s| s.ip().to_string())
                .ok()
                .or(Some(a))
        })
        .collect()
}

fn phone_addrs(svc: &Service) -> Vec<IpAddr> {
    phone_ips(svc)
        .iter()
        .filter_map(|s| s.parse().ok())
        .collect()
}

/// Wireless-debugging services in sight: what adb heard over multicast DNS, plus what the phones at
/// `ips` say when asked directly (works when a firewall drops multicast; see mdns_probe).
async fn services(ips: &[IpAddr]) -> Vec<Mdns> {
    let from_adb = async {
        match adb(&["mdns", "services"], Duration::from_secs(10)).await {
            Ok((_, out)) => parse_mdns(&out),
            Err(_) => Vec::new(),
        }
    };
    let (mut seen, direct) = tokio::join!(
        from_adb,
        crate::mdns_probe::probe(ips, Duration::from_millis(800))
    );
    for m in direct {
        if !seen.iter().any(|s| s.kind == m.kind && s.addr == m.addr) {
            seen.push(m);
        }
    }
    let mut s = state();
    if s.last_seen != seen {
        let list: Vec<String> = seen
            .iter()
            .map(|m| format!("{} {:?} {}", m.instance, m.kind, m.addr))
            .collect();
        info!("phone apps: services in sight: [{}]", list.join(", "));
        s.last_seen = seen.clone();
    }
    seen
}

async fn online_device(svc: &Service) -> Result<Option<AdbDevice>> {
    let (_, out) = adb(&["devices", "-l"], Duration::from_secs(15)).await?;
    let devs: Vec<AdbDevice> = parse_devices(&out)
        .into_iter()
        .filter(|d| d.online)
        .collect();
    pick_device(devs, &phone_ips(svc))
}

/// The phone to use: the one at the KDE Connect phone's address, else the only one. With several
/// and no match, refuse rather than open apps on an emulator or someone else's phone.
fn pick_device(devs: Vec<AdbDevice>, ips: &[String]) -> Result<Option<AdbDevice>> {
    let at_ip = |d: &AdbDevice| ips.iter().any(|ip| d.serial.starts_with(&format!("{ip}:")));
    if devs.len() > 1 && !devs.iter().any(at_ip) {
        bail!(
            "Several Android devices are connected to this computer. Unplug or turn off wireless \
             debugging on the ones you don't want."
        );
    }
    let mut devs = devs;
    devs.sort_by_key(|d| !at_ip(d));
    Ok(devs.into_iter().next())
}

/// Android's rule for app package names (PackageParser.validateName with a separator required):
/// two or more dot-separated parts, each a letter followed by letters, digits or underscores. The
/// name reaches `adb shell`, whose argument string the phone's shell parses again, and file names in
/// the app menu, so anything else is refused rather than escaped.
pub(crate) fn valid_package(pkg: &str) -> bool {
    let mut parts = 0;
    for part in pkg.split('.') {
        let mut chars = part.chars();
        if !chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return false;
        }
        parts += 1;
    }
    parts >= 2
}

fn paired_marker() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("tether/apps-paired")
}

pub async fn status(svc: &Service) -> Result<Value> {
    let adb_path = tool("adb");
    let scrcpy_path = tool("scrcpy");
    let scrcpy_major = match &scrcpy_path {
        Some(p) => scrcpy_version(p).await,
        None => None,
    };
    let mut device_error = None;
    let device = if adb_path.is_some() {
        match online_device(svc).await {
            Ok(d) => d,
            Err(e) => {
                warn!("adb: {e:#}");
                device_error = Some(e.to_string());
                None
            }
        }
    } else {
        None
    };
    if device.is_none() && adb_path.is_some() {
        maybe_autoconnect(svc);
    }
    let sdk = match &device {
        Some(d) => android_sdk(&d.serial).await,
        None => {
            // Asked again on the next connection: the phone may have been updated meanwhile.
            *sdk_cache() = None;
            None
        }
    };
    let s = state();
    let qr = match (&s.qr, s.phase) {
        (Some((name, pw)), Phase::Waiting) => {
            Some(pairing::qr_svg(&format!("WIFI:T:ADB;S:{name};P:{pw};;"))?)
        }
        _ => None,
    };
    Ok(json!({
        "adb": adb_path.is_some(),
        "scrcpy": scrcpy_path.is_some(),
        "scrcpyTooOld": scrcpy_major.is_some_and(|m| m < 3),
        "canDownload": helper::can_download(),
        "adbUnavailable": adb_unavailable(),
        "phase": s.phase,
        "error": s.error.clone().or(device_error),
        "qr": qr,
        "pairedBefore": paired_marker().exists(),
        "phoneIp": phone_ips(svc).into_iter().find(|ip| ip.parse::<IpAddr>().is_ok()),
        "pairingAddr": s.code_addr.map(|a| a.to_string()),
        "device": device.map(|d| json!({
            "serial": d.serial,
            "model": d.model,
            "android": sdk.map(android_release),
        })),
        "ownWindows": own_windows(sdk),
        "windows": windows::list(),
        "installHint": helper::install_hint(),
        "screen": crate::screen::status(svc),
    }))
}

/// Phones that were paired once come back by themselves when wireless debugging is on: adb usually
/// reconnects on its own, and we also connect to any advertised phone at the KDE Connect address.
fn maybe_autoconnect(svc: &Service) {
    {
        let mut s = state();
        if s.phase != Phase::Idle
            || s.autoconnect_running
            || s.last_autoconnect
                .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
            || !paired_marker().exists()
        {
            return;
        }
        s.autoconnect_running = true;
    }
    let attempt = state().attempt;
    let svc = svc.clone();
    tokio::spawn(async move {
        if debugging_wanted() && crate::screen::turn_on_debugging(&svc).await {
            // It takes adbd a moment to listen on its new port.
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        let ips = phone_addrs(&svc);
        let _ = connect_phone(&ips, attempt).await;
        let mut s = state();
        s.autoconnect_running = false;
        s.last_autoconnect = Some(Instant::now());
    });
}

/// "Debug my phone" is on. Only then does Tether turn Wireless debugging on by itself.
fn debugging_wanted() -> bool {
    crate::config::Config::load().is_ok_and(|c| c.agents_enabled && c.agents_debug)
}

/// Lets the Tether app on the phone turn Wireless debugging back on after Android switches it off.
/// Android only lets adb give that permission. Done once for each connection, whose serial is new
/// every time; giving it again changes nothing.
async fn allow_debugging(serial: &str) {
    static DONE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
    let done = || DONE.lock().unwrap_or_else(|e| e.into_inner());
    if !debugging_wanted() || *done() == serial {
        return;
    }
    let grant = [
        "-s",
        serial,
        "shell",
        "pm",
        "grant",
        "app.tether.screen",
        "android.permission.WRITE_SECURE_SETTINGS",
    ];
    // It fails while the phone has no Tether app, or one from before it asked for this. Then the next
    // look tries again.
    if matches!(adb(&grant, Duration::from_secs(10)).await, Ok((true, _))) {
        *done() = serial.to_string();
    }
}

fn connect_address_file() -> PathBuf {
    paired_marker().with_file_name("apps-connect-address")
}

/// A pairing port and an app connection port are different. Discovery can be hidden for both;
/// use the same direct-port fallback after pairing and when coming back later.
async fn connect_phone(ips: &[IpAddr], attempt: u64) -> Result<bool> {
    let prog = tool("adb").ok_or_else(|| anyhow!("adb isn't installed"))?;
    let mut candidates = Vec::new();
    if let Some(addr) = std::fs::read_to_string(connect_address_file())
        .ok()
        .and_then(|s| s.trim().parse::<SocketAddr>().ok())
        .filter(|a| ips.contains(&a.ip()))
    {
        candidates.push(addr);
    }
    candidates.extend(services(ips).await.into_iter().filter_map(|m| {
        (m.kind == MdnsKind::Connect && ips.contains(&m.addr.ip())).then_some(m.addr)
    }));
    let mut tried = HashSet::new();
    for addr in candidates {
        if state().attempt != attempt {
            return Ok(false);
        }
        if tried.insert(addr) && connect_at(&prog, addr).await? {
            remember_connection(addr);
            return Ok(true);
        }
    }
    // A sweep can take tens of seconds on a filtered network. Never overlap or run it each poll.
    {
        let mut s = state();
        if s.attempt != attempt
            || s.last_connect_sweep
                .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
        {
            return Ok(false);
        }
        s.last_connect_sweep = Some(Instant::now());
    }
    for ip in ips.iter().filter(|ip| ip.is_ipv4()) {
        for port in crate::mdns_probe::open_ports(*ip).await {
            if state().attempt != attempt {
                return Ok(false);
            }
            let addr = SocketAddr::new(*ip, port);
            if tried.insert(addr) && connect_at(&prog, addr).await? {
                remember_connection(addr);
                return Ok(true);
            }
        }
    }
    Ok(false)
}

async fn connect_at(prog: &Path, addr: SocketAddr) -> Result<bool> {
    // A pairing port (or another service) may accept TCP but never speak the adb connect protocol.
    // Bound each attempt and require an online device, not just successful process exit.
    if !matches!(run(prog, &["connect", &addr.to_string()], Duration::from_secs(3)).await,
        Ok((_, out)) if out.contains("connected to"))
    {
        return Ok(false);
    }
    let (_, out) = run(prog, &["devices", "-l"], Duration::from_secs(5)).await?;
    Ok(parse_devices(&out)
        .iter()
        .any(|d| d.online && d.serial == addr.to_string()))
}

fn remember_connection(addr: SocketAddr) {
    let file = connect_address_file();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, addr.to_string());
}

/// A report for `tether apps doctor`: everything needed to see why the phone isn't found.
pub async fn doctor(svc: &Service) -> Result<Value> {
    let mut out = Vec::new();
    let ips = phone_addrs(svc);
    out.push(format!(
        "Phone address from KDE Connect: {}",
        if ips.is_empty() {
            "none (is the phone connected?)".to_string()
        } else {
            ips.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    for name in ["adb", "scrcpy"] {
        match tool(name) {
            Some(p) => {
                let (_, v) = run(&p, &["--version"], Duration::from_secs(10))
                    .await
                    .unwrap_or_default();
                let v = v.lines().next().unwrap_or("").trim().to_string();
                out.push(format!("{name}: {} ({v})", p.display()));
            }
            None => out.push(format!("{name}: not found")),
        }
    }
    if tool("adb").is_some() {
        for (title, args) in [
            ("adb mdns check", &["mdns", "check"][..]),
            ("adb devices", &["devices", "-l"][..]),
        ] {
            let text = match adb(args, Duration::from_secs(10)).await {
                Ok((_, t)) => t,
                Err(e) => e.to_string(),
            };
            out.push(format!("{title}:\n  {}", text.trim().replace('\n', "\n  ")));
        }
        let (_, heard) = adb(&["mdns", "services"], Duration::from_secs(10))
            .await
            .unwrap_or_default();
        out.push(format!(
            "adb mdns services:\n  {}",
            heard.trim().replace('\n', "\n  ")
        ));
    }
    let direct = crate::mdns_probe::probe(&ips, Duration::from_millis(1500)).await;
    out.push(format!(
        "Asked the phone directly: {}",
        if direct.is_empty() {
            "no answer (Wireless debugging off, or the phone ignores direct questions)".to_string()
        } else {
            direct
                .iter()
                .map(|m| format!("{:?} at {}", m.kind, m.addr))
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    Ok(json!(out.join("\n")))
}

async fn serial(svc: &Service) -> Result<String> {
    online_device(svc)
        .await?
        .map(|d| d.serial)
        .ok_or_else(|| anyhow!("Your phone isn't connected for apps. Turn on Wireless debugging."))
}

/// How long an agent's `debug_phone` waits for the phone to come back.
pub(crate) const DEBUG_WAIT: Duration = Duration::from_secs(25);

/// The port of the adb server Tether's adb talks to; adb reads the same variable.
pub(crate) fn adb_port() -> u16 {
    std::env::var("ANDROID_ADB_SERVER_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(5037)
}

/// The connected phone's serial. When there is none, starts looking for it and says None for now.
pub(crate) async fn debug_serial(svc: &Service) -> Option<String> {
    let found = online_device(svc).await.ok().flatten();
    match &found {
        Some(d) => allow_debugging(&d.serial).await,
        None => maybe_autoconnect(svc),
    }
    found.map(|d| d.serial)
}

/// What an agent needs to run adb itself.
pub(crate) async fn debug_connection(svc: &Service) -> Result<Value> {
    let prog = tool("adb").ok_or_else(|| {
        anyhow!("adb isn't set up. The user sets up phone apps with wireless debugging once, on the Apps page of the Tether window.")
    })?;
    let until = Instant::now() + DEBUG_WAIT;
    let dev = loop {
        if let Some(d) = online_device(svc).await? {
            break d;
        }
        if !paired_marker().exists() {
            bail!("The phone isn't paired for wireless debugging. The user does it once, on the Apps page of the Tether window.");
        }
        maybe_autoconnect(svc);
        if Instant::now() >= until {
            bail!("The phone can't be reached. Android turns Wireless debugging off after a restart or a change of Wi-Fi: ask the user to turn it on (on the phone, Settings > Developer options > Wireless debugging), then try again.");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    allow_debugging(&dev.serial).await;
    let mut v = json!({
        "serial": dev.serial,
        "model": dev.model,
        "android": android_sdk(&dev.serial).await.map(android_release),
        "example": format!("adb -s {} shell getprop ro.product.model", dev.serial),
    });
    // A sandboxed copy can't be run from outside; any adb on the computer reaches the same server.
    if crate::flatpak::active() {
        v["note"] = json!("Use the adb installed on this computer.");
    } else {
        v["adb"] = json!(prog);
        v["example"] = json!(format!(
            "{} -s {} shell getprop ro.product.model",
            crate::exec::shell_quote(&prog.to_string_lossy()),
            dev.serial
        ));
    }
    Ok(v)
}

/// An agent named a paired phone. Never fall back to a different device or an emulator.
pub(crate) async fn agent_serial(svc: &Service, device: &str) -> Result<String> {
    let ip = svc
        .devices()
        .into_iter()
        .find(|d| d.id == device && d.connected)
        .and_then(|d| d.address)
        .and_then(|a| {
            a.parse::<SocketAddr>()
                .map(|s| s.ip())
                .or_else(|_| a.parse::<IpAddr>())
                .ok()
        })
        .context("The selected phone isn't connected.")?;
    let (_, out) = adb(&["devices", "-l"], Duration::from_secs(15)).await?;
    let mut matches = parse_devices(&out).into_iter().filter(|d| {
        d.online
            && d.serial
                .parse::<SocketAddr>()
                .is_ok_and(|addr| addr.ip() == ip)
    });
    let dev = matches
        .next()
        .context("Can't identify this phone for apps. Check the Apps page in Tether.")?;
    if matches.next().is_some() {
        bail!("Several devices match this phone. Check the Apps page in Tether.");
    }
    Ok(dev.serial)
}

pub async fn list(svc: &Service) -> Result<Value> {
    if crate::screen::active(svc).await {
        return crate::screen::list(svc).await;
    }
    Ok(serde_json::to_value(list_adb(serial(svc).await?).await?)?)
}

pub(crate) async fn list_adb(serial: String) -> Result<Vec<PhoneApp>> {
    if let Some((s, apps)) = &state().apps {
        if *s == serial {
            return Ok(apps.clone());
        }
    }
    let prog = tool("scrcpy").ok_or_else(|| anyhow!("scrcpy isn't installed"))?;
    let env = scrcpy_env();
    let env: Vec<(&str, &std::ffi::OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    let (ok, out) = run_env(
        &prog,
        &["-s", &serial, "--list-apps"],
        &env,
        Duration::from_secs(45),
    )
    .await?;
    let mut apps = parse_apps(&out);
    apps.sort_by_key(|a| a.name.to_lowercase());
    if !ok && apps.is_empty() {
        bail!("{}", windows::scrcpy_error(&out));
    }
    state().apps = Some((serial, apps.clone()));
    Ok(apps)
}

fn sdk_cache() -> std::sync::MutexGuard<'static, Option<(String, u32)>> {
    static SDK: Mutex<Option<(String, u32)>> = Mutex::new(None);
    SDK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The phone's Android API level, asked once per connection. None when the phone doesn't say; then
/// Tether assumes a current phone and reports scrcpy's own error if that was wrong.
async fn android_sdk(serial: &str) -> Option<u32> {
    if let Some((s, v)) = &*sdk_cache() {
        if s == serial {
            return Some(*v);
        }
    }
    let (ok, out) = adb(
        &["-s", serial, "shell", "getprop", "ro.build.version.sdk"],
        Duration::from_secs(10),
    )
    .await
    .ok()?;
    let v: u32 = out.trim().parse().ok().filter(|_| ok)?;
    *sdk_cache() = Some((serial.to_string(), v));
    Some(v)
}

fn own_windows(sdk: Option<u32>) -> bool {
    sdk.is_none_or(|v| v >= VIRTUAL_DISPLAY_SDK)
}

/// The Android version people know ("9", "14") for an API level.
fn android_release(sdk: u32) -> String {
    match sdk {
        0..=20 => "4".into(),
        21 => "5.0".into(),
        22 => "5.1".into(),
        23 => "6".into(),
        24 => "7.0".into(),
        25 => "7.1".into(),
        26 => "8.0".into(),
        27 => "8.1".into(),
        28 => "9".into(),
        29..=31 => (sdk - 19).to_string(),
        32 => "12".into(),
        _ => (sdk - 20).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices() {
        let out = "List of devices attached\n\
            192.168.1.5:37199      device product:dm1qxxx model:SM_S911B device:dm1q transport_id:3\n\
            adb-R5CW-AbCd._adb-tls-connect._tcp offline transport_id:4\n\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].serial, "192.168.1.5:37199");
        assert!(d[0].online);
        assert_eq!(d[0].model.as_deref(), Some("SM S911B"));
        assert!(!d[1].online);
    }

    #[test]
    fn picks_the_right_phone() {
        let dev = |serial: &str| AdbDevice {
            serial: serial.into(),
            online: true,
            model: None,
        };
        let ips = vec!["192.168.1.5".to_string()];
        let one = pick_device(vec![dev("adb-X._adb-tls-connect._tcp")], &ips).unwrap();
        assert!(one.is_some());
        let two = vec![dev("emulator-5554"), dev("192.168.1.5:37199")];
        assert_eq!(
            pick_device(two, &ips).unwrap().unwrap().serial,
            "192.168.1.5:37199"
        );
        assert!(pick_device(
            vec![dev("emulator-5554"), dev("adb-X._adb-tls-connect._tcp")],
            &ips
        )
        .is_err());
        assert!(pick_device(vec![], &ips).unwrap().is_none());
    }

    #[tokio::test]
    async fn connection_requires_the_requested_phone_to_be_online() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("tether-connect-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let prog = dir.join("adb");
        let addr: SocketAddr = "192.0.2.1:37199".parse().unwrap();
        for (devices, expected) in [
            ("192.0.2.1:37199 offline", false),
            ("192.0.2.2:37199 device", false),
            ("192.0.2.1:37199 device", true),
        ] {
            // adb can exit successfully and say it connected while the transport is still offline.
            std::fs::write(&prog, format!(
                "#!/bin/sh\ncase \"$1\" in\nconnect) echo 'connected to 192.0.2.1:37199';;\ndevices) echo '{devices}';;\nesac\n"
            )).unwrap();
            std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(connect_at(&prog, addr).await.unwrap(), expected);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mdns() {
        let out = "List of discovered mdns services\n\
            adb-R5CW1234-AbCdEf\t_adb-tls-connect._tcp\t192.168.1.5:37199\n\
            tether-a1b2c3\t_adb-tls-pairing._tcp.\t192.168.1.5:41234\n\
            junk line\n";
        let m = parse_mdns(out);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].kind, MdnsKind::Connect);
        assert_eq!(m[1].instance, "tether-a1b2c3");
        assert_eq!(m[1].kind, MdnsKind::Pairing);
        assert_eq!(m[1].addr.port(), 41234);
    }

    #[test]
    fn apps() {
        let out = "scrcpy 5.0.1 <https://github.com/Genymobile/scrcpy>\n\
            INFO: ADB device found:\n\
            [server] INFO: List of apps:\n \
            * Calculator                     com.sec.android.app.popupcalculator\n \
            - Spotify                        com.spotify.music\n \
            - A name that is longer than thirty chars com.example.long\n";
        let a = parse_apps(out);
        assert_eq!(a.len(), 3);
        assert_eq!(
            a[0],
            PhoneApp {
                name: "Calculator".into(),
                package: "com.sec.android.app.popupcalculator".into(),
                system: true
            }
        );
        assert_eq!(a[1].name, "Spotify");
        assert!(!a[1].system);
        assert_eq!(a[2].name, "A name that is longer than thirty chars");
    }

    #[test]
    fn versions_and_errors() {
        assert_eq!(
            scrcpy_major("scrcpy 5.0.1 <https://github.com/Genymobile/scrcpy>"),
            Some(5)
        );
        assert_eq!(scrcpy_major("scrcpy 1.25"), Some(1));
        assert_eq!(
            windows::scrcpy_error("INFO: x\nERROR: Server connection failed\n"),
            "Server connection failed"
        );
    }

    #[test]
    fn package_names_follow_android() {
        for ok in [
            "com.whatsapp",
            "com.sec.android.app.popupcalculator",
            "a.b_2",
            "Com.X9",
        ] {
            assert!(valid_package(ok), "{ok}");
        }
        for bad in [
            "whatsapp",
            "com..x",
            ".com.x",
            "com.x.",
            "com.1x",
            "com._x",
            "com.x;reboot",
            "com.x$(id)",
            "com.x y",
            "com.x\n",
            "-p.x",
            "com.é",
        ] {
            assert!(!valid_package(bad), "{bad}");
        }
    }

    #[test]
    fn android_versions() {
        assert_eq!(android_release(28), "9");
        assert_eq!(android_release(29), "10");
        assert_eq!(android_release(31), "12");
        assert_eq!(android_release(33), "13");
        assert_eq!(android_release(35), "15");
        assert!(!own_windows(Some(28)));
        assert!(own_windows(Some(29)));
        assert!(own_windows(None));
    }
}
