//! Tether Screen: Tether's own protocol to its optional Android companion app, which shares the
//! phone's screen and takes taps and typing without wireless debugging. Not part of KDE Connect.
//! The phone listens; the computer connects. Design and message list: docs/companion-app.md.

use std::{net::SocketAddr, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};
use tokio_rustls::{client::TlsStream, TlsConnector};

use crate::{tls::TlsContext, Error, Result};

/// The phone app's port, next to KDE Connect's 1714-1764.
pub const PORT: u16 = 1765;
pub const VERSION: u64 = 1;
/// One JSON object.
pub const KIND_JSON: u8 = 1;
/// One video frame: a whole JPEG image.
pub const KIND_FRAME: u8 = 2;
/// Larger frames close the connection: no screen needs more, and a bad length must not allocate.
pub const MAX_LEN: usize = 16 << 20;
pub const SCHEME: &str = "tetherscreen";
const PROOF_LABEL: &str = "tether-screen-v1";

/// SHA-256 of a DER certificate, lowercase hex: how both sides name a certificate.
pub fn fingerprint(der: &[u8]) -> String {
    hex::encode(Sha256::digest(der))
}

/// HMAC-SHA256 (RFC 2104) on sha2, which the crate already has.
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(k.map(|b| b ^ 0x36));
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(k.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

/// Which side proves it knows the pairing secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Desktop,
    Phone,
}

/// Proof that the sender holds the secret from the pairing link, bound to both certificates seen
/// in this TLS session, so it can't be replayed through a machine in the middle.
pub fn proof(secret_hex: &str, role: Role, phone_fp: &str, desktop_fp: &str) -> String {
    let role = match role {
        Role::Desktop => "desktop",
        Role::Phone => "phone",
    };
    let secret = hex::decode(secret_hex).unwrap_or_else(|_| secret_hex.as_bytes().to_vec());
    let msg = format!("{PROOF_LABEL}|{role}|{phone_fp}|{desktop_fp}");
    hex::encode(hmac_sha256(&secret, msg.as_bytes()))
}

/// Compares two proofs without leaking where they differ.
pub fn proof_matches(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// The link the computer sends over KDE Connect; opening it on the phone pairs Tether Screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairLink {
    /// The computer's KDE Connect device id.
    pub id: String,
    pub name: String,
    /// The computer's certificate fingerprint; the phone accepts only this client certificate.
    pub fp: String,
    /// 32 random bytes, hex.
    pub secret: String,
}

impl PairLink {
    pub fn to_url(&self) -> String {
        format!(
            "{SCHEME}://pair?v={VERSION}&id={}&name={}&fp={}&s={}",
            encode(&self.id),
            encode(&self.name),
            encode(&self.fp),
            encode(&self.secret)
        )
    }

    pub fn parse(url: &str) -> Option<PairLink> {
        let query = url.strip_prefix(&format!("{SCHEME}://pair?"))?;
        let mut link = PairLink {
            id: String::new(),
            name: String::new(),
            fp: String::new(),
            secret: String::new(),
        };
        let mut version = None;
        for part in query.split('&') {
            let (k, v) = part.split_once('=')?;
            let v = decode(v)?;
            match k {
                "v" => version = v.parse::<u64>().ok(),
                "id" => link.id = v,
                "name" => link.name = v,
                "fp" => link.fp = v,
                "s" => link.secret = v,
                _ => {}
            }
        }
        let hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        (version == Some(VERSION) && !link.id.is_empty() && hex64(&link.fp) && hex64(&link.secret))
            .then_some(link)
    }
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> Option<String> {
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
            b'+' => {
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

/// Writes one frame: kind, big-endian length, payload.
pub async fn write_frame<W: AsyncWrite + Unpin>(w: &mut W, kind: u8, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_LEN {
        return Err(Error::Protocol("frame too large".into()));
    }
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    w.write_all(&head).await?;
    w.write_all(payload).await?;
    w.flush().await?;
    Ok(())
}

pub async fn write_json<W: AsyncWrite + Unpin>(w: &mut W, v: &Value) -> Result<()> {
    write_frame(w, KIND_JSON, &serde_json::to_vec(v)?).await
}

/// Reads one frame. A length over `MAX_LEN` is a protocol error, never an allocation.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head).await?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_LEN {
        return Err(Error::Protocol(format!("frame of {len} bytes")));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Ok((head[0], buf))
}

/// Reads frames until a JSON one; video frames before the handshake ends are skipped.
pub async fn read_json<R: AsyncRead + Unpin>(r: &mut R) -> Result<Value> {
    loop {
        let (kind, body) = read_frame(r).await?;
        if kind == KIND_JSON {
            return Ok(serde_json::from_slice(&body)?);
        }
    }
}

/// What the phone said about itself in its hello.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PhoneHello {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub sdk: u32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// What the app offers: "screen" (sharing; needs its accessibility service) and "codes"
    /// (two-factor codes, docs/authenticator.md). Apps from before the list only did "screen".
    #[serde(default = "screen_only")]
    pub features: Vec<String>,
}

fn screen_only() -> Vec<String> {
    vec!["screen".into()]
}

impl PhoneHello {
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

/// Why connecting failed, in a form the window can turn into plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// Nothing answers on the port: the app isn't installed, or its accessibility service is off.
    Unreachable,
    /// The phone doesn't know this computer (link not opened yet, or forgotten on the phone).
    NotPaired,
    /// The certificate differs from the one pinned at pairing: another app or a machine in the middle.
    WrongPhone,
    /// The phone didn't prove it holds the secret.
    BadProof,
    Other(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Unreachable => write!(f, "unreachable"),
            ConnectError::NotPaired => write!(f, "not paired"),
            ConnectError::WrongPhone => write!(f, "certificate changed"),
            ConnectError::BadProof => write!(f, "bad proof"),
            ConnectError::Other(e) => write!(f, "{e}"),
        }
    }
}

pub struct Connected {
    pub stream: TlsStream<TcpStream>,
    pub phone_fp: String,
    pub hello: PhoneHello,
}

/// Connects to a phone's Tether Screen and runs the handshake (docs/companion-app.md). `pinned`
/// is the phone certificate from an earlier connection; None on the first one after pairing.
pub async fn connect(
    addr: SocketAddr,
    tls: &TlsContext,
    desktop_fp: &str,
    desktop_name: &str,
    secret: &str,
    pinned: Option<&str>,
) -> std::result::Result<Connected, ConnectError> {
    let tcp = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(addr))
        .await
        .map_err(|_| ConnectError::Unreachable)?
        .map_err(|_| ConnectError::Unreachable)?;
    let _ = tcp.set_nodelay(true);
    let connector = TlsConnector::from(Arc::clone(&tls.client));
    let mut stream = tokio::time::timeout(
        Duration::from_secs(5),
        connector.connect(TlsContext::server_name(), tcp),
    )
    .await
    .map_err(|_| ConnectError::Unreachable)?
    .map_err(|e| match e.kind() {
        // Something took the connection and hung up: the app is starting or stopping, or (on the
        // emulator) a port forward with nothing behind it. To the person that's "not answering".
        std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::BrokenPipe => ConnectError::Unreachable,
        _ => ConnectError::Other(format!("TLS: {e}")),
    })?;
    let phone_fp = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| fingerprint(c.as_ref()))
        .ok_or_else(|| ConnectError::Other("the phone sent no certificate".into()))?;
    if pinned.is_some_and(|p| p != phone_fp) {
        return Err(ConnectError::WrongPhone);
    }
    let hello = json!({
        "type": "hello",
        "version": VERSION,
        "name": desktop_name,
        "proof": proof(secret, Role::Desktop, &phone_fp, desktop_fp),
    });
    let other = |e: Error| ConnectError::Other(e.to_string());
    write_json(&mut stream, &hello).await.map_err(other)?;
    let reply = tokio::time::timeout(Duration::from_secs(5), read_json(&mut stream))
        .await
        .map_err(|_| ConnectError::Other("the phone didn't answer".into()))?
        .map_err(|e| match e {
            // Closed straight after our hello: an older app that refused us without a word.
            Error::Io(_) => ConnectError::NotPaired,
            e => other(e),
        })?;
    match reply["type"].as_str() {
        Some("hello") => {}
        Some("error") if reply["code"] == "not-paired" => return Err(ConnectError::NotPaired),
        _ => {
            return Err(ConnectError::Other(
                reply["message"]
                    .as_str()
                    .unwrap_or("unexpected answer")
                    .to_string(),
            ))
        }
    }
    let expected = proof(secret, Role::Phone, &phone_fp, desktop_fp);
    if !reply["proof"]
        .as_str()
        .is_some_and(|p| proof_matches(p, &expected))
    {
        return Err(ConnectError::BadProof);
    }
    let hello: PhoneHello = serde_json::from_value(reply).unwrap_or_default();
    Ok(Connected {
        stream,
        phone_fp,
        hello,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc4231() {
        // RFC 4231 test case 2.
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Test case 6: a key longer than the block is hashed first.
        let mac = hmac_sha256(
            &[0xaa; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
        );
        assert_eq!(
            hex::encode(mac),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn pair_link_round_trips_and_rejects_bad_input() {
        let link = PairLink {
            id: "abc_123".into(),
            name: "Desk & Laptop é".into(),
            fp: "a".repeat(64),
            secret: "0f".repeat(32),
        };
        let url = link.to_url();
        assert!(url.starts_with("tetherscreen://pair?v=1&"));
        assert!(!url.contains(' '));
        assert_eq!(PairLink::parse(&url), Some(link.clone()));
        assert_eq!(PairLink::parse(&url.replace("v=1", "v=2")), None);
        assert_eq!(PairLink::parse(&url.replace(&link.fp, "abc")), None);
        assert_eq!(PairLink::parse("https://example.com/?s=1"), None);
        assert_eq!(PairLink::parse("tetherscreen://pair?v=1&name=%zz"), None);
    }

    #[test]
    fn proofs_differ_by_role_and_certificates() {
        let s = "11".repeat(32);
        let a = proof(&s, Role::Desktop, "p", "d");
        assert_ne!(a, proof(&s, Role::Phone, "p", "d"));
        assert_ne!(a, proof(&s, Role::Desktop, "x", "d"));
        assert_ne!(a, proof(&"22".repeat(32), Role::Desktop, "p", "d"));
        assert!(proof_matches(&a, &proof(&s, Role::Desktop, "p", "d")));
        assert!(!proof_matches(&a, &a[1..]));
    }

    #[tokio::test]
    async fn frames_round_trip_and_refuse_huge_lengths() {
        let (mut a, mut b) = tokio::io::duplex(1 << 16);
        write_frame(&mut a, KIND_FRAME, b"jpeg").await.unwrap();
        write_json(&mut a, &json!({"type":"ping"})).await.unwrap();
        assert_eq!(
            read_frame(&mut b).await.unwrap(),
            (KIND_FRAME, b"jpeg".to_vec())
        );
        assert_eq!(read_json(&mut b).await.unwrap()["type"], "ping");
        a.write_all(&[1, 0xff, 0xff, 0xff, 0xff]).await.unwrap();
        assert!(matches!(read_frame(&mut b).await, Err(Error::Protocol(_))));
    }
}
