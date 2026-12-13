//! Two-factor codes for the authenticator in Tether Screen (docs/authenticator.md): TOTP (RFC 6238),
//! HOTP (RFC 4226), `otpauth://` links and Google Authenticator's `otpauth-migration://` export.
//!
//! The phone keeps the accounts and computes the codes; the computer never stores a secret. Import
//! of every format happens on the phone (Importer.kt). This module serves the phone stand-in in
//! `sim::screen` and the tests; Otp.kt is the phone's copy, checked against the same RFC vectors.

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};

/// Why an account couldn't be read, in words for the person who pasted or picked it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ImportError(pub String);

fn err<T>(m: impl Into<String>) -> Result<T, ImportError> {
    Err(ImportError(m.into()))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Time-based: a new code every `period` seconds.
    #[default]
    Totp,
    /// Counter-based: a new code each time one is asked for.
    Hotp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Algo {
    #[default]
    Sha1,
    Sha256,
    Sha512,
}

impl Algo {
    fn parse(s: &str) -> Option<Algo> {
        match s.trim().to_ascii_uppercase().replace('-', "").as_str() {
            "SHA1" => Some(Algo::Sha1),
            "SHA256" => Some(Algo::Sha256),
            "SHA512" => Some(Algo::Sha512),
            _ => None,
        }
    }
}

pub const MIN_DIGITS: u32 = 6;
pub const MAX_DIGITS: u32 = 8;
pub const MIN_PERIOD: u32 = 10;
pub const MAX_PERIOD: u32 = 300;
/// Longer labels are cut: they are only for showing.
const MAX_LABEL: usize = 200;
/// Keys longer than this (in bytes) are not two-factor keys.
const MAX_SECRET: usize = 256;

/// One account as it travels from the computer to the phone (the `codes-add` message).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    #[serde(rename = "type", default)]
    pub kind: Kind,
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub name: String,
    /// Base32, upper case, without padding.
    pub secret: String,
    #[serde(default)]
    pub algo: Algo,
    #[serde(default = "default_digits")]
    pub digits: u32,
    #[serde(default = "default_period")]
    pub period: u32,
    #[serde(default)]
    pub counter: u64,
}

fn default_digits() -> u32 {
    6
}
fn default_period() -> u32 {
    30
}

/// Never prints the secret, so an account can't end up in a log by accident.
impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("kind", &self.kind)
            .field("issuer", &self.issuer)
            .field("name", &self.name)
            .field("secret", &"<hidden>")
            .field("algo", &self.algo)
            .field("digits", &self.digits)
            .field("period", &self.period)
            .finish()
    }
}

impl Account {
    /// Builds a checked account from a raw secret; every importer ends here.
    #[allow(clippy::too_many_arguments)]
    fn new(
        kind: Kind,
        issuer: &str,
        name: &str,
        secret: &[u8],
        algo: Algo,
        digits: u32,
        period: u32,
        counter: u64,
    ) -> Result<Account, ImportError> {
        let a = Account {
            kind,
            issuer: label(issuer),
            name: label(name),
            secret: base32_encode(secret),
            algo,
            digits,
            period,
            counter,
        };
        a.check()?;
        Ok(a)
    }

    /// The rules the phone applies too (Otp.kt), so nothing it would refuse is sent.
    pub fn check(&self) -> Result<(), ImportError> {
        let key = base32_decode(&self.secret).ok_or_else(|| {
            ImportError("The key has letters a two-factor key can't have.".into())
        })?;
        if key.is_empty() || key.len() > MAX_SECRET {
            return err("The key is empty or far too long.");
        }
        if !(MIN_DIGITS..=MAX_DIGITS).contains(&self.digits) {
            return err(format!(
                "Codes of {} digits aren't supported (6 to 8 are).",
                self.digits
            ));
        }
        if self.kind == Kind::Totp && !(MIN_PERIOD..=MAX_PERIOD).contains(&self.period) {
            return err(format!(
                "A new code every {} seconds isn't supported.",
                self.period
            ));
        }
        if self.issuer.is_empty() && self.name.is_empty() {
            return err("The account has no name.");
        }
        Ok(())
    }

    pub fn key(&self) -> Vec<u8> {
        base32_decode(&self.secret).unwrap_or_default()
    }

    /// The code at `unix` seconds and the seconds it stays valid (TOTP), or the code for the current
    /// counter (HOTP; the caller moves the counter on).
    pub fn code_at(&self, unix: u64) -> (String, u32) {
        match self.kind {
            Kind::Totp => {
                let p = u64::from(self.period.max(1));
                (
                    totp(&self.key(), unix, self.period, self.digits, self.algo),
                    (p - unix % p) as u32,
                )
            }
            Kind::Hotp => (hotp(&self.key(), self.counter, self.digits, self.algo), 0),
        }
    }

    /// The account as an `otpauth://` link (tests, and the format people know).
    pub fn to_otpauth(&self) -> String {
        let kind = match self.kind {
            Kind::Totp => "totp",
            Kind::Hotp => "hotp",
        };
        let algo = match self.algo {
            Algo::Sha1 => "SHA1",
            Algo::Sha256 => "SHA256",
            Algo::Sha512 => "SHA512",
        };
        let lbl = if self.issuer.is_empty() {
            encode(&self.name)
        } else {
            format!("{}:{}", encode(&self.issuer), encode(&self.name))
        };
        let mut s = format!(
            "otpauth://{kind}/{lbl}?secret={}&issuer={}&algorithm={algo}&digits={}",
            self.secret,
            encode(&self.issuer),
            self.digits
        );
        match self.kind {
            Kind::Totp => s.push_str(&format!("&period={}", self.period)),
            Kind::Hotp => s.push_str(&format!("&counter={}", self.counter)),
        }
        s
    }
}

/// Trims, drops control characters and cuts a label to a length a screen can show.
fn label(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_LABEL)
        .collect()
}

// ---------- codes ----------

fn hmac(algo: Algo, key: &[u8], msg: &[u8]) -> Vec<u8> {
    // new_from_slice takes keys of any length (HMAC hashes long ones), so it can't fail here.
    macro_rules! run {
        ($d:ty) => {
            match Hmac::<$d>::new_from_slice(key) {
                Ok(mut m) => {
                    m.update(msg);
                    m.finalize().into_bytes().to_vec()
                }
                Err(_) => Vec::new(),
            }
        };
    }
    match algo {
        Algo::Sha1 => run!(sha1::Sha1),
        Algo::Sha256 => run!(sha2::Sha256),
        Algo::Sha512 => run!(sha2::Sha512),
    }
}

/// RFC 4226: HMAC of the counter, dynamic truncation, the last `digits` decimal digits.
pub fn hotp(key: &[u8], counter: u64, digits: u32, algo: Algo) -> String {
    let mac = hmac(algo, key, &counter.to_be_bytes());
    let Some(&last) = mac.last() else {
        return String::new();
    };
    let off = usize::from(last & 0x0f);
    let bin = u32::from_be_bytes([mac[off] & 0x7f, mac[off + 1], mac[off + 2], mac[off + 3]]);
    let digits = digits.clamp(MIN_DIGITS, MAX_DIGITS);
    format!(
        "{:0width$}",
        bin % 10u32.pow(digits),
        width = digits as usize
    )
}

/// RFC 6238: HOTP of the number of whole periods since the Unix epoch.
pub fn totp(key: &[u8], unix: u64, period: u32, digits: u32, algo: Algo) -> String {
    hotp(key, unix / u64::from(period.max(1)), digits, algo)
}

// ---------- base32 and base64 ----------

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32; case, spaces, dashes and padding are ignored, as people type keys with them.
pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 5 / 8);
    let (mut acc, mut bits) = (0u64, 0u32);
    for c in s.bytes() {
        let v = match c.to_ascii_uppercase() {
            c @ b'A'..=b'Z' => c - b'A',
            c @ b'2'..=b'7' => c - b'2' + 26,
            b' ' | b'-' | b'=' | b'\t' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        acc = (acc << 5) | u64::from(v);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

pub fn base32_encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(5) * 8);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &x in b {
        acc = (acc << 8) | u32::from(x);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[((acc >> bits) & 31) as usize] as char);
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(B32[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Standard or URL-safe base64, padding optional.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        } as u32;
        acc = ((acc << 6) | v) & 0xffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

// ---------- otpauth:// ----------

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-decoding. `plus_space`: a `+` is a space (form encoding, used by some label writers);
/// off for base64 values, where `+` is data.
fn decode(s: &str, plus_space: bool) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(h, 16).ok()?);
                i += 3;
            }
            b'+' if plus_space => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn query(q: &str, plus_space: bool) -> Vec<(String, String)> {
    q.split('&')
        .filter_map(|part| {
            let (k, v) = part.split_once('=').unwrap_or((part, ""));
            Some((k.to_ascii_lowercase(), decode(v, plus_space)?))
        })
        .collect()
}

/// `otpauth://totp/Issuer:account?secret=...&issuer=...` (Google's Key Uri Format).
pub fn parse_otpauth(uri: &str) -> Result<Account, ImportError> {
    let uri = uri.trim();
    let Some(rest) = strip_scheme(uri, "otpauth://") else {
        return err("This isn't an otpauth:// link.");
    };
    let (kind, rest) = rest.split_once('/').unwrap_or((rest, ""));
    let kind = match kind.to_ascii_lowercase().as_str() {
        "totp" => Kind::Totp,
        "hotp" => Kind::Hotp,
        "steam" => return err("Steam Guard codes aren't supported."),
        _ => return err("This link is for a kind of code that isn't supported."),
    };
    let (raw_label, q) = rest.split_once('?').unwrap_or((rest, ""));
    let lbl = decode(raw_label, true).unwrap_or_default();
    let (mut issuer, name) = match lbl.split_once(':') {
        Some((i, n)) => (i.trim().to_string(), n.trim().to_string()),
        None => (String::new(), lbl.trim().to_string()),
    };
    let params = query(q, true);
    let get = |k: &str| {
        params
            .iter()
            .find(|(pk, _)| pk == k)
            .map(|(_, v)| v.as_str())
    };
    if let Some(i) = get("issuer").filter(|i| !i.trim().is_empty()) {
        issuer = i.trim().to_string();
    }
    let Some(secret) = get("secret").filter(|s| !s.trim().is_empty()) else {
        return err("The link has no key in it.");
    };
    let key = base32_decode(secret)
        .ok_or_else(|| ImportError("The key in this link isn't valid.".into()))?;
    let algo = match get("algorithm") {
        None => Algo::Sha1,
        Some(a) => Algo::parse(a)
            .ok_or_else(|| ImportError(format!("The {a} algorithm isn't supported.")))?,
    };
    let num = |k: &str, d: u64| -> Result<u64, ImportError> {
        match get(k) {
            None => Ok(d),
            Some(v) => v
                .trim()
                .parse()
                .map_err(|_| ImportError(format!("The link's {k} isn't a number."))),
        }
    };
    let digits = num("digits", 6)?;
    let period = num("period", 30)?;
    if kind == Kind::Hotp && get("counter").is_none() {
        return err("This counter-based link has no counter.");
    }
    let counter = num("counter", 0)?;
    Account::new(
        kind,
        &issuer,
        &name,
        &key,
        algo,
        u32::try_from(digits).unwrap_or(0),
        u32::try_from(period).unwrap_or(0),
        counter,
    )
}

fn strip_scheme<'a>(s: &'a str, scheme: &str) -> Option<&'a str> {
    let head = s.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &s[scheme.len()..])
}

// ---------- otpauth-migration:// (Google Authenticator's "Transfer accounts") ----------

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i)?;
        *i += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// The fields of one protobuf message, enough for the migration payload. Fixed-width fields are
/// skipped; groups (long deprecated) are refused.
fn fields(b: &[u8]) -> Option<Vec<(u64, Field<'_>)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let tag = varint(b, &mut i)?;
        let (field, wire) = (tag >> 3, tag & 7);
        match wire {
            0 => out.push((field, Field::Varint(varint(b, &mut i)?))),
            1 => i = i.checked_add(8)?,
            2 => {
                let len = usize::try_from(varint(b, &mut i)?).ok()?;
                let end = i.checked_add(len)?;
                out.push((field, Field::Bytes(b.get(i..end)?)));
                i = end;
            }
            5 => i = i.checked_add(4)?,
            _ => return None,
        }
    }
    (i == b.len()).then_some(out)
}

/// `otpauth-migration://offline?data=<base64 protobuf>`. The message, from Google Authenticator:
/// `MigrationPayload { repeated OtpParameters otp_parameters = 1; ... }` and `OtpParameters { bytes
/// secret = 1; string name = 2; string issuer = 3; Algorithm algorithm = 4; DigitCount digits = 5;
/// OtpType type = 6; int64 counter = 7; }` with Algorithm 1 SHA1, 2 SHA256, 3 SHA512, 4 MD5;
/// DigitCount 1 six, 2 eight; OtpType 1 HOTP, 2 TOTP. Periods are always 30 s.
pub fn parse_migration(uri: &str) -> Result<Imported, ImportError> {
    let bad = || ImportError("This Google Authenticator export link is damaged.".into());
    let rest = strip_scheme(uri.trim(), "otpauth-migration://").ok_or_else(bad)?;
    let q = rest.split_once('?').map(|(_, q)| q).unwrap_or("");
    let data = query(q, false)
        .into_iter()
        .find(|(k, _)| k == "data")
        .map(|(_, v)| v)
        .ok_or_else(bad)?;
    // A link pasted through something that turned `+` into a space.
    let raw = base64_decode(&data.replace(' ', "+")).ok_or_else(bad)?;
    let mut out = Imported::default();
    for (f, v) in fields(&raw).ok_or_else(bad)? {
        let (1, Field::Bytes(p)) = (f, v) else {
            continue;
        };
        let (mut secret, mut name, mut issuer) = (&[][..], String::new(), String::new());
        let (mut algo, mut digits, mut kind, mut counter) = (1u64, 1u64, 2u64, 0u64);
        for (f, v) in fields(p).ok_or_else(bad)? {
            match (f, v) {
                (1, Field::Bytes(b)) => secret = b,
                (2, Field::Bytes(b)) => name = String::from_utf8_lossy(b).into_owned(),
                (3, Field::Bytes(b)) => issuer = String::from_utf8_lossy(b).into_owned(),
                (4, Field::Varint(n)) => algo = n,
                (5, Field::Varint(n)) => digits = n,
                (6, Field::Varint(n)) => kind = n,
                (7, Field::Varint(n)) => counter = n,
                _ => {}
            }
        }
        // Google writes "Issuer:account" in the name as well as the issuer field.
        if let Some((i, n)) = name.split_once(':') {
            if issuer.is_empty() || i.trim() == issuer {
                issuer = i.trim().to_string();
                name = n.trim().to_string();
            }
        }
        let algo = match algo {
            0 | 1 => Algo::Sha1,
            2 => Algo::Sha256,
            3 => Algo::Sha512,
            _ => {
                out.skipped.push(display_name(&issuer, &name));
                continue;
            }
        };
        let kind = match kind {
            1 => Kind::Hotp,
            0 | 2 => Kind::Totp,
            _ => {
                out.skipped.push(display_name(&issuer, &name));
                continue;
            }
        };
        let digits = if digits == 2 { 8 } else { 6 };
        match Account::new(kind, &issuer, &name, secret, algo, digits, 30, counter) {
            Ok(a) => out.accounts.push(a),
            Err(_) => out.skipped.push(display_name(&issuer, &name)),
        }
    }
    if out.accounts.is_empty() && out.skipped.is_empty() {
        return err("This Google Authenticator export has no accounts in it.");
    }
    Ok(out)
}

fn display_name(issuer: &str, name: &str) -> String {
    match (issuer.trim(), name.trim()) {
        ("", n) => n.to_string(),
        (i, "") => i.to_string(),
        (i, n) => format!("{i} ({n})"),
    }
}

// ---------- export files ----------

/// Accounts read from links, and the names of the ones left out (unsupported kinds, broken entries).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Imported {
    pub accounts: Vec<Account>,
    pub skipped: Vec<String>,
}

/// Pasted text or a text file: one or more `otpauth://` or `otpauth-migration://` links, one per line.
/// Export files of other apps are read by the phone's importer (Importer.kt), the only one; this
/// serves the phone stand-in.
pub fn parse_links(text: &str) -> Result<Imported, ImportError> {
    let mut out = Imported::default();
    let mut first_error = None;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let r = if strip_scheme(line, "otpauth-migration://").is_some() {
            parse_migration(line)
        } else {
            parse_otpauth(line).map(|a| Imported {
                accounts: vec![a],
                skipped: Vec::new(),
            })
        };
        match r {
            Ok(i) => {
                out.accounts.extend(i.accounts);
                out.skipped.extend(i.skipped);
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    if out.accounts.is_empty() {
        return Err(first_error.unwrap_or_else(|| {
            ImportError("Paste an otpauth:// or otpauth-migration:// link.".into())
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
