//! The phone's debugging connection (adb), shared with an agent on another computer.
//!
//! Tether already keeps adb connected to the phone (apps.rs). With "Debug my phone" on and a server
//! named in Settings > Agents, the service holds one SSH connection to that server and forwards a
//! private Unix socket there to this computer's adb. The server needs no pairing of its own and never
//! sees the phone's network, so it works from anywhere this computer can reach. A socket rather than a
//! port, because every account on a shared server can open a loopback port. See docs/agents.md.

use std::{
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tether_core::Service;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    task::JoinHandle,
};
use tracing::{info, warn};

use crate::{agents::shell_quote, config::Config};

const READY: &str = "tether-ready";
const READY_WITHIN: Duration = Duration::from_secs(30);
/// How often the phone's connection is looked at while the link is up.
const CHECK_PHONE: Duration = Duration::from_secs(15);
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MOST: Duration = Duration::from_secs(120);
/// What the server is told while the phone itself is away.
const NO_PHONE: &str = "-";

#[derive(Clone, PartialEq)]
enum State {
    Off,
    Connecting,
    Connected { phone: bool },
    Failed(String),
}

struct Link {
    server: String,
    state: State,
    task: Option<JoinHandle<()>>,
}

static LINK: Mutex<Link> = Mutex::new(Link {
    server: String::new(),
    state: State::Off,
    task: None,
});

fn link() -> std::sync::MutexGuard<'static, Link> {
    LINK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Records a change for `server`, unless the link has moved on to another one meanwhile.
fn set(server: &str, state: State) {
    {
        let mut l = link();
        if l.server != server || l.state == state {
            return;
        }
        l.state = state;
    }
    changed();
}

fn changed() {
    // The window reloads Settings > Agents on this event.
    crate::api::ui_event(json!({"event": "agent_activity"}));
}

/// None in a Flatpak: the sandbox can't read the user's SSH keys or known servers.
fn ssh() -> Option<std::path::PathBuf> {
    if crate::flatpak::active() {
        return None;
    }
    match std::env::var_os("TETHER_SSH").filter(|p| !p.is_empty()) {
        Some(p) => Some(p.into()),
        None => crate::exec::which("ssh"),
    }
}

pub fn status() -> Value {
    let l = link();
    let (state, phone, error) = match &l.state {
        State::Off => ("off", false, None),
        State::Connecting => ("connecting", false, None),
        State::Connected { phone } => ("connected", *phone, None),
        State::Failed(e) => ("failed", false, Some(e.clone())),
    };
    json!({"available": ssh().is_some(), "state": state, "phone": phone, "error": error})
}

/// Something `ssh` takes as a destination and can't mistake for an option.
pub fn valid_server(s: &str) -> bool {
    !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@:/[]".contains(c))
}

/// Starts, moves or stops the link to match the settings. Called at start and after each change.
pub fn refresh(svc: &Service) {
    let wanted = match Config::load() {
        Ok(c) if c.agents_enabled && c.agents_debug && c.features.apps => c.debug_server,
        Ok(_) => String::new(),
        Err(e) => {
            warn!("debug link: {e:#}");
            String::new()
        }
    };
    {
        let mut l = link();
        if l.server == wanted {
            return;
        }
        // Dropping the task kills its ssh, which closes the socket on the server.
        if let Some(t) = l.task.take() {
            t.abort();
        }
        l.server = wanted.clone();
        l.state = State::Off;
        if !wanted.is_empty() {
            l.state = State::Connecting;
            l.task = Some(tokio::spawn(keep(svc.clone(), wanted)));
        }
    }
    changed();
}

async fn keep(svc: Service, server: String) {
    let mut wait = RETRY_FIRST;
    loop {
        let started = Instant::now();
        let e = match hold(&svc, &server).await {
            Ok(()) => anyhow!("The connection to {server} closed."),
            Err(e) => e,
        };
        warn!("debug link: {e:#}");
        set(&server, State::Failed(e.to_string()));
        if started.elapsed() > RETRY_MOST {
            wait = RETRY_FIRST;
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(RETRY_MOST);
    }
}

/// One SSH connection, from start to end.
async fn hold(svc: &Service, server: &str) -> Result<()> {
    let prog = ssh().ok_or_else(|| anyhow!("SSH isn't installed on this computer."))?;
    let socket = format!("/tmp/tether-{}.sock", uuid::Uuid::new_v4().simple());
    let mut cmd = Command::new(prog);
    cmd.args(ssh_args(server, &socket, crate::apps::adb_port()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::apps::windows::die_with_parent(&mut cmd);
    let mut child = cmd.spawn()?;
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        bail!("Couldn't start SSH.");
    };
    // Read all along, so a chatty server can't fill the pipe and stall ssh. Only the end is kept.
    let errors = tokio::spawn(async move {
        let (mut kept, mut buf) = (Vec::new(), [0u8; 1024]);
        while let Ok(n @ 1..) = stderr.read(&mut buf).await {
            kept.extend_from_slice(&buf[..n]);
            let extra = kept.len().saturating_sub(4096);
            kept.drain(..extra);
        }
        String::from_utf8_lossy(&kept).into_owned()
    });
    let mut lines = BufReader::new(stdout).lines();
    // A login script may print first.
    let ready = tokio::time::timeout(READY_WITHIN, async {
        while let Ok(Some(l)) = lines.next_line().await {
            if l.trim() == READY {
                return true;
            }
        }
        false
    })
    .await;
    match ready {
        Ok(true) => {}
        Ok(false) => {
            let said = tokio::time::timeout(Duration::from_secs(5), errors)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            bail!(explain(server, &said));
        }
        Err(_) => bail!("{server} didn't answer."),
    }
    info!("debug link: connected");
    let mut told = None;
    let mut tick = tokio::time::interval(CHECK_PHONE);
    loop {
        tokio::select! {
            _ = child.wait() => return Ok(()),
            _ = tick.tick() => {}
        }
        let serial = crate::apps::debug_serial(svc)
            .await
            .unwrap_or_else(|| NO_PHONE.into());
        if told.as_ref() != Some(&serial) {
            if stdin
                .write_all(format!("{serial}\n").as_bytes())
                .await
                .is_err()
            {
                return Ok(());
            }
            told = Some(serial.clone());
        }
        set(
            server,
            State::Connected {
                phone: serial != NO_PHONE,
            },
        );
    }
}

fn ssh_args(server: &str, socket: &str, port: u16) -> Vec<String> {
    // Never through a shared connection (ControlMaster): the forward would live on in the shared
    // process after ours ends, so turning the switch off wouldn't cut the server off.
    let mut args: Vec<String> = ["-T", "-S", "none"].map(String::from).to_vec();
    for o in [
        "ControlMaster=no",
        "BatchMode=yes",
        "ConnectTimeout=15",
        "ExitOnForwardFailure=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "ForwardAgent=no",
        "ForwardX11=no",
    ] {
        args.extend(["-o".into(), o.into()]);
    }
    args.extend(["-R".into(), format!("{socket}:127.0.0.1:{port}")]);
    args.extend([
        "--".into(),
        server.into(),
        format!("exec sh -c {}", shell_quote(&remote_script(socket))),
    ]);
    args
}

/// Runs on the server for as long as the link is up. It installs `tether-adb`, then takes the
/// phone's current adb serial from its input, one per line, and tidies up when the input ends.
fn remote_script(socket: &str) -> String {
    format!(
        r#"umask 077
d="$HOME/.tether"; b="$HOME/.local/bin"
mkdir -p "$d" "$b" || exit 1
[ ! -S {socket} ] || chmod 600 {socket}
cat > "$b/tether-adb.$$" <<"TETHER_EOF" || exit 1
{REMOTE_ADB}TETHER_EOF
chmod 755 "$b/tether-adb.$$" && mv -f "$b/tether-adb.$$" "$b/tether-adb" || exit 1
echo {READY}
while read -r serial; do
  printf "%s\n" "$$" {socket} "$serial" > "$d/phone.$$" && mv -f "$d/phone.$$" "$d/phone"
done
read -r pid 2>/dev/null < "$d/phone" && [ "$pid" = "$$" ] && rm -f "$d/phone"
rm -f {socket}
"#
    )
}

/// adb by itself, pointed at a dead socket, starts an empty server there and reports no phone; this
/// says what is wrong instead.
const REMOTE_ADB: &str = r#"#!/bin/sh
# Written by Tether: adb for the phone connected to the computer that runs Tether.
{ read -r pid && read -r sock && read -r serial; } 2>/dev/null < "$HOME/.tether/phone"
if [ -z "$pid" ] || ! kill -0 "$pid" 2>/dev/null; then
  echo "tether-adb: no link to the computer with the phone. Tether must be running there, with \"Debug my phone\" on and this server set in Settings > Agents." >&2
  exit 1
fi
case "$1" in kill-server|start-server)
  echo "tether-adb: the adb server runs on the computer with the phone, and Tether looks after it." >&2
  exit 1 ;;
esac
if [ "$serial" = - ]; then
  echo "tether-adb: the link is up, but the phone is away. Ask its owner to turn on Wireless debugging (Settings > Developer options), on the same network as their computer." >&2
  exit 1
fi
if ! command -v adb >/dev/null 2>&1; then
  echo "tether-adb: install adb (Android platform tools) on this server first." >&2
  exit 127
fi
export ADB_SERVER_SOCKET="localfilesystem:$sock" ANDROID_SERIAL="$serial"
exec adb "$@"
"#;

/// ssh's complaint as a sentence for the settings screen.
fn explain(server: &str, said: &str) -> String {
    let has = |s: &str| said.contains(s);
    if has("Host key verification failed") {
        format!("This computer doesn't know {server} yet, or its key changed. Connect to it once with SSH to confirm it's the right one.")
    } else if has("Permission denied") {
        format!("{server} didn't accept this computer's SSH key.")
    } else if has("Could not resolve") {
        format!("Can't find a server called {server}.")
    } else if has("forwarding failed") {
        format!("{server} doesn't allow SSH forwarding, which this needs.")
    } else if has("timed out") || has("refused") || has("No route") || has("unreachable") {
        format!("{server} isn't answering.")
    } else {
        match said.lines().rev().find(|l| !l.trim().is_empty()) {
            Some(l) => format!("Couldn't connect to {server}: {}", l.trim()),
            None => format!("Couldn't connect to {server}."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_cannot_be_options() {
        for ok in ["", "devbox", "me@10.0.0.2", "ssh://me@host:2222"] {
            assert!(valid_server(ok), "{ok}");
        }
        for bad in ["-oProxyCommand=x", "a b", "host;id", "$(id)", "a\nb"] {
            assert!(!valid_server(bad), "{bad}");
        }
    }

    #[test]
    fn link_has_its_own_connection_and_a_private_socket() {
        let a = ssh_args("me@host", "/tmp/t.sock", 5037);
        let all = a.join(" ");
        assert!(all.starts_with("-T -S none -o ControlMaster=no"));
        assert!(all.contains("-R /tmp/t.sock:127.0.0.1:5037 -- me@host exec sh -c "));
    }

    #[test]
    fn ssh_errors_read_as_sentences() {
        assert!(explain("h", "me@h: Permission denied (publickey).").contains("SSH key"));
        assert!(explain("h", "Host key verification failed.").contains("doesn't know h"));
        assert_eq!(explain("h", "odd\n\n"), "Couldn't connect to h: odd");
    }
}
