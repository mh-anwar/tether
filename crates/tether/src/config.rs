//! User settings in ~/.config/tether/config.json. Everything is optional.

use std::{net::SocketAddr, path::PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tether_core::plugins::Feature;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub commands: Vec<tether_core::plugins::runcommand::Command>,
    pub allow_commands: bool,
    pub allow_input: bool,
    pub allow_lock: bool,
    /// `setLocked: false` from the phone unlocks the session (owner's decision, 2026-12-12). Off:
    /// it only gets the lock state back. Needs `allow_lock` too.
    pub allow_unlock: bool,
    pub allow_volume: bool,
    pub allow_ring: bool,
    pub device_name: String,
    /// Phones to reach directly by address (e.g. over a VPN where broadcast doesn't work).
    pub addresses: Vec<String>,
    /// Show phone notifications as desktop notifications.
    pub mirror_notifications: bool,
    /// Collect phone notifications into one summary pop-up instead of one each.
    pub quiet_mode: bool,
    /// Minutes between quiet-mode summaries; one of `QUIET_INTERVALS`.
    pub quiet_interval: u32,
    /// Keep the computer's and the phone's clipboards the same.
    pub clipboard_sync: bool,
    pub mdns: bool,
    pub send_notifications: bool,
    pub notification_blocklist: Vec<String>,
    pub pause_media: String,
    pub mute_media: bool,
    pub downloads_dir: Option<PathBuf>,
    /// Install new versions by themselves where that needs no password (AppImage, no-admin install).
    /// Off: still check, and the window offers the update.
    pub auto_update: bool,
    /// Where to look for releases (GitHub's "latest release" API). For forks and tests.
    pub update_url: Option<String>,
    /// The window's note about GNOME having no tray was read and closed.
    pub tray_note_dismissed: bool,
    /// Phone apps through the Tether app on the phone (Tether Screen, docs/companion-app.md) when
    /// the phone has it; off: wireless debugging only. On by default since the end-to-end checks
    /// on the emulator (decisions.md).
    pub screen_companion: bool,
    /// AI agents (MCP clients) may use the phone through `tether mcp`; the switches below narrow
    /// what they may do. Access and individual permissions default to off except for codes.
    /// See agents/mod.rs and docs/agents.md.
    pub agents_enabled: bool,
    pub agents_ring: bool,
    pub agents_media: bool,
    pub agents_apps: bool,
    pub agents_screen: bool,
    pub agents_input: bool,
    pub agents_read: bool,
    pub agents_send: bool,
    pub agents_files: bool,
    /// Two-factor codes from the phone (docs/authenticator.md). On by default (owner's decision,
    /// 2026-12-12); agents still need `agents_enabled`.
    pub agents_codes: bool,
    pub agents_yggdrasil: bool,
    /// Code requests from agents carry `confirm`, so the phone asks before each one.
    pub agents_codes_confirm: bool,
    /// The phone's debugging connection (adb): full control of the phone.
    pub agents_debug: bool,
    /// Where else that connection is offered, as an SSH destination; empty for nowhere (debuglink.rs).
    pub debug_server: String,
    /// A desktop pop-up with Allow and Deny before each text an agent sends.
    pub agents_confirm_send: bool,
    /// Link previews under every text with a link, like Google Messages (owner's decision,
    /// 2026-12-12). Older configs have "contacts", "all" (on) or "off".
    #[serde(deserialize_with = "link_previews_on")]
    pub link_previews: bool,
    /// Texts from strangers that look like spam go to the Spam folder (spam.rs).
    pub filter_spam: bool,
    /// WhatsApp, Signal and Telegram chats in Messages, from the phone's notifications (chats.rs).
    pub chats: bool,
    /// Whole features turned off (Settings > Features). Clipboard sync is `clipboard_sync`.
    pub features: Features,
    /// Closing the window leaves the service running (tray, texts, notifications). Off: closing
    /// the window quits Tether.
    pub keep_running: bool,
    #[serde(skip)]
    pub data_dir: PathBuf,
}

/// Off means the work stops: nothing asked of the phone, nothing kept, no background task, and the
/// window hides the page. Read at start; a change restarts the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    pub messages: bool,
    pub notifications: bool,
    pub media: bool,
    pub files: bool,
    pub calls: bool,
    pub apps: bool,
    /// Two-factor codes from the phone (docs/authenticator.md). Like phone apps, no KDE Connect
    /// packets: off refuses the Codes page's methods, `tether code` and the agents' tool.
    pub codes: bool,
}

impl Default for Features {
    fn default() -> Self {
        Features {
            messages: true,
            notifications: true,
            media: true,
            files: true,
            calls: true,
            apps: true,
            codes: true,
        }
    }
}

impl Features {
    pub const KEYS: [&'static str; 7] = [
        "messages",
        "notifications",
        "media",
        "files",
        "calls",
        "apps",
        "codes",
    ];
}

/// The features the running service started with (changes restart it).
static RUNNING: std::sync::OnceLock<Features> = std::sync::OnceLock::new();

pub fn set_running_features(f: Features) {
    let _ = RUNNING.set(f);
}

pub fn running_features() -> Features {
    RUNNING.get().copied().unwrap_or_default()
}

/// The API methods that only serve one feature, refused while it's off. Methods that only read
/// (texts, the scheduled list, call status) still answer, with nothing in them; packets to the phone
/// are refused by the service itself.
pub fn method_off(method: &str) -> Option<&'static str> {
    let f = running_features();
    let off = |on: bool, name| (!on).then_some(name);
    match method {
        "request_thread" | "request_threads" | "sms_send" | "schedule_add" | "schedule_edit"
        | "schedule_cancel" | "link_preview" => off(f.messages, "Messages"),
        m if m.starts_with("sms_attachment") => off(f.messages, "Messages"),
        m if m.starts_with("call_") && m != "call_status" => off(f.calls, "Calls"),
        m if m.starts_with("apps_") => off(f.apps, "Phone apps"),
        // Pairing the phone app (and forgetting it) serves codes as much as phone apps.
        m if m.starts_with("screen_") => off(f.apps || f.codes, "Phone apps"),
        m if m.starts_with("codes_") || m.starts_with("code_") => off(f.codes, "Two-factor codes"),
        "photos_list" | "photos_thumbs" | "photo_get" | "photo_copy" | "photo_save"
        | "photo_take" | "files_list" | "file_operation" | "screenshot_copy"
        | "screenshot_save" => off(f.files, "Photos and files"),
        _ => None,
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            commands: vec![],
            allow_commands: true,
            allow_input: true,
            allow_lock: true,
            allow_unlock: true,
            allow_volume: true,
            allow_ring: true,
            device_name: hostname(),
            addresses: vec![],
            mirror_notifications: true,
            quiet_mode: false,
            quiet_interval: 60,
            clipboard_sync: true,
            mdns: true,
            send_notifications: false,
            notification_blocklist: vec![],
            pause_media: "ringing".into(),
            mute_media: false,
            downloads_dir: None,
            auto_update: true,
            update_url: None,
            tray_note_dismissed: false,
            screen_companion: true,
            agents_enabled: false,
            agents_ring: false,
            agents_media: false,
            agents_apps: false,
            agents_screen: false,
            agents_input: false,
            agents_read: false,
            agents_send: false,
            agents_files: false,
            agents_codes: true,
            agents_yggdrasil: false,
            agents_codes_confirm: false,
            agents_debug: false,
            debug_server: String::new(),
            agents_confirm_send: true,
            link_previews: true,
            filter_spam: true,
            chats: true,
            features: Features::default(),
            keep_running: true,
            data_dir: PathBuf::new(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        Ok(Self::load_reporting()?.0)
    }

    /// Reads config.json without ever failing on its contents: a hand-edited file with a typo
    /// must not stop the service. A key with a bad value keeps its default; the problems come
    /// back as sentences for the log.
    pub fn load_reporting() -> Result<(Self, Vec<String>)> {
        let path = config_path()?;
        let (mut cfg, problems) = match std::fs::read(&path) {
            Ok(b) => parse(&b, &path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), vec![]),
            Err(e) => (
                Config::default(),
                vec![format!(
                    "Can't read {} ({e}); using the default settings.",
                    path.display()
                )],
            ),
        };
        cfg.data_dir = dirs::data_dir()
            .context("no data directory")?
            .join("tether");
        Ok((cfg, problems))
    }

    pub fn core(&self) -> tether_core::Config {
        let downloads = self
            .downloads_dir
            .clone()
            .or_else(dirs::download_dir)
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| self.data_dir.join("downloads"));
        tether_core::Config {
            data_dir: self.data_dir.clone(),
            downloads_dir: downloads,
            device_name: self.device_name.clone(),
            device_type: device_type(),
            mdns: self.mdns,
            manual_addresses: self
                .addresses
                .iter()
                .filter_map(|a| parse_addr(a))
                .collect(),
            features_off: self.features_off(),
        }
    }

    /// The protocol features turned off (phone apps have no packets of their own).
    pub fn features_off(&self) -> Vec<Feature> {
        let f = &self.features;
        [
            (f.messages, Feature::Messages),
            (f.notifications, Feature::Notifications),
            (self.clipboard_sync, Feature::Clipboard),
            (f.media, Feature::Media),
            (f.files, Feature::Files),
            (f.calls, Feature::Calls),
        ]
        .into_iter()
        .filter_map(|(on, feature)| (!on).then_some(feature))
        .collect()
    }
}

/// Overlays each key of the file on the defaults on its own, so one wrong value doesn't throw
/// away every other setting.
fn parse(bytes: &[u8], path: &std::path::Path) -> (Config, Vec<String>) {
    let shown = path.display();
    let file: serde_json::Map<String, Value> = match serde_json::from_slice(bytes) {
        Ok(Value::Object(m)) => m,
        Ok(_) => {
            return (
                Config::default(),
                vec![format!(
                    "{shown} isn't a JSON object; using the default settings."
                )],
            )
        }
        Err(e) => {
            return (
                Config::default(),
                vec![format!(
                    "{shown} isn't valid JSON ({e}); using the default settings."
                )],
            )
        }
    };
    let mut base = match serde_json::to_value(Config::default()) {
        Ok(Value::Object(m)) => m,
        _ => return (Config::default(), vec![]),
    };
    let mut problems = vec![];
    for (key, value) in file {
        if !base.contains_key(&key) {
            problems.push(format!("{shown}: ignoring unknown setting \"{key}\"."));
            continue;
        }
        let mut candidate = base.clone();
        candidate.insert(key.clone(), value);
        if serde_json::from_value::<Config>(Value::Object(candidate.clone())).is_ok() {
            base = candidate;
        } else {
            problems.push(format!(
                "{shown}: \"{key}\" has a value of the wrong kind; using the default."
            ));
        }
    }
    let cfg = serde_json::from_value(Value::Object(base)).unwrap_or_default();
    (cfg, problems)
}

/// The summary intervals Settings offers, in minutes.
pub const QUIET_INTERVALS: [u64; 4] = [30, 60, 120, 240];

/// `link_previews` was "contacts", "all" or "off" before it became a switch; the first two meant
/// previews showed (for some links or all), so both read as on.
fn link_previews_on<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match Value::deserialize(d)? {
        Value::Bool(on) => Ok(on),
        Value::String(s) if ["contacts", "all"].contains(&s.as_str()) => Ok(true),
        Value::String(s) if s == "off" => Ok(false),
        other => Err(serde::de::Error::custom(format!(
            "link_previews must be on or off, not {other}"
        ))),
    }
}

fn config_path() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("no config directory")?
        .join("tether")
        .join("config.json"))
}

/// What the Settings screen shows. `downloads_dir` is the folder in use, set or not.
pub fn settings() -> Result<Value> {
    let cfg = Config::load()?;
    let mut settings = json!({
        "commands": cfg.commands,
        "allow_commands": cfg.allow_commands,
        "allow_input": cfg.allow_input,
        "allow_lock": cfg.allow_lock,
        "allow_unlock": cfg.allow_unlock,
        "allow_volume": cfg.allow_volume,
        "allow_ring": cfg.allow_ring,
        "device_name": tether_core::identity::sanitize_name(&cfg.device_name),
        "addresses": cfg.addresses,
        "mirror_notifications": cfg.mirror_notifications,
        "quiet_mode": cfg.quiet_mode,
        "quiet_interval": cfg.quiet_interval,
        "clipboard_sync": cfg.clipboard_sync,
        "mdns": cfg.mdns,
        "send_notifications": cfg.send_notifications,
        "notification_blocklist": cfg.notification_blocklist,
        "pause_media": cfg.pause_media,
        "mute_media": cfg.mute_media,
        "downloads_dir": cfg.core().downloads_dir,
        "auto_update": cfg.auto_update,
        "autostart": crate::autostart::is_enabled(),
        "tray_missing": crate::tray::missing(),
        "tray_note_dismissed": cfg.tray_note_dismissed,
        "screen_companion": cfg.screen_companion || crate::apps::adb_unavailable(),
        "screen_only": crate::apps::adb_unavailable(),
        "link_previews": cfg.link_previews,
        "filter_spam": cfg.filter_spam,
        "chats": cfg.chats,
        "screen_paired": cfg.data_dir.join("screen.json").exists(),
        "debug_server": cfg.debug_server,
        "features": cfg.features,
        "keep_running": cfg.keep_running,
        "version": env!("CARGO_PKG_VERSION"),
    });
    // Keep the flat API without exceeding json!'s macro recursion limit.
    for (key, on) in [
        ("agents_enabled", cfg.agents_enabled),
        ("agents_ring", cfg.agents_ring),
        ("agents_media", cfg.agents_media),
        ("agents_apps", cfg.agents_apps),
        ("agents_screen", cfg.agents_screen),
        ("agents_input", cfg.agents_input),
        ("agents_read", cfg.agents_read),
        ("agents_send", cfg.agents_send),
        ("agents_files", cfg.agents_files),
        ("agents_codes", cfg.agents_codes),
        ("agents_yggdrasil", cfg.agents_yggdrasil),
        ("agents_codes_confirm", cfg.agents_codes_confirm),
        ("agents_debug", cfg.agents_debug),
        ("agents_confirm_send", cfg.agents_confirm_send),
    ] {
        settings[key] = json!(on);
    }
    Ok(settings)
}

/// Saves the given settings into config.json, leaving every other key as it was. Returns whether
/// the service has to restart for them (the name, folder, addresses and clipboard are read at start).
pub fn save_settings(changes: &Value) -> Result<bool> {
    // Two saves at once (the window and a schedule, say) would each write the file read before
    // the other's change, losing one; they also share the temporary file.
    static SAVING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let path = config_path()?;
    let mut file: serde_json::Map<String, Value> = match std::fs::read(&path) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(m) => m,
            Err(_) => {
                // Writing over a file someone mistyped would lose all of it; keep a copy.
                let kept = path.with_extension("json.broken");
                std::fs::copy(&path, &kept).with_context(|| {
                    format!("{} is damaged and couldn't be kept aside", path.display())
                })?;
                tracing::warn!(
                    "{} wasn't valid JSON; kept it as {} and started a new one",
                    path.display(),
                    kept.display()
                );
                Default::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(e).with_context(|| format!("Can't read {}", path.display())),
    };
    let mut restart = false;
    let mut autostart = None;
    for (key, value) in changes.as_object().context("settings must be an object")? {
        let value = match key.as_str() {
            "commands" => {
                let commands: Vec<tether_core::plugins::runcommand::Command> =
                    serde_json::from_value(value.clone())
                        .context("commands must have id, name and command")?;
                let mut ids = std::collections::HashSet::new();
                for c in &commands {
                    if c.id.is_empty()
                        || c.name.trim().is_empty()
                        || c.command.trim().is_empty()
                        || !ids.insert(&c.id)
                    {
                        bail!("Give each command a unique id, a name and a command.");
                    }
                }
                json!(commands)
            }
            "allow_commands" | "allow_input" | "allow_lock" | "allow_unlock" | "allow_volume"
            | "allow_ring" => {
                json!(value.as_bool().context("must be on or off")?)
            }
            "device_name" => {
                let name = value.as_str().unwrap_or("").trim();
                if name.is_empty() {
                    bail!("Give this computer a name.");
                }
                restart = true;
                json!(tether_core::identity::sanitize_name(name))
            }
            "addresses" => {
                let list: Vec<String> =
                    serde_json::from_value(value.clone()).context("addresses must be a list")?;
                if let Some(bad) = list.iter().find(|a| parse_addr(a).is_none()) {
                    bail!("\"{bad}\" isn't an address. It looks like 192.168.1.20.");
                }
                restart = true;
                json!(list)
            }
            "downloads_dir" => {
                let dir = PathBuf::from(value.as_str().unwrap_or("").trim());
                if !dir.is_absolute() {
                    bail!("Give the whole path of the folder, starting with /.");
                }
                std::fs::create_dir_all(&dir)
                    .with_context(|| format!("Can't use {} as a folder", dir.display()))?;
                restart = true;
                json!(dir)
            }
            // Read at start: each starts or stops a background task.
            "clipboard_sync" | "mdns" | "send_notifications" => {
                restart = true;
                json!(value.as_bool().context("must be on or off")?)
            }
            "debug_server" => {
                let server = value.as_str().context("debug_server must be text")?.trim();
                if !crate::debuglink::valid_server(server) {
                    bail!("That isn't a server's name. It looks like me@myserver.");
                }
                json!(server)
            }
            "pause_media" => {
                let mode = value
                    .as_str()
                    .context("pause_media must be ringing, talking or off")?;
                if !["ringing", "talking", "off"].contains(&mode) {
                    bail!("Invalid call media setting");
                }
                json!(mode)
            }
            "notification_blocklist" => {
                let names: Vec<String> = serde_json::from_value(value.clone())
                    .context("blocklist must be a list of app names")?;
                json!(names)
            }
            "quiet_interval" => {
                let minutes = value
                    .as_u64()
                    .filter(|m| QUIET_INTERVALS.contains(m))
                    .context("Pick how often the summary comes from the list.")?;
                json!(minutes)
            }
            "mirror_notifications"
            | "quiet_mode"
            | "auto_update"
            | "mute_media"
            | "screen_companion"
            | "agents_enabled"
            | "agents_ring"
            | "agents_media"
            | "agents_apps"
            | "agents_screen"
            | "agents_input"
            | "agents_read"
            | "agents_send"
            | "agents_files"
            | "agents_codes"
            | "agents_yggdrasil"
            | "agents_codes_confirm"
            | "agents_debug"
            | "agents_confirm_send"
            | "keep_running"
            | "link_previews"
            | "filter_spam"
            | "chats"
            | "tray_note_dismissed" => {
                json!(value.as_bool().context("must be on or off")?)
            }
            "features" => {
                let given = value.as_object().context("features must be an object")?;
                let mut merged = file
                    .get("features")
                    .and_then(|v| serde_json::from_value::<Features>(v.clone()).ok())
                    .map(|f| serde_json::to_value(f).unwrap_or_default())
                    .unwrap_or_else(|| json!(Features::default()));
                for (name, on) in given {
                    if !Features::KEYS.contains(&name.as_str()) {
                        bail!("Unknown feature '{name}'");
                    }
                    merged[name] = json!(on.as_bool().context("must be on or off")?);
                }
                // The phone learns what we take from our identity, sent when it connects.
                restart = true;
                merged
            }
            "autostart" => {
                // Applied once every other key has passed, so a rejected change has no effect.
                autostart = Some(value.as_bool().context("autostart must be on or off")?);
                continue;
            }
            other => bail!("Unknown setting '{other}'"),
        };
        file.insert(key.clone(), value);
    }
    match autostart {
        Some(true) => {
            crate::autostart::enable()?;
        }
        Some(false) => crate::autostart::disable()?,
        None => {}
    }
    crate::agents::save_permissions(changes, || {
        write_atomic(&path, &serde_json::to_vec_pretty(&file)?)
    })?;
    Ok(restart)
}

/// Writes through a private temporary file and a rename, so a crash or a full disk leaves the
/// old file whole rather than half written. Private because commands the phone may run live here.
pub(crate) fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("Can't write {}", tmp.display()))?;
    f.write_all(bytes)
        .and_then(|_| f.sync_all())
        .with_context(|| format!("Can't write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("Can't write {}", path.display()))?;
    Ok(())
}

/// Accepts "1.2.3.4" or "1.2.3.4:1716".
pub fn parse_addr(s: &str) -> Option<SocketAddr> {
    s.parse().ok().or_else(|| {
        s.parse::<std::net::IpAddr>()
            .ok()
            .map(|ip| SocketAddr::new(ip, tether_core::identity::UDP_PORT))
    })
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Linux computer".into())
}

/// "laptop" when a battery is present, so the phone shows the right icon.
fn device_type() -> String {
    let has_battery = std::fs::read_dir("/sys/class/power_supply")
        .map(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("BAT"))
        })
        .unwrap_or(false);
    if has_battery { "laptop" } else { "desktop" }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_config_keeps_defaults_and_good_keys() {
        let path = std::path::Path::new("/x/config.json");
        let (cfg, problems) = parse(b"{not json", path);
        assert!(cfg.mdns && problems.len() == 1 && problems[0].contains("isn't valid JSON"));
        let (cfg, problems) = parse(b"[1]", path);
        assert!(cfg.allow_ring && problems[0].contains("isn't a JSON object"));
        let (cfg, problems) = parse(
            br#"{"device_name":"Desk","mdns":"yes","quiet_interval":-3,"colour":"red","mute_media":true}"#,
            path,
        );
        assert_eq!(cfg.device_name, "Desk");
        assert!(cfg.mdns, "a wrong kind of value keeps the default");
        assert_eq!(cfg.quiet_interval, 60);
        assert!(cfg.mute_media);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("\"colour\"")));
    }

    #[test]
    fn owner_defaults_and_old_link_preview_values() {
        let path = std::path::Path::new("/x/config.json");
        let (cfg, _) = parse(b"{}", path);
        assert!(cfg.link_previews && cfg.allow_unlock && cfg.agents_codes);
        assert!(!cfg.agents_codes_confirm && !cfg.agents_enabled && !cfg.agents_yggdrasil);
        assert!(!cfg.agents_debug && cfg.debug_server.is_empty());
        for (old, on) in [("contacts", true), ("all", true), ("off", false)] {
            let (cfg, problems) = parse(format!(r#"{{"link_previews":"{old}"}}"#).as_bytes(), path);
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(cfg.link_previews, on, "{old}");
        }
        let (cfg, problems) = parse(br#"{"link_previews":false}"#, path);
        assert!(problems.is_empty() && !cfg.link_previews);
        let (cfg, problems) = parse(br#"{"link_previews":"sometimes"}"#, path);
        assert!(cfg.link_previews && problems.len() == 1);
    }

    #[test]
    fn agent_controls_need_opt_in_even_on_upgrade() {
        let path = std::path::Path::new("/x/config.json");
        let (cfg, problems) = parse(br#"{"agents_enabled":true}"#, path);
        assert!(problems.is_empty() && cfg.agents_enabled);
        assert!(!cfg.agents_ring && !cfg.agents_media && !cfg.agents_apps);
        let (cfg, problems) = parse(
            br#"{"agents_ring":true,"agents_media":true,"agents_apps":true}"#,
            path,
        );
        assert!(problems.is_empty() && !cfg.agents_enabled);
        assert!(cfg.agents_ring && cfg.agents_media && cfg.agents_apps);
        assert!(!cfg.agents_screen && !cfg.agents_input);
    }

    #[test]
    fn features_default_on_and_map_to_the_protocol() {
        let path = std::path::Path::new("/x/config.json");
        let (cfg, problems) = parse(b"{}", path);
        assert!(problems.is_empty() && cfg.features == Features::default() && cfg.keep_running);
        assert!(cfg.features_off().is_empty());
        // A partial object keeps the rest on.
        let (cfg, problems) = parse(
            br#"{"features":{"messages":false,"calls":false},"clipboard_sync":false}"#,
            path,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!cfg.features.messages && cfg.features.notifications && cfg.features.apps);
        assert_eq!(
            cfg.features_off(),
            vec![Feature::Messages, Feature::Clipboard, Feature::Calls]
        );
        assert_eq!(cfg.core().features_off, cfg.features_off());
    }

    #[test]
    fn config_writes_are_private_and_whole() {
        let dir = std::env::temp_dir().join(format!("tether-cfg-{}", std::process::id()));
        let path = dir.join("config.json");
        write_atomic(&path, b"{}").unwrap();
        write_atomic(&path, br#"{"mdns":false}"#).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"mdns":false}"#);
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
