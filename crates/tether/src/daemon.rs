use anyhow::{Context, Result};
use tether_core::Service;
use tracing::{info, warn};

use crate::config::Config;

pub async fn run(cfg: Config, problems: Vec<String>) -> Result<()> {
    for p in &problems {
        warn!("{p}");
    }
    // Two daemons would share one identity and fight over the phone; the lock is held for the
    // process lifetime and released by the OS even if we crash.
    std::fs::create_dir_all(&cfg.data_dir)?;
    let lock =
        std::fs::File::create(cfg.data_dir.join("daemon.lock")).context("creating lock file")?;
    // On a restart (a setting that needs one, an update, the window bringing the service back) the
    // old process can still hold the lock for a moment; giving up at once left no service at all.
    let mut locked = lock.try_lock().is_ok();
    for _ in 0..30 {
        if locked {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        locked = lock.try_lock().is_ok();
    }
    if !locked {
        // Exit cleanly: a login service set to restart on failure would otherwise retry forever
        // while the window's copy runs.
        eprintln!("Tether is already running.");
        return Ok(());
    }
    crate::config::set_running_features(cfg.features);
    let service = Service::start(cfg.core()).await?;
    info!("running as \"{}\"", service.identity().device_name);
    let off = cfg.features_off();
    if !off.is_empty() || !cfg.features.apps || !cfg.features.codes {
        let mut names: Vec<&str> = off.iter().map(|f| f.label()).collect();
        if !cfg.features.apps {
            names.push("Phone apps");
        }
        if !cfg.features.codes {
            names.push("Two-factor codes");
        }
        info!("turned off: {}", names.join(", "));
    }
    crate::notify::ENABLED.store(
        cfg.mirror_notifications,
        std::sync::atomic::Ordering::Relaxed,
    );
    crate::notify::set_quiet(cfg.quiet_mode, cfg.quiet_interval);
    // Pairing requests and calls pop up through it too, so it runs with Notifications off; the
    // service drops the phone's notifications before they reach it.
    tokio::spawn(crate::notify::mirror(service.clone()));
    // Each of these only starts for a feature that is on: off means no task, no timer, no D-Bus
    // connection.
    if cfg.features.messages {
        tokio::spawn(crate::chats::run(service.clone(), cfg.chats));
        tokio::spawn(crate::schedule::run(service.clone()));
    }
    if cfg.features.media {
        tokio::spawn(crate::mprisd::run(service.clone()));
    }
    // Media control, and pausing desktop players during calls; it decides which it serves.
    tokio::spawn(crate::desktopmedia::run(service.clone()));
    // A bus monitor sees every reply on the session bus; only worth it when asked for.
    if cfg.send_notifications {
        tokio::spawn(crate::sendnotifications::run(service.clone()));
    }
    tokio::spawn(crate::received::run(service.clone()));
    tokio::spawn(crate::computer::run(service.clone()));
    if cfg.features.calls {
        tokio::spawn(crate::calls::run(service.clone()));
    }
    tokio::spawn(crate::agents::watch(service.clone()));
    crate::debuglink::refresh(&service);
    if cfg.clipboard_sync {
        crate::clipsync::start(service.clone());
    }
    crate::spam::start(&service, cfg.filter_spam);
    crate::tray::start(service.clone());
    crate::apps::menu::refresh(cfg.features.apps);
    crate::update::start(cfg.update_url.clone(), cfg.auto_update);
    let path = crate::socket_path();
    // A login service is stopped with SIGTERM; leave no socket behind for clients to hit.
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = crate::api::serve(service, &path) => r?,
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    crate::agents::shutdown();
    let _ = std::fs::remove_file(path);
    Ok(())
}

/// Where the service keeps its log. The window starts the service with its output thrown away,
/// so without this file there'd be nothing to attach to a bug report.
pub fn log_path() -> Option<std::path::PathBuf> {
    Some(dirs::state_dir()?.join("tether").join("tether.log"))
}

/// Past this the log moves to `tether.log.1` (replacing the older copy) and starts again, so it
/// never holds more than about twice this.
const LOG_LIMIT: u64 = 2 * 1024 * 1024;

/// A log file that rotates itself. Shared by every thread through the mutex; a write that fails
/// (disk full, folder removed) is dropped rather than stopping the service.
pub struct LogFile {
    path: std::path::PathBuf,
    file: std::sync::Mutex<Option<(std::fs::File, u64)>>,
}

impl LogFile {
    pub fn open(path: std::path::PathBuf) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = Self::open_file(&path)?;
        Ok(LogFile {
            path,
            file: std::sync::Mutex::new(Some(file)),
        })
    }

    fn open_file(path: &std::path::Path) -> std::io::Result<(std::fs::File, u64)> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        // `mode` only applies to a new file; an older one may have been readable by others.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        let len = f.metadata()?.len();
        Ok((f, len))
    }

    fn write_line(&self, buf: &[u8]) {
        use std::io::Write;
        let mut slot = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|(_, len)| *len >= LOG_LIMIT) {
            *slot = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
        }
        if slot.is_none() {
            *slot = Self::open_file(&self.path).ok();
        }
        if let Some((f, len)) = slot.as_mut() {
            if f.write_all(buf).is_ok() {
                *len += buf.len() as u64;
            }
        }
    }
}

pub struct LogWriter<'a>(&'a LogFile);

impl std::io::Write for LogWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write_line(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogFile {
    type Writer = LogWriter<'a>;
    fn make_writer(&'a self) -> Self::Writer {
        LogWriter(self)
    }
}

/// Logs to stderr (for a terminal or a login service's journal) and to the log file. RUST_LOG
/// still picks the level; info by default, which leaves message and notification text out.
pub fn init_logging() {
    use tracing_subscriber::{
        filter::Targets, layer::SubscriberExt, util::SubscriberInitExt, Layer,
    };
    let filter: Targets = std::env::var("RUST_LOG")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| Targets::new().with_default(tracing::Level::INFO));
    let file = log_path().and_then(|p| match LogFile::open(p.clone()) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("Can't write the log to {}: {e}", p.display());
            None
        }
    });
    let file_layer = file.map(|f| {
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(f)
            .boxed()
    });
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(file_layer)
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_rotates_and_stays_private() {
        let dir = std::env::temp_dir().join(format!("tether-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("tether.log");
        let log = LogFile::open(path.clone()).unwrap();
        let line = vec![b'x'; 64 * 1024];
        for _ in 0..(LOG_LIMIT / line.len() as u64 + 2) {
            log.write_line(&line);
        }
        let old = std::fs::metadata(path.with_extension("log.1"))
            .unwrap()
            .len();
        let now = std::fs::metadata(&path).unwrap().len();
        assert!(old >= LOG_LIMIT && now < LOG_LIMIT, "{old} {now}");
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }
}
