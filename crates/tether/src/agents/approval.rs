//! The Allow/Deny pop-up before an agent's text goes out.

use std::time::Duration;

use anyhow::Result;
use notify_rust::NotificationResponse;
use tether_core::Service;
use tracing::debug;

/// How long the Allow/Deny pop-up waits before it counts as Deny.
pub(super) const APPROVAL_WAIT: Duration = Duration::from_secs(60);
/// A notification server that takes longer than this to show a pop-up has hung.
const SHOW_WITHIN: Duration = Duration::from_secs(5);
/// How much of the text the pop-up shows; it says how much more there is.
const SHOWN: usize = 300;

/// The user said no, or couldn't be asked.
#[derive(Debug)]
pub(super) struct Declined(pub(super) &'static str);

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Declined {}

/// The refusal as the agent hears it.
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
///
/// Not through `notify::show_and_wait`: past its cap on waiting pop-ups it shows them without
/// buttons, and a question nobody can answer would read as "denied".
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
    let text = format!("To {} from {phone}:\n{}", escape(to), excerpt(body));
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
    let handle = match tokio::time::timeout(SHOW_WITHIN, n.show_async()).await {
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            debug!("agent approval pop-up failed: {e}");
            return Err(Declined(NO_POPUPS).into());
        }
        Err(_) => {
            debug!("agent approval pop-up: the notification server doesn't answer");
            return Err(Declined(NO_POPUPS).into());
        }
    };
    let mut allowed = None;
    let wait = handle.wait_for_action_async(|r| {
        allowed = Some(matches!(r, NotificationResponse::Action(a) if a == "allow"));
    });
    if tokio::time::timeout(APPROVAL_WAIT, wait).await.is_err() {
        let _ = tokio::time::timeout(SHOW_WITHIN, handle.close_async()).await;
        return Err(Declined(TIMED_OUT).into());
    }
    match allowed {
        Some(true) => Ok(()),
        Some(false) => Err(Declined(DENIED).into()),
        // The session bus went away under the pop-up.
        None => Err(Declined(NO_POPUPS).into()),
    }
}

/// The start of a text, and how much of it the pop-up leaves out: "..." alone would let a long
/// text carry anything past what the user reads.
fn excerpt(body: &str) -> String {
    let shown: String = body.chars().take(SHOWN).collect();
    match body.chars().count().saturating_sub(SHOWN) {
        0 => escape(&shown),
        1 => format!("{}... (1 more character)", escape(&shown)),
        n => format!("{}... ({n} more characters)", escape(&shown)),
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
