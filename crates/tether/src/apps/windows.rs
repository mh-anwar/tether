//! The windows phone apps show in: starting scrcpy, one window per app, closing them.

use std::{process::Stdio, sync::Mutex, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tether_core::Service;
use tokio::{process::Command, sync::oneshot};
use tracing::warn;

use super::{
    adb, android_sdk, own_windows, pairing::random_hex, scrcpy_env, serial, tool, valid_package,
};

/// The last "ERROR:" line scrcpy printed, without its prefix.
pub(super) fn scrcpy_error(out: &str) -> String {
    out.lines()
        .rev()
        .find_map(|l| l.split_once("ERROR: ").map(|(_, e)| e.trim().to_string()))
        .unwrap_or_else(|| "The phone didn't answer. Try again.".into())
}

/// Opens one phone app in its own window, or the whole phone screen when `package` is None.
/// Waits briefly so an immediate failure (old Android, app gone) is reported instead of lost.
///
/// One window per app: opening an app that is already open doesn't start a second copy. Phones older
/// than Android 10 have no virtual displays, so their apps start on the phone's own screen and show in
/// the one "Phone screen" window instead.
pub async fn open(svc: &Service, package: Option<&str>, title: &str) -> Result<Value> {
    if crate::screen::active(svc).await {
        return crate::screen::open(svc, package).await;
    }
    open_adb(serial(svc).await?, package, title).await
}

pub(crate) async fn open_adb(serial: String, package: Option<&str>, title: &str) -> Result<Value> {
    if package.is_some_and(|p| !valid_package(p)) {
        bail!("not an app package name");
    }
    let prog = tool("scrcpy").ok_or_else(|| anyhow!("scrcpy isn't installed"))?;
    let own = own_windows(android_sdk(&serial).await);
    let key = if own { package } else { None };
    let title = if key.is_none() { "Phone screen" } else { title };
    let Some((id, close_rx)) = reserve_window(&serial, key, title) else {
        if let (false, Some(pkg)) = (own, package) {
            start_on_phone(&serial, pkg).await?;
            return Ok(json!({"opened": true, "sharedScreen": true}));
        }
        return Ok(json!({"opened": false, "alreadyOpen": true}));
    };
    let args = open_args(&serial, package, own, title);
    let log = std::env::temp_dir().join(format!("tether-scrcpy-{}.log", random_hex(6)));
    // The temp folder is shared with other users: never follow or reuse a file already there.
    let spawned = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&log)
        .context("creating scrcpy's log")
        .and_then(|err| {
            let mut cmd = Command::new(&prog);
            cmd.args(&args)
                .envs(scrcpy_env())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(err);
            die_with_parent(&mut cmd);
            cmd.spawn().context("starting scrcpy")
        });
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            forget_window(id);
            let _ = std::fs::remove_file(&log);
            return Err(e);
        }
    };
    let (done_tx, done_rx) = oneshot::channel::<(bool, String)>();
    tokio::spawn(async move {
        let status = tokio::select! {
            s = child.wait() => s.ok(),
            _ = close_rx => {
                let _ = child.kill().await;
                None
            }
        };
        forget_window(id);
        let out = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        let ok = status.is_none_or(|s| s.success());
        // Nobody waits any more once the window was up for a while: log it instead.
        if let Err((false, out)) = done_tx.send((ok, out)) {
            warn!("scrcpy stopped: {}", scrcpy_error(&out));
        }
    });
    let startup_wait = if std::env::var_os("TETHER_SCRCPY").is_some() {
        std::env::var("TETHER_TEST_SCRCPY_WAIT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&ms| ms > 0)
            .map(Duration::from_millis)
            .unwrap_or(Duration::from_secs(4))
    } else {
        Duration::from_secs(4)
    };
    match tokio::time::timeout(startup_wait, done_rx).await {
        Ok(Ok((false, out))) => {
            warn!("scrcpy exited: {}", out.lines().last().unwrap_or(""));
            bail!("{}", friendly_open_error(&out));
        }
        _ => Ok(json!({"opened": true, "sharedScreen": !own && package.is_some()})),
    }
}

/// App windows must close when the service stops, however it stops: `shutdown` and `quit` end
/// with `process::exit` (no destructors run, so `kill_on_drop` never fires), and a crash or SIGKILL
/// runs no code at all. The kernel's parent-death signal covers every case. It is tied to the thread
/// that spawned the child, which here is a Tokio worker that lives as long as the service.
pub(crate) fn die_with_parent(cmd: &mut Command) {
    // SAFETY: the closure runs between fork and exec and only makes async-signal-safe calls
    // (prctl, getppid, _exit), allocating nothing.
    let parent = std::process::id() as libc::pid_t;
    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            // The service may have died between fork and prctl; then nobody will signal us.
            if libc::getppid() != parent {
                libc::_exit(0);
            }
            Ok(())
        });
    }
}

fn open_args(serial: &str, package: Option<&str>, own: bool, title: &str) -> Vec<String> {
    let mut args = vec![
        "-s".to_string(),
        serial.to_string(),
        format!("--window-title={title}"),
    ];
    match package {
        Some(pkg) if own => {
            args.push("--new-display".into());
            args.push(format!("--start-app={pkg}"));
        }
        Some(pkg) => {
            args.push(format!("--start-app={pkg}"));
            args.push("--stay-awake".into());
        }
        None => args.push("--stay-awake".into()),
    }
    args
}

/// Brings an app to the front of the phone's own screen (already shown in the "Phone screen"
/// window). `monkey` with the launcher category starts an app the way tapping its icon does.
async fn start_on_phone(serial: &str, package: &str) -> Result<()> {
    let (ok, out) = adb(
        &[
            "-s",
            serial,
            "shell",
            "monkey",
            "-p",
            package,
            "-c",
            "android.intent.category.LAUNCHER",
            "1",
        ],
        Duration::from_secs(15),
    )
    .await?;
    if !ok || out.contains("No activities found") {
        bail!("The phone couldn't start this app.");
    }
    Ok(())
}

// ---- open app windows ----

struct Window {
    id: u64,
    serial: String,
    /// None: the whole phone screen.
    package: Option<String>,
    title: String,
    close: Option<oneshot::Sender<()>>,
}

static WINDOWS: Mutex<Vec<Window>> = Mutex::new(Vec::new());

fn open_windows() -> std::sync::MutexGuard<'static, Vec<Window>> {
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Claims the window for this app on this phone, checked and claimed under one lock so two opens at
/// once (the window and `tether apps`) can't both start scrcpy. None: it's open already.
fn reserve_window(
    serial: &str,
    package: Option<&str>,
    title: &str,
) -> Option<(u64, oneshot::Receiver<()>)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let mut list = open_windows();
    if list
        .iter()
        .any(|w| w.serial == serial && w.package.as_deref() == package)
    {
        return None;
    }
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (close, closed) = oneshot::channel();
    list.push(Window {
        id,
        serial: serial.to_string(),
        package: package.map(str::to_string),
        title: title.to_string(),
        close: Some(close),
    });
    Some((id, closed))
}

fn forget_window(id: u64) {
    open_windows().retain(|w| w.id != id);
}

/// The Phone screen window of Tether Screen (one per phone; every app shows in it). Returns false
/// when it's open already. The window closes with the service, like scrcpy's.
pub(crate) fn open_screen_window(
    phone: &str,
    spawn: impl FnOnce() -> Result<tokio::process::Child>,
) -> Result<bool> {
    let Some((id, close_rx)) = reserve_window(&format!("screen:{phone}"), None, "Phone screen")
    else {
        return Ok(false);
    };
    let mut child = match spawn() {
        Ok(c) => c,
        Err(e) => {
            forget_window(id);
            return Err(e);
        }
    };
    tokio::spawn(async move {
        tokio::select! {
            _ = child.wait() => {}
            _ = close_rx => { let _ = child.kill().await; }
        }
        forget_window(id);
    });
    Ok(true)
}

/// Closes Tether Screen's windows, after its pairing was forgotten.
pub(crate) fn close_screen_windows() {
    for w in open_windows()
        .iter_mut()
        .filter(|w| w.serial.starts_with("screen:"))
    {
        if let Some(tx) = w.close.take() {
            let _ = tx.send(());
        }
    }
}

/// The app windows open now, for the Apps page.
pub fn list() -> Value {
    json!(open_windows()
        .iter()
        .map(|w| json!({"package": w.package, "title": w.title}))
        .collect::<Vec<_>>())
}

/// Closes the window of one app (`package`), or the phone screen window when it's None.
pub fn close(package: Option<&str>) -> Value {
    let mut closed = 0;
    for w in open_windows()
        .iter_mut()
        .filter(|w| w.package.as_deref() == package)
    {
        if let Some(tx) = w.close.take() {
            let _ = tx.send(());
            closed += 1;
        }
    }
    json!({"closed": closed})
}

fn friendly_open_error(out: &str) -> String {
    let e = scrcpy_error(out);
    let lower = e.to_lowercase();
    if lower.contains("virtual display") || lower.contains("new display") {
        "Opening apps in their own window needs Android 10 or newer.".into()
    } else if lower.contains("display") && lower.contains("could not") {
        "Tether couldn't open a window on this desktop.".into()
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// The thread that spawned scrcpy ends (as all do when the service exits): the window goes too.
    #[test]
    fn app_windows_die_with_the_service() {
        let spawner = std::thread::spawn(|| -> Option<u32> {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?;
            rt.block_on(async {
                let mut cmd = Command::new("sleep");
                cmd.arg("60");
                die_with_parent(&mut cmd);
                let child = cmd.spawn().ok()?;
                let pid = child.id();
                std::mem::forget(child);
                pid
            })
        });
        let pid = spawner.join().unwrap().expect("sleep started");
        let gone = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|s| s.rsplit_once(") ").is_some_and(|(_, r)| r.starts_with('Z')))
                .unwrap_or(true)
        };
        let start = Instant::now();
        while !gone() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(gone(), "scrcpy outlived the thread that started it");
    }

    #[test]
    fn open_arguments() {
        let own = open_args("s1", Some("com.whatsapp"), true, "WhatsApp");
        assert_eq!(
            own,
            [
                "-s",
                "s1",
                "--window-title=WhatsApp",
                "--new-display",
                "--start-app=com.whatsapp"
            ]
        );
        let shared = open_args("s1", Some("com.whatsapp"), false, "Phone screen");
        assert!(shared.contains(&"--start-app=com.whatsapp".to_string()));
        assert!(!shared.contains(&"--new-display".to_string()));
        assert!(!open_args("s1", None, true, "Phone screen").contains(&"--new-display".to_string()));
    }

    #[test]
    fn one_window_per_app() {
        let (id, mut closed) = reserve_window("unit-a", Some("com.x"), "X").unwrap();
        assert!(reserve_window("unit-a", Some("com.x"), "X").is_none());
        let (other, _) = reserve_window("unit-b", Some("com.x"), "X").unwrap();
        let (screen, _) = reserve_window("unit-a", None, "Phone screen").unwrap();
        assert!(closed.try_recv().is_err());
        assert!(close(Some("com.x"))["closed"].as_u64() >= Some(2));
        assert!(closed.try_recv().is_ok());
        for i in [id, other, screen] {
            forget_window(i);
        }
        let (again, _) = reserve_window("unit-a", Some("com.x"), "X").unwrap();
        forget_window(again);
    }
}
