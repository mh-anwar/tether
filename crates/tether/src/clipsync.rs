//! Two-way clipboard sync, run by the daemon so it works with the window closed.
//!
//! On X11 the X server says when the clipboard gets a new owner (XFixes), so the clipboard is read
//! only after a copy. Wayland has no such signal for background apps that arboard exposes, so there a
//! thread reads it once a second. The clipboard handle lives on that thread for the daemon's life:
//! on X11 our copied text exists only while its owner does. Contents are never logged.
//!
//! Limits: GNOME on Wayland doesn't let background apps read the clipboard (no data-control
//! protocol); phone-to-desktop still works there only while Tether's window is focused.

use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

use tether_core::{plugins, plugins::Update, Event, PairState, Service};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, info};

const POLL: Duration = Duration::from_millis(1000);
/// Big clipboards (a whole document) aren't worth sending to a phone.
const MAX_LEN: usize = 256 * 1024;

/// Whether sync is running; the window reads it to avoid copying phone text a second time.
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The X server tells us about copies, so there's no need to poll.
static X11_EVENTS: AtomicBool = AtomicBool::new(false);

enum Msg {
    /// Text from the phone to put on this computer's clipboard.
    Phone(String),
    /// Something was copied here.
    Changed,
}

/// The desktop clipboard's text as last seen, and when it changed (Unix ms; 0 = unknown, as it
/// is for whatever was there before we started watching). Sent and compared in
/// `kdeconnect.clipboard.connect`, so a phone reconnecting with an older clipboard doesn't
/// overwrite a newer copy made here, and vice versa.
#[derive(Default)]
struct Current {
    text: Option<String>,
    changed_at: i64,
}

type Shared = Arc<Mutex<Current>>;

fn current(shared: &Shared) -> std::sync::MutexGuard<'_, Current> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn start(service: Service) {
    let (to_desk, from_phone) = mpsc::channel::<Msg>();
    if crate::tray::x11_session() {
        watch_x11(to_desk.clone());
    }
    let (to_phone, mut changed) = tokio::sync::mpsc::unbounded_channel::<String>();
    let shared: Shared = Arc::default();
    let thread_shared = shared.clone();
    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || clipboard_thread(from_phone, to_phone, thread_shared))
        .ok();

    // Desktop -> phones.
    let svc = service.clone();
    tokio::spawn(async move {
        while let Some(text) = changed.recv().await {
            for d in svc.devices() {
                if d.connected && d.pair == PairState::Paired {
                    if let Err(e) = svc.send(&d.id, plugins::clipboard(&text)) {
                        debug!("clipboard to {}: {e}", d.name);
                    }
                }
            }
        }
    });

    // Phone -> desktop, and our clipboard to each phone as it connects.
    tokio::spawn(async move {
        let mut events = service.subscribe();
        let mut connected: HashSet<String> = HashSet::new();
        loop {
            match events.recv().await {
                Ok(Event::Update {
                    update: Update::Clipboard { content, timestamp },
                    ..
                }) => {
                    if let Some(theirs) = timestamp {
                        let ours = current(&shared).changed_at;
                        if !plugins::clipboard_connect_wins(theirs, ours) {
                            continue;
                        }
                    }
                    if to_desk.send(Msg::Phone(content)).is_err() {
                        return;
                    }
                }
                Ok(Event::Device(d)) => {
                    let up = d.connected && d.pair == PairState::Paired;
                    if !up {
                        connected.remove(&d.id);
                    } else if connected.insert(d.id.clone()) {
                        let packet = {
                            let cur = current(&shared);
                            // Like Android, say nothing until we have seen the clipboard.
                            cur.text
                                .as_ref()
                                .filter(|t| t.len() <= MAX_LEN && !crate::codes::clip::is_secret(t))
                                .map(|t| plugins::clipboard_connect(t, cur.changed_at))
                        };
                        if let Some(p) = packet {
                            if let Err(e) = service.send(&d.id, p) {
                                debug!("clipboard to {}: {e}", d.name);
                            }
                        }
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
}

/// Asks the X server for a note each time the clipboard changes hands (every copy sets a new owner).
/// The thread sleeps until then.
fn watch_x11(tx: mpsc::Sender<Msg>) {
    use x11rb::{
        connection::Connection,
        protocol::{xfixes, xfixes::ConnectionExt as _, xproto::ConnectionExt as _, Event},
    };
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return;
    };
    let setup = || -> Result<(), Box<dyn std::error::Error>> {
        conn.xfixes_query_version(5, 0)?.reply()?;
        let root = conn.setup().roots[screen].root;
        let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        conn.xfixes_select_selection_input(
            root,
            clipboard,
            xfixes::SelectionEventMask::SET_SELECTION_OWNER
                | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )?;
        conn.flush()?;
        Ok(())
    };
    if let Err(e) = setup() {
        debug!("clipboard: no X11 change events ({e}); reading it every second");
        return;
    }
    X11_EVENTS.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name("clipboard-x11".into())
        .spawn(move || loop {
            match conn.wait_for_event() {
                Ok(Event::XfixesSelectionNotify(_)) => {
                    if tx.send(Msg::Changed).is_err() {
                        return;
                    }
                }
                Ok(_) => {}
                Err(_) => {
                    // The X server went away: back to reading every second.
                    X11_EVENTS.store(false, Ordering::Relaxed);
                    let _ = tx.send(Msg::Changed);
                    return;
                }
            }
        });
    if spawned.is_err() {
        X11_EVENTS.store(false, Ordering::Relaxed);
    }
}

fn clipboard_thread(
    from_phone: mpsc::Receiver<Msg>,
    to_phone: tokio::sync::mpsc::UnboundedSender<String>,
    shared: Shared,
) {
    let mut clip: Option<arboard::Clipboard> = None;
    let mut last: Option<String> = None;
    let mut baselined = false;
    let mut warned = false;
    loop {
        // Retry until a display is reachable: at login the service can start before the session.
        if clip.is_none() {
            match arboard::Clipboard::new() {
                Ok(c) => {
                    info!("clipboard sync on");
                    ACTIVE.store(true, Ordering::Relaxed);
                    clip = Some(c);
                }
                Err(e) => {
                    if !warned {
                        info!("clipboard not reachable yet ({e}); retrying");
                        warned = true;
                    }
                }
            }
        }
        // Polled until the first read, which only records what was there before.
        let next = if clip.is_some() && baselined && X11_EVENTS.load(Ordering::Relaxed) {
            from_phone
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } else {
            from_phone.recv_timeout(POLL)
        };
        match next {
            Ok(Msg::Changed) => {}
            Ok(Msg::Phone(text)) => {
                if let Some(c) = clip.as_mut() {
                    if c.set_text(text.clone()).is_ok() {
                        // Remember what the clipboard now reports (it may normalise line endings),
                        // so the next poll doesn't send it straight back to the phone.
                        last = Some(c.get_text().unwrap_or(text));
                        baselined = true;
                        *current(&shared) = Current {
                            text: last.clone(),
                            changed_at: tether_core::packet::now_millis(),
                        };
                    } else {
                        // Display gone (session ended, compositor restarted): reconnect, and let
                        // the window copy in the meantime.
                        ACTIVE.store(false, Ordering::Relaxed);
                        clip = None;
                    }
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let Some(c) = clip.as_mut() else { continue };
        // Empty or not text (an image, files) reads as None.
        let now = c.get_text().ok().filter(|t| !t.is_empty());
        if !baselined {
            // What was there before we started watching wasn't copied for the phone.
            baselined = true;
            last = now;
            current(&shared).text = last.clone();
            continue;
        }
        if now == last {
            continue;
        }
        last = now.clone();
        *current(&shared) = Current {
            text: now.clone(),
            changed_at: tether_core::packet::now_millis(),
        };
        // A two-factor code copied here stays on this computer (codes::clip).
        if let Some(text) = now.filter(|t| t.len() <= MAX_LEN && !crate::codes::clip::is_secret(t))
        {
            if to_phone.send(text).is_err() {
                return;
            }
        }
    }
}

/// A login service may start without the session's display variables (common on i3 and other
/// setups that don't import them into systemd). Point at the usual sockets if they exist.
/// Call before any other thread starts: changing the environment isn't thread-safe.
pub fn guess_display_env() {
    let runtime = dirs::runtime_dir();
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        if let Some(r) = &runtime {
            if r.join("wayland-0").exists() {
                std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
            }
        }
    }
    if std::env::var_os("DISPLAY").is_none() && std::path::Path::new("/tmp/.X11-unix/X0").exists() {
        std::env::set_var("DISPLAY", ":0");
        if std::env::var_os("XAUTHORITY").is_none() {
            // GDM keeps the cookie here; other display managers use ~/.Xauthority, Xlib's default.
            if let Some(gdm) = runtime
                .map(|r| r.join("gdm/Xauthority"))
                .filter(|p| p.exists())
            {
                std::env::set_var("XAUTHORITY", gdm);
            }
        }
    }
}
