//! The Spam folder. Google Messages hides texts it takes for spam, but Android's own store keeps them
//! and says nothing about it, so KDE Connect sends them like any other. This sorts them out again, on
//! this computer only: nothing is deleted, sent anywhere or changed on the phone.
//!
//! Only strangers can land here: never a contact, nor anyone the user has written to. The user's own
//! choice ("Spam", "Not spam") always wins and is kept per sender in `spam.json`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use anyhow::{Context, Result};
use serde_json::{json, Value};
use tether_core::plugins::sms::Glance;
use tether_core::Service;
use tracing::warn;

/// "Filter spam" in Settings. Off: only what the user moved to Spam stays there.
pub static FILTER: AtomicBool = AtomicBool::new(true);

/// Sender key -> spam or not, as the user decided.
static CHOICES: Mutex<BTreeMap<String, bool>> = Mutex::new(BTreeMap::new());

fn choices() -> MutexGuard<'static, BTreeMap<String, bool>> {
    CHOICES.lock().unwrap_or_else(|e| e.into_inner())
}

fn file(svc: &Service) -> PathBuf {
    svc.data_dir().join("spam.json")
}

pub fn start(svc: &Service, filter: bool) {
    FILTER.store(filter, Ordering::Relaxed);
    let path = file(svc);
    match std::fs::read(&path) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(saved) => *choices() = saved,
            Err(e) => warn!(
                "{} can't be read ({e}); starting without it",
                path.display()
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => warn!("{} can't be read ({e})", path.display()),
    }
}

/// The same sender however the number is written: the last ten digits, or the name of a sender
/// without a number ("AMAZON", an email address).
fn sender_key(address: &str) -> String {
    let digits: String = address.chars().filter(char::is_ascii_digit).collect();
    if address.contains('@') || address.chars().any(char::is_alphabetic) || digits.is_empty() {
        return address.trim().to_lowercase();
    }
    digits[digits.len().saturating_sub(10)..].to_string()
}

fn conversation_key(addresses: &[String]) -> String {
    let mut keys: Vec<String> = addresses.iter().map(|a| sender_key(a)).collect();
    keys.sort();
    keys.dedup();
    keys.join("|")
}

fn is_spam(svc: &Service, dev: &str, g: &Glance) -> bool {
    if let Some(&chosen) = choices().get(&conversation_key(&g.addresses)) {
        return chosen;
    }
    // The contact lookup comes last: it is the slow part, and few texts get that far.
    FILTER.load(Ordering::Relaxed)
        && !g.wrote
        && g.recent
            .iter()
            .any(|body| looks_like_spam(&g.addresses, body))
        && !g
            .addresses
            .iter()
            .any(|a| svc.contact_name(dev, a).is_some())
}

/// The conversations that belong in the Spam folder.
pub fn threads(svc: &Service, dev: &str) -> Result<Vec<i64>> {
    Ok(svc
        .thread_glances(dev)?
        .iter()
        .filter(|g| is_spam(svc, dev, g))
        .map(|g| g.thread_id)
        .collect())
}

pub fn list(svc: &Service, dev: &str) -> Result<Value> {
    Ok(json!(threads(svc, dev)?))
}

/// The user's choice for a conversation; answers with the folder as it is now.
pub fn mark(svc: &Service, dev: &str, thread_id: i64, spam: bool) -> Result<Value> {
    let glances = svc.thread_glances(dev)?;
    let g = glances
        .iter()
        .find(|g| g.thread_id == thread_id)
        .context("That conversation isn't here any more.")?;
    let key = conversation_key(&g.addresses);
    let mut next = choices().clone();
    next.insert(key, spam);
    crate::config::write_atomic(&file(svc), &serde_json::to_vec_pretty(&next)?)?;
    *choices() = next;
    crate::tray::refresh();
    list(svc, dev)
}

/// Whether a phone notification is a text from a sender the user moved to Spam. Only their own
/// choice counts here: a pop-up means the phone's texting app didn't take the text for spam.
pub fn muted(app: &str, title: &str) -> bool {
    let app = app.to_lowercase();
    ["messages", "messaging", "sms"]
        .iter()
        .any(|w| app.contains(w))
        && choices().get(&sender_key(title)) == Some(&true)
}

const THRESHOLD: u32 = 3;

/// Link shorteners and endings that hardly any real sender texts from.
const SHORTENERS: [&str; 14] = [
    "bit.ly",
    "tinyurl.com",
    "t.ly",
    "is.gd",
    "cutt.ly",
    "rb.gy",
    "shorturl.at",
    "ow.ly",
    "t.co",
    "goo.su",
    "s.id",
    "rebrand.ly",
    "tiny.cc",
    "qrco.de",
];
const ODD_ENDINGS: [&str; 26] = [
    "top", "xyz", "vip", "icu", "cc", "shop", "click", "live", "online", "site", "info", "buzz",
    "cyou", "sbs", "cfd", "bond", "win", "lol", "life", "world", "pro", "club", "ink", "rest",
    "help", "support",
];

/// Couriers and services people really hear from; a link there is no sign of anything.
const KNOWN_SITES: [&str; 24] = [
    "canadapost.ca",
    "canadapost-postescanada.ca",
    "purolator.com",
    "ups.com",
    "fedex.com",
    "dhl.com",
    "usps.com",
    "intelcom.ca",
    "dragonflyshipping.ca",
    "amazon.ca",
    "amazon.com",
    "amzn.to",
    "a.co",
    "shop.app",
    "uber.com",
    "doordash.com",
    "canada.ca",
    "gc.ca",
    "google.com",
    "goo.gl",
    "apple.com",
    "youtube.com",
    "youtu.be",
    "instagram.com",
];

/// One point group per kind of scam; a text about two of them is no worse than about one.
const TOPICS: [&[&str]; 8] = [
    // Parcels
    &[
        "parcel",
        "package",
        "usps",
        "canada post",
        "customs fee",
        "delivery attempt",
        "redeliver",
        "shipment",
    ],
    // Tolls and fines
    &[
        "unpaid toll",
        "toll balance",
        "toll invoice",
        "407 etr",
        "407etr",
        "e-zpass",
        "ezpass",
        "traffic violation",
        "unpaid ticket",
        "parking violation",
    ],
    // Governments and refunds
    &[
        "tax refund",
        "canada revenue",
        "cra refund",
        "service canada",
        "irs refund",
        "carbon rebate",
        "refund is pending",
        "unclaimed refund",
    ],
    // Accounts
    &[
        "account has been suspended",
        "account is suspended",
        "account has been locked",
        "account is locked",
        "account will be closed",
        "unusual activity",
        "verify your account",
        "verify your identity",
        "update your payment",
        "payment was declined",
    ],
    // Prizes
    &[
        "you won",
        "you've won",
        "you have won",
        "gift card",
        "claim your",
        "congratulations",
        "lucky winner",
        "free iphone",
    ],
    // Jobs
    &[
        "remote job",
        "part-time job",
        "part time job",
        "work from home",
        "job opportunity",
        "online job",
        "per day",
        "daily salary",
        "recruiter",
        "your resume",
    ],
    // Money
    &[
        "pre-approved",
        "preapproved",
        "loan offer",
        "bitcoin",
        "crypto",
        "investment opportunity",
        "guaranteed return",
        "e-transfer",
        "etransfer",
        "duct cleaning",
        "cash offer",
    ],
    // Gambling
    &["casino", "free spins", "betting", "jackpot"],
];

/// Things scammers write and hardly anyone else: getting around the phone's own link protection, or
/// moving the talk to another app.
const GIVEAWAYS: [&str; 7] = [
    "exit the text message",
    "exit the sms",
    "copy the link",
    "into your safari",
    "open it in safari",
    "add me on whatsapp",
    "contact me on whatsapp",
];
/// Weak on their own: appointment reminders ask for a reply too.
const PRESSURE: [&str; 12] = [
    "reply y",
    "reply with y",
    "reply \"y\"",
    "within 24 hours",
    "within 12 hours",
    "immediately",
    "final notice",
    "final reminder",
    "last chance",
    "avoid late",
    "legal action",
    "expires today",
];

fn looks_like_spam(addresses: &[String], body: &str) -> bool {
    score(addresses, body) >= THRESHOLD
}

fn score(addresses: &[String], body: &str) -> u32 {
    let text = body.to_lowercase().replace('\u{2019}', "'");
    let mut hosts = link_hosts(&text);
    if hosts.is_empty() && crate::notify::has_code(body) {
        return 0;
    }
    hosts.retain(|h| {
        !KNOWN_SITES
            .iter()
            .any(|s| h == s || h.strip_suffix(s).is_some_and(|sub| sub.ends_with('.')))
    });
    let has = |list: &[&str]| list.iter().any(|p| text.contains(p));
    let mut n: u32 = 0;
    if !hosts.is_empty() {
        n += 1;
    }
    if hosts.iter().any(|h| odd_host(h)) {
        n += 2;
    } else if hosts.iter().any(|h| hidden_host(h)) {
        n += 1;
    }
    if TOPICS.iter().any(|t| has(t)) {
        n += 2;
    }
    if has(&GIVEAWAYS) {
        n += 3;
    }
    if !hosts.is_empty() && has(&PRESSURE) {
        n += 1;
    }
    if mixed_letters(body) {
        n += 3;
    }
    // Texts sent from an email address, or to a crowd of strangers.
    if addresses.iter().any(|a| a.contains('@')) {
        n += 2;
    }
    if addresses.len() >= 5 {
        n += 2;
    }
    // Carriers check who gets a short code (five or six digits), so those need a clearer sign.
    let short_code = matches!(addresses, [a] if (3..=6).contains(&a.trim().len())
        && a.trim().chars().all(|c| c.is_ascii_digit()));
    if short_code {
        n = n.saturating_sub(2);
    }
    n
}

/// The host of every link in a text, with or without "https://".
fn link_hosts(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter_map(|word| {
            // WebOTP ends with "@domain #code", which is not a link.
            if word.starts_with('@') {
                return None;
            }
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            let (scheme, rest) = match word.split_once("://") {
                Some((_, rest)) => (true, rest),
                None => (false, word),
            };
            if scheme {
                return url::Url::parse(word)
                    .ok()?
                    .host_str()
                    .map(|host| host.trim_start_matches("www.").to_owned());
            }
            let host = rest.split(['/', '?', '#', ':']).next()?;
            let ending = host.rsplit('.').next()?;
            let named = host.contains('.')
                && !host.contains('@')
                && !host.contains("..")
                && ending.len() >= 2
                && ending.chars().all(char::is_alphabetic);
            // Without a scheme, "home.see" is a missing space; a path or a known ending is a link.
            let link = named
                && (rest.contains('/')
                    || ["com", "ca", "net", "org"].contains(&ending)
                    || ODD_ENDINGS.contains(&ending) && host.contains('-'));
            link.then(|| host.trim_start_matches("www.").to_string())
        })
        .collect()
}

/// Unusual top-level domains and internationalized hostnames.
fn odd_host(host: &str) -> bool {
    let ending = host.rsplit('.').next().unwrap_or("");
    ODD_ENDINGS.contains(&ending) || host.contains("xn--")
}

/// Hosts that hide where a link goes. Friends send these too, so they need a second sign.
fn hidden_host(host: &str) -> bool {
    host.matches('-').count() >= 2
        || SHORTENERS.contains(&host)
        || host
            .split('.')
            .all(|p| p.chars().all(|c| c.is_ascii_digit()))
}

/// A word that mixes Latin letters with Cyrillic or Greek look-alikes, or hides invisible characters
/// between letters, to slip past filters.
fn mixed_letters(body: &str) -> bool {
    body.split(|c: char| !c.is_alphabetic() && !matches!(c, '\u{200b}' | '\u{2060}'))
        .any(|word| {
            let word = word.trim_matches(['\u{200b}', '\u{2060}']);
            let latin = word.chars().filter(char::is_ascii_alphabetic).count();
            latin >= 2 && word.chars().any(|c| matches!(c, '\u{0370}'..='\u{03ff}' | '\u{0400}'..='\u{04ff}' | '\u{200b}' | '\u{2060}'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spam(from: &str, body: &str) -> bool {
        looks_like_spam(&[from.to_string()], body)
    }

    #[test]
    fn catches_common_scams() {
        for (from, body) in [
            ("+14375550123", "Canada Post: your parcel is held, pay the fee at https://canadapost-redelivery.top/x"),
            ("+16475550123", "407 ETR: you have an unpaid toll of $12.45. Pay within 24 hours: etr-407-pay.com/bill"),
            ("+639555501234", "USPS: the address is wrong. Reply Y, then exit the text message and open it again."),
            ("+12025550123", "Hi, I'm a recruiter from Indeed. Remote job, $300 per day. Contact me on WhatsApp"),
            ("winner@example.net", "Congratulations! Claim your gift card today"),
            ("+14165550123", "Your Netfl\u{0456}x plan has ended"),
            ("+14165550123", "Your account is locked: https://bit.ly/3abcd"),
            ("+14165550123", "Final notice: INTERAC e-Transfer waiting, deposit at http://203.0.113.9/dep"),
        ] {
            assert!(spam(from, body), "missed: {body}");
        }
    }

    #[test]
    fn leaves_ordinary_texts_alone() {
        for (from, body) in [
            ("+14165550123", "Hey it's Sam, got a new number"),
            (
                "+14165550123",
                "Your prescription is ready for pickup at Elm St.",
            ),
            ("+14165550123", "Your package is at the front desk"),
            ("+14165550123", "Here's the menu https://example.com/menu"),
            ("+14165550123", "Photos from Saturday: https://bit.ly/3abcd"),
            ("+14165550123", "See you at home.see the photos later"),
            (
                "262966",
                "Your package was delivered. Track: https://example.com/abc",
            ),
            ("729725", "Your Uber code is 4821. Never share it."),
            (
                "+14165550123",
                "123456 is your verification code. Your account is locked until you enter it.",
            ),
            (
                "+14165550123",
                "Hi! Your cleaning is Friday at 2. Reply Y to confirm or call within 24 hours",
            ),
            (
                "+14165550123",
                "Your package is out for delivery https://www.purolator.com/track/1",
            ),
            (
                "32665",
                "Dentist: appointment tomorrow at 3. Reply 1 to confirm",
            ),
            (
                "+14165550123",
                "Bonjour, votre rendez-vous est confirm\u{e9}",
            ),
        ] {
            assert!(
                !spam(from, body),
                "wrongly caught: {body} ({})",
                score(&[from.into()], body)
            );
        }
    }

    #[test]
    fn strangers_with_something_real_to_say_stay_in_view() {
        for (from, body) in [
            // The line browsers read codes from ("@site #code") is no link.
            (
                "+14165550123",
                "123456 is your bank code. Use it to verify your identity.\n@bank.com #123456",
            ),
            ("+14165550123", "Your package is at the front desk, please pick it up immediately"),
            ("+14165550123", "Hi, Dan from the flat. The e-transfer didn't arrive, can you resend within 24 hours?"),
            ("+14165550123", "Sign the trip form: https://st-marys-school.ca/form"),
            ("+14165550123", "Take 25\u{3bc}g of vitamin D a day"),
            ("+14165550123", "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}! \u{41a}\u{443}\u{43f}\u{438} \u{447}\u{435}\u{445}\u{43e}\u{43b} \u{434}\u{43b}\u{44f} iPhone'\u{430} \u{438} USB-\u{43a}\u{430}\u{431}\u{435}\u{43b}\u{44c}"),
            ("+14165550123", "See you there\u{200b} at six"),
        ] {
            assert!(!spam(from, body), "wrongly caught: {body} ({})", score(&[from.into()], body));
        }
        // A known site's name before the @ is not where the link goes.
        assert!(spam(
            "+14165550123",
            "Your parcel: https://ups.com:x@evil.top/pay"
        ));
    }

    #[test]
    fn a_sender_is_the_same_however_the_number_is_written() {
        assert_eq!(sender_key("+1 (416) 555-0123"), sender_key("4165550123"));
        assert_eq!(sender_key("AMAZON"), "amazon");
        assert_ne!(sender_key("a1@example.com"), sender_key("b1@example.com"));
        assert_eq!(
            conversation_key(&["+14165550123".into(), "6475550123".into()]),
            conversation_key(&["647-555-0123".into(), "4165550123".into()])
        );
    }
}
