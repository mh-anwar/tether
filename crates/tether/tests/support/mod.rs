// Each test file uses a different part of this module.
#![allow(dead_code)]
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::BufRead,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tether_core::sim::{Result, Simulator};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

pub const WAIT: Duration = Duration::from_secs(8);
pub struct Daemon {
    pub dir: PathBuf,
    child: Child,
    pub port: u16,
    mdns: bool,
    env: Vec<(String, std::ffi::OsString)>,
    bin: PathBuf,
}
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
pub async fn start_daemon() -> Result<Daemon> {
    start_daemon_with_mdns(false).await
}
pub async fn start_daemon_with_mdns(mdns: bool) -> Result<Daemon> {
    start_daemon_with(mdns, &[]).await
}
/// A daemon with extra environment variables (stand-in helpers for phone apps, for example).
pub async fn start_daemon_with(mdns: bool, env: &[(&str, &std::ffi::OsStr)]) -> Result<Daemon> {
    start_daemon_configured(mdns, env, json!({})).await
}
/// A daemon with extra config.json keys (features turned off, for example).
pub async fn start_daemon_configured(
    mdns: bool,
    env: &[(&str, &std::ffi::OsStr)],
    extra: Value,
) -> Result<Daemon> {
    let dir = PathBuf::from(format!(
        "/tmp/ts-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    ));
    for part in ["cfg/tether", "data", "run", "downloads"] {
        std::fs::create_dir_all(dir.join(part))?;
    }
    let mut config = json!({"mdns":mdns, "device_name":"Integration test", "clipboard_sync":false, "mirror_notifications":false, "auto_update":false, "downloads_dir":dir.join("downloads")});
    if let (Some(c), Some(extra)) = (config.as_object_mut(), extra.as_object()) {
        c.extend(extra.clone());
    }
    std::fs::write(dir.join("cfg/tether/config.json"), config.to_string())?;
    let env: Vec<(String, std::ffi::OsString)> = env
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_os_string()))
        .collect();
    // Reserve a unique TCP+UDP port per test in this process, and retry once if another process
    // grabs the ephemeral port in the brief window before the daemon binds it.
    let mut last_err = None;
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_tether"));
    for _ in 0..3 {
        let port = pick_port()?;
        let child = spawn(&bin, &dir, port, mdns, &env)?;
        let daemon = Daemon {
            bin: bin.clone(),
            dir: dir.clone(),
            child,
            port,
            mdns,
            env: env.clone(),
        };
        match daemon.ready().await {
            Ok(()) => return Ok(daemon),
            Err(e) if e.to_string().contains("Address already in use") => {
                // Keep `dir` alive for the retry (Daemon::drop removes it otherwise).
                let mut d = daemon;
                let _ = d.child.kill();
                let _ = d.child.wait();
                d.dir = PathBuf::new();
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| "daemon startup failed".into()))
}

fn pick_port() -> std::io::Result<u16> {
    use std::{
        collections::HashSet,
        sync::{Mutex, OnceLock},
    };
    static USED: OnceLock<Mutex<HashSet<u16>>> = OnceLock::new();
    let used = USED.get_or_init(|| Mutex::new(HashSet::new()));
    loop {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        if let Ok(udp) = std::net::UdpSocket::bind(("0.0.0.0", port)) {
            let mut guard = used.lock().unwrap_or_else(|e| e.into_inner());
            if guard.insert(port) {
                drop(udp);
                drop(listener);
                return Ok(port);
            }
        }
    }
}

/// A daemon running from a copy in `<dir>/bin`, as an `install.sh` install does, so it may update
/// itself. No systemd in reach: `tether update` must never restart the developer's own service.
pub async fn start_installed_daemon(extra: Value) -> Result<Daemon> {
    let mut d = start_daemon_configured(false, &[], extra).await?;
    let bin = d.dir.join("bin");
    std::fs::create_dir_all(&bin)?;
    for name in ["tether", "tether-app"] {
        std::fs::copy(env!("CARGO_BIN_EXE_tether"), bin.join(name))?;
    }
    d.env = vec![(
        "DBUS_SESSION_BUS_ADDRESS".into(),
        "unix:path=/nonexistent/tether-test-bus".into(),
    )];
    d.bin = bin.join("tether");
    d.restart().await?;
    Ok(d)
}

fn spawn(
    bin: &std::path::Path,
    dir: &std::path::Path,
    port: u16,
    mdns: bool,
    env: &[(String, std::ffi::OsString)],
) -> std::io::Result<Child> {
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("daemon.log"))?;
    command(bin, dir, port, mdns, env)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()
}

/// `bin` with the test's own folders and port.
fn command(
    bin: &std::path::Path,
    dir: &std::path::Path,
    port: u16,
    mdns: bool,
    env: &[(String, std::ffi::OsString)],
) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env("XDG_CONFIG_HOME", dir.join("cfg"))
        .env("XDG_DATA_HOME", dir.join("data"))
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        // The daemon's log file, kept out of the real ~/.local/state.
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("TETHER_PORT", port.to_string())
        .env("TOKIO_WORKER_THREADS", "2")
        // Loopback only, so a real phone or KDE Connect on the LAN can't find or join a test run.
        // The mDNS test needs the real network and is the one exception.
        .env("TETHER_BIND", if mdns { "0.0.0.0" } else { "127.0.0.1" })
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("FLATPAK_ID");
    cmd
}

impl Daemon {
    async fn ready(&self) -> Result<()> {
        tokio::time::timeout(WAIT, async {
            loop {
                if self.call("identity", json!({})).await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .map_err(|e| {
            format!(
                "daemon startup: {e}: {}",
                std::fs::read_to_string(self.dir.join("daemon.log")).unwrap_or_default()
            )
        })?;
        Ok(())
    }
    /// Stops the service and starts it again on the same folders and port, as an update does.
    pub async fn restart(&mut self) -> Result<()> {
        self.child.kill()?;
        self.child.wait()?;
        self.child = spawn(&self.bin, &self.dir, self.port, self.mdns, &self.env)?;
        self.ready().await
    }
    /// The `tether` command of a `start_installed_daemon` install.
    pub async fn installed_cli(&self, args: &[&str]) -> Result<std::process::Output> {
        let mut cmd = command(&self.bin, &self.dir, self.port, self.mdns, &self.env);
        cmd.args(args).stdin(Stdio::null());
        let out = tokio::process::Command::from(cmd)
            .kill_on_drop(true)
            .output();
        Ok(tokio::time::timeout(Duration::from_secs(40), out).await??)
    }
    /// Asks the service to stop the way systemd does.
    pub fn terminate(&self) -> Result<()> {
        let sent = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()?;
        sent.success().then_some(()).ok_or("kill failed".into())
    }
    /// Waits for the service to end by itself; its exit status, or None if it's still running.
    pub async fn exited(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let end = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < end {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Some(status);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    }
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        tokio::time::timeout(WAIT, async {
            let mut stream = UnixStream::connect(self.dir.join("run/tether/tether.sock")).await?;
            stream
                .write_all(
                    format!("{}\n", json!({"id":1,"method":method,"params":params})).as_bytes(),
                )
                .await?;
            let mut lines = BufReader::new(stream).lines();
            while let Some(line) = lines.next_line().await? {
                let reply: Value = serde_json::from_str(&line)?;
                if reply["id"] == 1 {
                    if let Some(error) = reply.get("error") {
                        return Err(format!("{method}: {error}").into());
                    }
                    return Ok(reply["result"].clone());
                }
            }
            Err("API closed".into())
        })
        .await?
    }
    pub async fn device_call(
        &self,
        sim: &Simulator,
        method: &str,
        mut params: Value,
    ) -> Result<Value> {
        params["device"] = json!(sim.identity().device_id);
        self.call(method, params).await
    }
    pub async fn until(
        &self,
        method: &str,
        params: Value,
        check: impl Fn(&Value) -> bool,
    ) -> Result<Value> {
        tokio::time::timeout(WAIT, async {
            loop {
                let result = self.call(method, params.clone()).await?;
                if check(&result) {
                    return Ok(result);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?
    }
    pub async fn pair_state(&self, sim: &Simulator, state: &str) -> Result<Value> {
        self.until("devices", json!({}), |v| {
            v.as_array().is_some_and(|a| {
                a.iter()
                    .any(|d| d["id"] == sim.identity().device_id && d["pair"] == state)
            })
        })
        .await
    }
    pub async fn sim(&self) -> Result<Simulator> {
        let sim = Simulator::new(self.dir.join("phone")).await?;
        sim.connect(([127, 0, 0, 1], self.port).into()).await?;
        self.pair_state(&sim, "unpaired").await?;
        Ok(sim)
    }
    pub async fn paired(&self) -> Result<Simulator> {
        let sim = self.sim().await?;
        sim.pair().await?;
        self.pair_state(&sim, "requested_by_peer").await?;
        let mark = sim.received().len();
        self.device_call(&sim, "accept", json!({})).await?;
        self.pair_state(&sim, "paired").await?;
        self.greeted_and_answered(&sim, mark).await?;
        Ok(sim)
    }
    /// The simulator greets right after it learns it is paired, ending with its player list, which
    /// we answer with a now-playing request, which it answers in turn. Until then, packets of the greeting can still be on
    /// their way, and a packet from a device that is no longer paired cancels its pairing request
    /// (as upstream), so a test that re-pairs straight away would lose its request.
    pub async fn greeted_and_answered(&self, sim: &Simulator, mark: usize) -> Result<()> {
        sim.wait_for(
            "kdeconnect.mpris.request",
            json!({"requestNowPlaying": true}),
            mark,
            WAIT,
        )
        .await?;
        // ... and the simulator answers with the track and then the cover, the last packets of the exchange.
        self.until(
            "device_data",
            json!({"device": sim.identity().device_id}),
            |v| {
                v["media"]
                    .as_object()
                    .is_some_and(|m| m.values().any(|p| p["art_path"].is_string()))
            },
        )
        .await?;
        Ok(())
    }
}

/// A pop-up a daemon asked the stand-in desktop to show.
#[derive(Clone, Debug)]
pub struct Shown {
    pub id: u32,
    pub summary: String,
    pub body: String,
    pub actions: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Notifier {
    Works,
    /// Takes the call and never answers it, like a desktop shell that froze.
    Hangs,
}

/// A session bus of its own with a stand-in notification server. Pass `address` to the daemon as
/// `DBUS_SESSION_BUS_ADDRESS`.
pub struct Desktop {
    bus: Child,
    pub address: String,
    conn: zbus::Connection,
    shown: Arc<Mutex<Vec<Shown>>>,
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.bus.kill();
        let _ = self.bus.wait();
    }
}

struct Server(Arc<Mutex<Vec<Shown>>>, Notifier);

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)] // The D-Bus method's own signature.
    async fn notify(
        &self,
        _app: String,
        _replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: HashMap<String, zbus::OwnedVariant>,
        _timeout: i32,
    ) -> u32 {
        let id = {
            let mut shown = self.0.lock().unwrap();
            let id = shown.len() as u32 + 1;
            shown.push(Shown {
                id,
                summary,
                body,
                actions,
            });
            id
        };
        if self.1 == Notifier::Hangs {
            std::future::pending::<()>().await;
        }
        id
    }
    fn close_notification(&self, _id: u32) {}
}

impl Desktop {
    /// None where dbus-daemon isn't installed; the caller skips.
    pub async fn start(kind: Notifier) -> Result<Option<Desktop>> {
        let Ok(mut bus) = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
        else {
            eprintln!("SKIP: dbus-daemon isn't installed");
            return Ok(None);
        };
        let mut address = String::new();
        std::io::BufReader::new(bus.stdout.take().ok_or("no bus output")?)
            .read_line(&mut address)?;
        let address = address.trim().to_string();
        let shown = Arc::new(Mutex::new(Vec::new()));
        let conn = zbus::conn::Builder::address(address.as_str())
            .serve_at(
                "/org/freedesktop/Notifications",
                Server(shown.clone(), kind),
            )
            .name("org.freedesktop.Notifications")
            .build()
            .await?;
        Ok(Some(Desktop {
            bus,
            address,
            conn,
            shown,
        }))
    }

    /// The first pop-up from number `skip` on that `check` accepts.
    pub async fn pop_up(&self, skip: usize, check: impl Fn(&Shown) -> bool) -> Result<Shown> {
        for _ in 0..200 {
            let found = self
                .shown
                .lock()
                .unwrap()
                .iter()
                .skip(skip)
                .find(|s| check(s))
                .cloned();
            if let Some(s) = found {
                return Ok(s);
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        Err(format!("no such pop-up: {:?}", self.shown.lock().unwrap()).into())
    }

    pub fn count(&self) -> usize {
        self.shown.lock().unwrap().len()
    }

    /// Clicks a pop-up's button.
    pub async fn click(&self, id: u32, action: &str) -> Result<()> {
        self.conn
            .emit_signal(
                None::<()>,
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "ActionInvoked",
                &(id, action),
            )
            .await?;
        Ok(())
    }
}
