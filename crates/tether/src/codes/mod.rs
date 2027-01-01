//! Two-factor codes from the phone (docs/authenticator.md). The accounts and their secrets live only
//! in the Tether app on the phone; this asks it over the paired, pinned connection to that app
//! (`crate::screen`) for the account list and for codes, and passes accounts added here (pasted
//! links, export files, a QR code on the screen) straight to the phone's importer. Nothing secret is
//! kept on this computer: not on disk, not in the log, not in the window's storage.

pub mod clip;
mod scan;

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tether_core::Service;

use crate::screen::{self, Link};

/// Long enough for the person to unlock the phone and answer a confirmation (the phone gives up
/// after 60 s).
const CODE_WAIT: Duration = Duration::from_secs(75);
const LIST_WAIT: Duration = Duration::from_secs(10);
/// Opening an encrypted export runs scrypt or PBKDF2 on the phone.
const IMPORT_WAIT: Duration = Duration::from_secs(60);
/// Export files bigger than this aren't authenticator exports; also keeps the message under the
/// link's frame limit once in base64.
const MAX_IMPORT: u64 = 8 << 20;

/// Who asks for a code; the phone shows it when it asks its owner.
pub fn from(p: &Value) -> &'static str {
    match p.get("from").and_then(Value::as_str) {
        Some("window") => "window",
        Some("cli") => "cli",
        // Unknown or missing: an agent, so a caller can't skip the question an agent gets.
        _ => "agent",
    }
}

/// For the Codes page; never waits on the network.
pub fn status(svc: &Service) -> Value {
    let pairing = screen::pairing(svc);
    if pairing.is_some() {
        screen::poke(svc);
    }
    let link = screen::current();
    let phone = pairing.as_ref().map(|p| p.phone.clone());
    let phone_connected = phone
        .as_deref()
        .is_some_and(|id| svc.devices().iter().any(|d| d.id == id && d.connected));
    let ready = link.as_ref().is_some_and(|l| l.hello.has("codes"));
    json!({
        "paired": pairing.is_some(),
        "confirmed": pairing.as_ref().is_some_and(|p| p.phone_fp.is_some()),
        "phone": phone,
        "phoneConnected": phone_connected,
        "connected": ready,
        // The phone's app answers but is from before two-factor codes.
        "outdated": link.is_some() && !ready,
        "phoneName": link.as_ref().map(|l| l.hello.name.clone())
            .or_else(|| pairing.as_ref().and_then(|p| p.phone_name.clone())),
        "error": if link.is_some() { None } else { screen::last_error() },
    })
}

async fn link(svc: &Service) -> Result<Arc<Link>> {
    if screen::pairing(svc).is_none() {
        bail!(
            "Set up the Tether app on your phone first: open the Codes page in the Tether window."
        );
    }
    let l = screen::link(svc).await?;
    if !l.hello.has("codes") {
        bail!("Update the Tether app on your phone: this version has no two-factor codes.");
    }
    Ok(l)
}

/// The phone's answer without its envelope.
fn body(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("type");
        o.remove("id");
    }
    v
}

/// Whether the phone must ask its owner before answering: for agents when "Ask on my phone before
/// an agent gets a code" is on (off by default, owner's decision 2026-12-12). The phone also asks
/// for every caller when its own "Confirm on this phone" is on. A config that can't be read asks.
fn must_confirm(from: &str) -> bool {
    from == "agent"
        && crate::config::Config::load()
            .map(|c| c.agents_codes_confirm)
            .unwrap_or(true)
}

/// The accounts (no secrets). `current`: with the current codes of time-based accounts, which the
/// phone leaves out when this caller has to be confirmed there.
pub async fn list(svc: &Service, current: bool, from: &str) -> Result<Value> {
    let l = link(svc).await?;
    let reply = l
        .request(
            json!({"type": "codes", "current": current, "from": from, "confirm": must_confirm(from)}),
            LIST_WAIT,
        )
        .await?;
    Ok(body(reply))
}

/// One account's code: `code`, and for time-based accounts `left` (seconds), `period`, `next`.
pub async fn code(svc: &Service, account: &str, from: &str) -> Result<Value> {
    let l = link(svc).await?;
    let reply = l
        .call(
            json!({"type": "code", "account": account, "from": from, "confirm": must_confirm(from)}),
            CODE_WAIT,
        )
        .await
        .map_err(|e| {
            if e.to_string().contains("didn't answer in time") {
                anyhow!("Nobody answered on the phone in time.")
            } else {
                e
            }
        })?;
    if reply["denied"] == true {
        return Err(Refused.into());
    }
    if reply["ok"] != true {
        bail!(
            "{}",
            reply["error"]
                .as_str()
                .unwrap_or("The phone couldn't make that code.")
        );
    }
    if !reply["code"].as_str().is_some_and(valid_code) {
        bail!("The phone sent something that isn't a code.");
    }
    Ok(body(reply))
}

/// How an account reads in a list: "GitHub (me@example.com)", or whichever part it has.
pub fn label(a: &Value) -> String {
    let part = |k| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match (part("issuer"), part("name")) {
        (i, n) if i.is_empty() => n,
        (i, n) if n.is_empty() => i,
        (i, n) => format!("{i} ({n})"),
    }
}

/// The one account `search` names: an exact service or label first, else the only label that
/// contains it. Errors say what to do, for a person in a terminal or an agent alike.
pub fn pick<'a>(accounts: &'a [Value], search: &str) -> Result<&'a Value> {
    let q = search.trim().to_lowercase();
    let issuer = |a: &Value| {
        a.get("issuer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase()
    };
    let exact: Vec<&Value> = accounts
        .iter()
        .filter(|a| issuer(a) == q || label(a).to_lowercase() == q)
        .collect();
    let found = if exact.is_empty() {
        accounts
            .iter()
            .filter(|a| label(a).to_lowercase().contains(&q))
            .collect()
    } else {
        exact
    };
    match found.as_slice() {
        [one] => Ok(one),
        [] => bail!("No account matches \"{}\".", search.trim()),
        many => bail!(
            "Several accounts match: {}. Be more specific.",
            many.iter().map(|a| label(a)).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// The phone's owner said no, or didn't answer its question in time.
#[derive(Debug)]
pub struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Not sent: it wasn't allowed on the phone.")
    }
}

impl std::error::Error for Refused {}

fn valid_code(c: &str) -> bool {
    (6..=8).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_digit())
}

/// A code on the clipboard, cleared after 30 s if it is still there, and never sent to the phone
/// by clipboard sync. Without a clipboard (a terminal over SSH) the code still comes back, with
/// `copied: false` and why: asking the phone again would mean a second confirmation, and for
/// counter-based accounts a second code.
pub async fn copy(svc: &Service, account: &str, from: &str) -> Result<Value> {
    let mut v = code(svc, account, from).await?;
    let c = v["code"].as_str().unwrap_or_default().to_string();
    match tokio::task::spawn_blocking(move || clip::copy_secret(&c)).await? {
        Ok(()) => {
            v["copied"] = json!(true);
            v["clearsIn"] = json!(clip::CLEAR_AFTER.as_secs());
        }
        Err(e) => {
            v["copied"] = json!(false);
            v["copyError"] = json!(e.to_string());
        }
    }
    Ok(v)
}

/// QR codes read from the screen, held for the preview's "Add" (a few minutes at most), never on
/// disk: (token, links, when).
static SCANNED: Mutex<Option<(String, String, Instant)>> = Mutex::new(None);

fn scanned(token: &str) -> Option<String> {
    let mut s = SCANNED.lock().unwrap_or_else(|e| e.into_inner());
    let found = s
        .as_ref()
        .filter(|(t, _, at)| t == token && at.elapsed() < Duration::from_secs(300))
        .map(|(_, text, _)| text.clone());
    if found.is_none() {
        *s = None;
    }
    found
}

/// Accounts for the phone: `text` (pasted links), `path` (an export file) or `token` (from
/// `scan_screen`), with `password` for encrypted exports. Without `save` the phone answers with a
/// preview (format, accounts with duplicates marked, what it leaves out); with it, it adds them.
/// A file that needs a password is an answer, not an error: `needsPassword`, `wrongPassword`.
pub async fn import(svc: &Service, p: &Value) -> Result<Value> {
    let data = if let Some(t) = p.get("text").and_then(Value::as_str) {
        t.as_bytes().to_vec()
    } else if let Some(path) = p.get("path").and_then(Value::as_str) {
        read_file(path)?
    } else if let Some(token) = p.get("token").and_then(Value::as_str) {
        scanned(token)
            .ok_or_else(|| anyhow!("That scan is too old. Scan the QR code again."))?
            .into_bytes()
    } else {
        bail!("Paste a link or choose a file.");
    };
    if data.iter().all(u8::is_ascii_whitespace) {
        bail!("Paste a link or choose a file.");
    }
    let save = p.get("save").and_then(Value::as_bool).unwrap_or(false);
    let mut msg = json!({
        "type": "codes-import",
        "data": base64(&data),
        "save": save,
    });
    if let Some(pw) = p
        .get("password")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        msg["password"] = json!(pw);
    }
    let l = link(svc).await?;
    let reply = l.call(msg, IMPORT_WAIT).await?;
    if reply["ok"] != true && reply["needsPassword"] != true {
        bail!(
            "{}",
            reply["error"]
                .as_str()
                .unwrap_or("The phone couldn't read that.")
        );
    }
    if save {
        if let Some(t) = p.get("token").and_then(Value::as_str) {
            if scanned(t).is_some() {
                *SCANNED.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
    }
    Ok(body(reply))
}

fn read_file(path: &str) -> Result<Vec<u8>> {
    let meta = std::fs::metadata(path).context("Couldn't open that file.")?;
    if !meta.is_file() {
        bail!("That isn't a file.");
    }
    if meta.len() > MAX_IMPORT {
        bail!("This file is too big to be an authenticator export.");
    }
    std::fs::read(path).context("Couldn't read that file.")
}

/// Looks for two-factor QR codes on the screen; when found, the phone's preview of them and a
/// `token` for `import` to add them.
pub async fn scan_screen(svc: &Service) -> Result<Value> {
    link(svc).await?;
    let links = scan::links_on_screen().await?;
    let text = links.join("\n");
    let token = uuid::Uuid::new_v4().simple().to_string();
    *SCANNED.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((token.clone(), text.clone(), Instant::now()));
    let mut v = import(svc, &json!({"text": text})).await?;
    v["token"] = json!(token);
    v["found"] = json!(links.len());
    Ok(v)
}

pub(crate) fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_decoder() {
        for n in 0..20u8 {
            let data: Vec<u8> = (0..n).map(|i| i.wrapping_mul(53)).collect();
            assert_eq!(
                tether_core::otp::base64_decode(&base64(&data)).unwrap(),
                data
            );
        }
        assert_eq!(base64(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn callers_default_to_the_strictest_kind() {
        assert_eq!(from(&json!({"from": "window"})), "window");
        assert_eq!(from(&json!({"from": "cli"})), "cli");
        assert_eq!(from(&json!({"from": "agent"})), "agent");
        assert_eq!(from(&json!({"from": "Window"})), "agent");
        assert_eq!(from(&json!({})), "agent");
    }

    #[test]
    fn only_digits_count_as_codes() {
        assert!(valid_code("123456") && valid_code("12345678"));
        assert!(!valid_code("12345") && !valid_code("12345a") && !valid_code("123456789"));
    }
}
