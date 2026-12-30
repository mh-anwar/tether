//! Talking to desktop services over D-Bus: connections that can't hang, signals that can't pile up,
//! and text that is safe to put in a message.

use std::{collections::HashMap, num::NonZeroUsize, time::Duration};

use futures_util::StreamExt;
use tokio::sync::mpsc;
use zbus::{message::Type, Connection, MatchRule, Message, MessageStream, OwnedVariant};

pub const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
pub const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

pub type Props = HashMap<String, OwnedVariant>;

/// zbus waits forever for a reply by default, and the bus doesn't time calls out either: one
/// desktop service that hangs (a stuck notification server, a screensaver mid-restart) would stop
/// whatever awaited it until Tether restarts.
pub const METHOD_TIMEOUT: Duration = Duration::from_secs(5);

/// A new session bus connection whose method calls give up after `METHOD_TIMEOUT`.
pub async fn session() -> zbus::Result<Connection> {
    zbus::conn::Builder::session()
        .method_timeout(METHOD_TIMEOUT)
        .build()
        .await
}

/// The system bus, likewise.
pub async fn system() -> zbus::Result<Connection> {
    zbus::conn::Builder::system()
        .method_timeout(METHOD_TIMEOUT)
        .build()
        .await
}

/// Signals as they come in, read by a task of their own. zbus stops reading a connection while one
/// of its streams is full, and the replies to our own calls wait behind it: a loop that made a call
/// while signals poured in (a Bluetooth scan, a notification list being cleared) got no answer
/// until the call timed out.
pub struct Signals(Option<mpsc::UnboundedReceiver<Message>>);

impl Signals {
    /// Follows the signals that match any of `rules`. Without a connection, or on a bus that
    /// refuses a rule, nothing ever comes.
    pub async fn watch(conn: Option<&Connection>, rules: Vec<MatchRule<'static>>) -> Self {
        let Some(conn) = conn else {
            return Signals(None);
        };
        let mut streams = vec![];
        for rule in rules {
            match MessageStream::for_match_rule(rule, conn, NonZeroUsize::new(64)).await {
                Ok(s) => streams.push(s),
                Err(e) => tracing::debug!("signals not followed: {e}"),
            }
        }
        let mut all = futures_util::stream::select_all(streams);
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            // An error is the connection closing; the stream ends right after.
            while let Some(Ok(m)) = all.next().await {
                if tx.send(m).is_err() {
                    return;
                }
            }
        });
        Signals(Some(rx))
    }

    /// The next signal. Never returns once the bus is gone, so a `select!` waits on its other
    /// branches instead of spinning.
    pub async fn next(&mut self) -> Message {
        if let Some(rx) = &mut self.0 {
            if let Some(m) = rx.recv().await {
                return m;
            }
            self.0 = None;
        }
        std::future::pending().await
    }

    /// Forgets what is waiting: whoever reads everything again needs one wake-up per burst.
    pub fn drain(&mut self) {
        while self.0.as_mut().is_some_and(|rx| rx.try_recv().is_ok()) {}
    }
}

/// Every signal `sender` sends.
pub fn from_sender(sender: &'static str) -> Option<MatchRule<'static>> {
    MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(sender)
        .build()
        .ok()
}

/// The bus's note that the service called `name` appeared, went away or changed hands.
pub fn owner_changes(name: &'static str) -> Option<MatchRule<'static>> {
    MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg(0, name)
        .build()
        .ok()
}

pub fn text(p: &Props, k: &str) -> String {
    p.get(k)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .to_owned()
}

pub fn flag(p: &Props, k: &str) -> bool {
    p.get(k)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}

/// Text from the phone made fit for a D-Bus message: at most `max` characters and no control
/// characters but line breaks and tabs. A NUL isn't allowed in a D-Bus string, zbus doesn't check,
/// and the bus hangs up on a program that sends one: a single notification with a NUL in it ended
/// all pop-ups until Tether was restarted.
pub fn plain(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(max)
        .collect()
}

/// Many desktops read notification bodies and tray tooltips as a small subset of HTML.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The name the desktop knows Tether by: its desktop entry and its icon.
pub fn app_id() -> String {
    std::env::var("FLATPAK_ID").unwrap_or_else(|_| "tether".into())
}

/// Takes a pop-up off the screen.
pub async fn close_notification(conn: &Connection, id: u32) {
    let done = conn
        .call_method(
            Some(NOTIFICATIONS),
            NOTIFICATIONS_PATH,
            Some(NOTIFICATIONS),
            "CloseNotification",
            &(id,),
        )
        .await;
    if let Err(e) = done {
        tracing::debug!("pop-up not closed: {e}");
    }
}

/// A private bus for tests, so none of them touch the desktop's own services.
#[cfg(test)]
pub mod testing {
    use std::io::{BufRead, BufReader};

    pub struct Bus(std::process::Child, String);

    impl Bus {
        pub fn start() -> Option<Bus> {
            let mut child = std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .ok()?;
            let mut line = String::new();
            BufReader::new(child.stdout.take()?)
                .read_line(&mut line)
                .ok()?;
            Some(Bus(child, line.trim().to_string()))
        }

        pub async fn conn(&self) -> zbus::Connection {
            zbus::conn::Builder::address(self.1.as_str())
                .method_timeout(super::METHOD_TIMEOUT)
                .build()
                .await
                .unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
