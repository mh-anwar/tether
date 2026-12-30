//! The Allow/Deny pop-up before an agent's text goes out.

use std::time::Duration;

use anyhow::Result;
use tether_core::Service;
use tracing::debug;

/// How long the Allow/Deny pop-up waits before it counts as Deny.
pub(super) const APPROVAL_WAIT: Duration = Duration::from_secs(60);

/// The user said no, or couldn't be asked.
#[derive(Debug)]
pub(super) struct Declined(pub(super) &'static str);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Declined {}

pub(super) fn declined_message(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Declined>().map(|d| d.0) {
        Some(NO_POPUPS) => "The text wasn't sent: Tether couldn't ask the user, because this desktop shows no pop-ups. The user can turn off \"Ask me before an agent sends a text\" in Settings > Agents.".into(),
        Some(TIMED_OUT) => "The text wasn't sent: the user didn't answer Tether's pop-up within a minute.".into(),
        Some(CODE_REFUSED) => "The user didn't allow this code on the phone, or didn't answer there within a minute. It wasn't sent.".into(),
        _ => "The user denied sending this text. It wasn't sent.".into(),
    }
}

const DENIED: &str = "You denied it";
const TIMED_OUT: &str = "No answer in time";
const NO_POPUPS: &str = "Couldn't show the pop-up";
pub(super) const CODE_REFUSED: &str = "Not allowed on the phone";

/// Asks the user with a desktop pop-up: Allow sends, Deny, closing it, no answer within
/// `APPROVAL_WAIT` or no notification server all refuse.
pub(super) async fn approve(
    summary: &str,
    svc: &Service,
    dev: &str,
    to: &str,
    body: &str,
) -> Result<()> {
    let phone = svc
        .devices()
        .into_iter()
        .find(|d| d.id == dev)
        .map(|d| d.name)
        .unwrap_or_default();
    let shown: String = body.chars().take(300).collect();
    let more = if body.chars().count() > 300 {
        "..."
    } else {
        ""
    };
    let text = format!("To {} from {phone}:\n{}{more}", escape(to), escape(&shown));
    let mut n = notify_rust::Notification::new();
    n.appname("Tether")
        .summary(summary)
        .body(&text)
        .icon(&std::env::var("FLATPAK_ID").unwrap_or_else(|_| "tether".into()))
        .action("allow", "Allow")
        .action("deny", "Deny")
        // Servers that honour it close the pop-up as the wait ends; the rest are closed below.
        .timeout(notify_rust::Timeout::Milliseconds(
            APPROVAL_WAIT.as_millis() as u32,
        ))
        .hint(notify_rust::Hint::Resident(true));
    let (id_tx, id_rx) = tokio::sync::oneshot::channel();
    let answer = tokio::task::spawn_blocking(move || {
        let handle = match n.show() {
            Ok(h) => h,
            Err(e) => {
                debug!("agent approval pop-up failed: {e}");
                let _ = id_tx.send(None);
                return None;
            }
        };
        let _ = id_tx.send(Some(handle.id()));
        let mut answer = None;
        handle.wait_for_action(|a| answer = Some(a == "allow"));
        Some(answer.unwrap_or(false))
    });
    let Ok(Some(id)) = id_rx.await else {
        return Err(Declined(NO_POPUPS).into());
    };
    match tokio::time::timeout(APPROVAL_WAIT, answer).await {
        Ok(Ok(Some(true))) => Ok(()),
        Ok(_) => Err(Declined(DENIED).into()),
        Err(_) => {
            close_popup(id).await;
            Err(Declined(TIMED_OUT).into())
        }
    }
}

async fn close_popup(id: u32) {
    let Ok(conn) = crate::bus::session().await else {
        return;
    };
    let _ = conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "CloseNotification",
            &(id,),
        )
        .await;
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
