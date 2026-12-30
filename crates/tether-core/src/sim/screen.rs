//! Stand-in for the Tether Screen phone app (docs/companion-app.md), so the computer's side can be
//! tested end to end without a phone: its own certificate, pairing links, the handshake, an app
//! list, consent for sharing, test frames, a log of the input it was sent, and two-factor codes
//! (docs/authenticator.md) with links as the only import format.

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{json, Value};
use tokio::{
    io::{ReadHalf, WriteHalf},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_rustls::{server::TlsStream, TlsAcceptor};

use super::Result;
use crate::{
    cert::LocalCert,
    otp,
    screen::{self, PairLink, Role, KIND_FRAME, KIND_JSON},
    tls::TlsContext,
};

const FRAMES: [&[u8]; 2] = [
    include_bytes!("screen-frame-1.jpg"),
    include_bytes!("screen-frame-2.jpg"),
];

/// What the stand-in does when the computer asks to share the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent {
    /// "Start now" tapped straight away.
    Grant,
    /// "Cancel" tapped.
    Deny,
    /// The dialog stays up until `grant` is called.
    Wait,
}

impl Consent {
    pub fn from_name(s: &str) -> Consent {
        match s {
            "deny" => Consent::Deny,
            "wait" => Consent::Wait,
            _ => Consent::Grant,
        }
    }
}

struct State {
    paired: Vec<PairLink>,
    consent: Consent,
    /// Sharing was allowed and is running.
    sharing: bool,
    landscape: bool,
    input: Vec<Value>,
    launched: Vec<String>,
    clients: Vec<mpsc::UnboundedSender<(u8, Vec<u8>)>>,
    /// Clients that asked for frames.
    watching: usize,
    /// Two-factor accounts, with their ids.
    codes: Vec<(String, otp::Account)>,
    /// The phone's "Confirm on this phone" switch.
    confirm_all: bool,
    /// The answer a person gives on the phone when asked to confirm.
    confirm_answer: bool,
    /// `from` of each single-code request, oldest first.
    code_requests: Vec<String>,
}

#[derive(Clone)]
pub struct FakeScreen {
    state: Arc<Mutex<State>>,
    addr: SocketAddr,
    pub fp: String,
}

pub const APPS: [(&str, &str); 3] = [
    ("org.example.notes", "Notes"),
    ("org.example.maps", "Maps"),
    ("org.example.chat", "Chat"),
];

impl FakeScreen {
    /// Listens on `addr` (port 0 picks one).
    pub async fn start(addr: SocketAddr) -> Result<FakeScreen> {
        let cert = LocalCert::generate("fake_tether_screen")?;
        let fp = screen::fingerprint(&cert.cert_der);
        let tls = TlsContext::new(&cert)?;
        let listener = TcpListener::bind(addr).await?;
        let addr = listener.local_addr()?;
        let me = FakeScreen {
            state: Arc::new(Mutex::new(State {
                paired: Vec::new(),
                consent: Consent::Grant,
                sharing: false,
                landscape: false,
                input: Vec::new(),
                launched: Vec::new(),
                clients: Vec::new(),
                watching: 0,
                codes: Vec::new(),
                confirm_all: false,
                confirm_answer: true,
                code_requests: Vec::new(),
            })),
            addr,
            fp,
        };
        let acceptor = TlsAcceptor::from(tls.server.clone());
        let this = me.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (this, acceptor) = (this.clone(), acceptor.clone());
                tokio::spawn(async move {
                    if let Err(e) = this.serve(acceptor, tcp).await {
                        tracing::debug!("fake screen: {e}");
                    }
                });
            }
        });
        let this = me.clone();
        tokio::spawn(async move {
            let mut n = 0usize;
            loop {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let landscape = {
                    let s = this.lock();
                    if !s.sharing || s.watching == 0 {
                        continue;
                    }
                    s.landscape
                };
                n += 1;
                let frame = if landscape {
                    include_bytes!("../../../../testing/fake-art/photo-dog.jpg").as_slice()
                } else {
                    FRAMES[n % FRAMES.len()]
                };
                this.broadcast(KIND_FRAME, frame.to_vec());
            }
        });
        Ok(me)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Rotate the picture without reconnecting or sending another hello.
    pub fn set_landscape(&self, landscape: bool) {
        self.lock().landscape = landscape;
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Opening the pairing link on the phone and tapping Allow.
    pub fn accept_link(&self, url: &str) -> bool {
        let Some(link) = PairLink::parse(url) else {
            return false;
        };
        let mut s = self.lock();
        s.paired.retain(|p| p.fp != link.fp);
        s.paired.push(link);
        true
    }

    /// Forgetting the computer on the phone.
    pub fn forget_all(&self) {
        self.lock().paired.clear();
    }

    pub fn set_consent(&self, c: Consent) {
        self.lock().consent = c;
    }

    /// "Start now" on a dialog left open by `Consent::Wait`.
    pub fn grant(&self) {
        self.lock().sharing = true;
        self.broadcast_state("on");
    }

    /// The phone ended sharing (locked, or the user stopped it from the status bar).
    pub fn stop_sharing(&self) {
        self.lock().sharing = false;
        self.broadcast_state("stopped");
    }

    pub fn sharing(&self) -> bool {
        self.lock().sharing
    }

    /// Taps, swipes, keys and text received, oldest first.
    pub fn input(&self) -> Vec<Value> {
        self.lock().input.clone()
    }

    pub fn launched(&self) -> Vec<String> {
        self.lock().launched.clone()
    }

    /// Adds a two-factor account as if set up on the phone; returns its id.
    pub fn add_code(&self, a: otp::Account) -> String {
        let mut s = self.lock();
        let id = format!("acct-{}", s.codes.len() + 1);
        s.codes.push((id.clone(), a));
        id
    }

    pub fn codes(&self) -> Vec<otp::Account> {
        self.lock().codes.iter().map(|(_, a)| a.clone()).collect()
    }

    /// "Confirm on this phone before sending a code": asks for every caller.
    pub fn set_confirm_all(&self, on: bool) {
        self.lock().confirm_all = on;
    }

    /// What the person taps when the phone asks: Send (true) or Don't send.
    pub fn set_confirm_answer(&self, yes: bool) {
        self.lock().confirm_answer = yes;
    }

    /// Who asked for single codes (`window`, `cli`, `agent`), oldest first.
    pub fn code_requests(&self) -> Vec<String> {
        self.lock().code_requests.clone()
    }

    /// The phone side of the code messages, as Codes.kt answers them.
    fn codes_reply(&self, msg: &Value) -> Value {
        let id = msg["id"].clone();
        let from = msg["from"]
            .as_str()
            .filter(|f| matches!(*f, "window" | "cli"))
            .unwrap_or("agent");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut s = self.lock();
        // The computer marks requests the person wants asked about (`confirm`); `from` only says
        // who asked.
        let confirm = msg["confirm"] == true || s.confirm_all;
        let fail = |e: &str| json!({"type": "result", "id": id, "ok": false, "error": e});
        match msg["type"].as_str().unwrap_or("") {
            "codes" => {
                let current = msg["current"] == true && !confirm;
                let list: Vec<Value> = s
                    .codes
                    .iter()
                    .map(|(aid, a)| {
                        let mut o = json!({"id": aid, "type": a.kind, "issuer": a.issuer, "name": a.name,
                            "digits": a.digits, "period": a.period});
                        if current && a.kind == otp::Kind::Totp {
                            let (code, left) = a.code_at(now);
                            o["code"] = json!(code);
                            o["left"] = json!(left);
                            o["next"] = json!(a.code_at(now + u64::from(a.period)).0);
                        }
                        o
                    })
                    .collect();
                json!({"type": "result", "id": id, "ok": true, "accounts": list, "confirm": confirm})
            }
            "code" => {
                s.code_requests.push(from.to_string());
                if confirm && !s.confirm_answer {
                    return json!({"type": "result", "id": id, "ok": false, "denied": true, "error": "Not allowed on the phone."});
                }
                let want = msg["account"].as_str().unwrap_or("");
                let Some((_, a)) = s.codes.iter_mut().find(|(aid, _)| aid == want) else {
                    return fail("That account isn't on the phone any more.");
                };
                let (code, left) = a.code_at(now);
                let mut o = json!({"type": "result", "id": id, "ok": true, "kind": a.kind, "code": code, "digits": a.digits});
                match a.kind {
                    otp::Kind::Hotp => a.counter += 1,
                    otp::Kind::Totp => {
                        o["left"] = json!(left);
                        o["period"] = json!(a.period);
                        o["next"] = json!(a.code_at(now + u64::from(a.period)).0);
                    }
                }
                o
            }
            "codes-import" => {
                let data = msg["data"]
                    .as_str()
                    .and_then(otp::base64_decode)
                    .unwrap_or_default();
                let text = String::from_utf8_lossy(&data);
                match otp::parse_links(&text) {
                    Err(e) => fail(&e.0),
                    Ok(r) => {
                        let mut list = Vec::new();
                        let mut fresh = Vec::new();
                        for a in r.accounts {
                            let dup = s
                                .codes
                                .iter()
                                .any(|(_, b)| b.key() == a.key() && b.kind == a.kind)
                                || fresh.iter().any(|b: &otp::Account| b.key() == a.key());
                            list.push(json!({"issuer": a.issuer, "name": a.name, "type": a.kind, "duplicate": dup}));
                            if !dup {
                                fresh.push(a);
                            }
                        }
                        let mut o = json!({"type": "result", "id": id, "ok": true, "format": "Links",
                            "accounts": list, "skipped": r.skipped, "new": fresh.len()});
                        if msg["save"] == true {
                            o["added"] = json!(fresh.len());
                            for a in fresh {
                                let n = s.codes.len() + 1;
                                s.codes.push((format!("acct-{n}"), a));
                            }
                        }
                        o
                    }
                }
            }
            _ => fail("unknown"),
        }
    }

    fn broadcast(&self, kind: u8, body: Vec<u8>) {
        self.lock()
            .clients
            .retain(|c| c.send((kind, body.clone())).is_ok());
    }

    fn broadcast_state(&self, state: &str) {
        let body =
            serde_json::to_vec(&json!({"type": "state", "state": state})).unwrap_or_default();
        self.broadcast(KIND_JSON, body);
    }

    async fn serve(&self, acceptor: TlsAcceptor, tcp: TcpStream) -> Result<()> {
        let mut tls = acceptor.accept(tcp).await?;
        let desktop_fp = tls
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| screen::fingerprint(c.as_ref()))
            .ok_or("no client certificate")?;
        let hello = screen::read_json(&mut tls).await?;
        let link = self
            .lock()
            .paired
            .iter()
            .find(|p| p.fp == desktop_fp)
            .cloned();
        let expected = link
            .as_ref()
            .map(|l| screen::proof(&l.secret, Role::Desktop, &self.fp, &desktop_fp));
        let ok = matches!((&expected, hello["proof"].as_str()), (Some(e), Some(p)) if screen::proof_matches(e, p));
        let Some(link) = link.filter(|_| ok) else {
            screen::write_json(&mut tls, &json!({"type": "error", "code": "not-paired"})).await?;
            return Ok(());
        };
        screen::write_json(
            &mut tls,
            &json!({
                "type": "hello",
                "version": screen::VERSION,
                "name": "Fake phone",
                "model": "Stand-in",
                "sdk": 34,
                "width": 1080,
                "height": 2340,
                "features": ["screen", "codes"],
                "proof": screen::proof(&link.secret, Role::Phone, &self.fp, &desktop_fp),
            }),
        )
        .await?;
        let (rd, wr) = tokio::io::split(tls);
        let (tx, rx) = mpsc::unbounded_channel();
        self.lock().clients.push(tx.clone());
        tokio::spawn(write_loop(wr, rx));
        let watching = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r = self.read_loop(rd, &tx, &watching).await;
        if watching.load(std::sync::atomic::Ordering::Relaxed) {
            self.lock().watching -= 1;
        }
        r
    }

    async fn read_loop(
        &self,
        mut rd: ReadHalf<TlsStream<TcpStream>>,
        tx: &mpsc::UnboundedSender<(u8, Vec<u8>)>,
        watching: &std::sync::atomic::AtomicBool,
    ) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let send = |v: Value| {
            let _ = tx.send((KIND_JSON, serde_json::to_vec(&v).unwrap_or_default()));
        };
        loop {
            let msg = screen::read_json(&mut rd).await?;
            let id = msg["id"].clone();
            match msg["type"].as_str().unwrap_or("") {
                "apps" => send(json!({"type": "result", "id": id, "ok": true,
                    "apps": APPS.iter().map(|(p, n)| json!({"package": p, "name": n})).collect::<Vec<_>>()})),
                "icon" => {
                    send(json!({"type": "result", "id": id, "ok": false, "error": "no icon"}))
                }
                "launch" => {
                    let pkg = msg["package"].as_str().unwrap_or("");
                    if APPS.iter().any(|(p, _)| *p == pkg) {
                        self.lock().launched.push(pkg.to_string());
                        send(json!({"type": "result", "id": id, "ok": true}));
                    } else {
                        send(
                            json!({"type": "result", "id": id, "ok": false, "error": "This app isn't on the phone."}),
                        );
                    }
                }
                "ping" => send(json!({"type": "result", "id": id, "ok": true})),
                "codes" | "code" | "codes-import" => send(self.codes_reply(&msg)),
                "stream" => {
                    let on = msg["on"].as_bool().unwrap_or(false);
                    if on != watching.swap(on, Relaxed) {
                        let mut s = self.lock();
                        if on {
                            s.watching += 1;
                        } else {
                            s.watching -= 1;
                        }
                    }
                    if !on {
                        continue;
                    }
                    let (sharing, consent) = {
                        let s = self.lock();
                        (s.sharing, s.consent)
                    };
                    if sharing {
                        send(json!({"type": "state", "state": "on"}));
                    } else {
                        match consent {
                            Consent::Grant => self.grant(),
                            Consent::Deny => send(json!({"type": "state", "state": "denied"})),
                            Consent::Wait => send(json!({"type": "state", "state": "asking"})),
                        }
                    }
                }
                "tap" | "longpress" | "swipe" | "key" | "text" => self.lock().input.push(msg),
                _ => {
                    send(json!({"type": "error", "code": "unknown", "message": "unknown message"}))
                }
            }
        }
    }
}

async fn write_loop(
    mut wr: WriteHalf<TlsStream<TcpStream>>,
    mut rx: mpsc::UnboundedReceiver<(u8, Vec<u8>)>,
) {
    while let Some((kind, body)) = rx.recv().await {
        if screen::write_frame(&mut wr, kind, &body).await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{connect, ConnectError};

    struct Desktop {
        tls: TlsContext,
        fp: String,
    }

    fn desktop() -> Desktop {
        let cert = LocalCert::generate("desktop_test").unwrap();
        Desktop {
            fp: screen::fingerprint(&cert.cert_der),
            tls: TlsContext::new(&cert).unwrap(),
        }
    }

    fn link(d: &Desktop, secret: &str) -> String {
        PairLink {
            id: "desktop_test".into(),
            name: "Desk".into(),
            fp: d.fp.clone(),
            secret: secret.into(),
        }
        .to_url()
    }

    #[tokio::test]
    async fn handshake_pairs_pins_and_refuses_strangers() {
        let phone = FakeScreen::start("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let d = desktop();
        let secret = "ab".repeat(32);
        let go = |pinned: Option<String>, secret: String| {
            let (phone, d) = (phone.clone(), &d);
            async move {
                connect(
                    phone.addr(),
                    &d.tls,
                    &d.fp,
                    "Desk",
                    &secret,
                    pinned.as_deref(),
                )
                .await
                .map(|c| (c.phone_fp, c.hello))
            }
        };
        // Before the link is opened on the phone.
        assert_eq!(
            go(None, secret.clone()).await.err(),
            Some(ConnectError::NotPaired)
        );
        assert!(phone.accept_link(&link(&d, &secret)));
        let (fp, hello) = go(None, secret.clone()).await.unwrap();
        assert_eq!(fp, phone.fp);
        assert_eq!((hello.width, hello.height, hello.sdk), (1080, 2340, 34));
        // Pinned to the right certificate: fine; to another: refused before any secret is shown.
        assert!(go(Some(fp.clone()), secret.clone()).await.is_ok());
        assert_eq!(
            go(Some("0".repeat(64)), secret.clone()).await.err(),
            Some(ConnectError::WrongPhone)
        );
        // A computer with the wrong secret, or another computer, is turned away.
        assert_eq!(
            go(None, "cd".repeat(32)).await.err(),
            Some(ConnectError::NotPaired)
        );
        let other = desktop();
        let r = connect(phone.addr(), &other.tls, &other.fp, "Other", &secret, None).await;
        assert_eq!(r.err(), Some(ConnectError::NotPaired));
        // Nothing listening.
        let closed = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let r = connect(closed, &d.tls, &d.fp, "Desk", &secret, None).await;
        assert_eq!(r.err(), Some(ConnectError::Unreachable));
    }
}
