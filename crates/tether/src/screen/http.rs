//! The Phone screen window's feed: a small HTTP server on 127.0.0.1 with a random token. The page
//! shows `GET /frames` as an image (`multipart/x-mixed-replace`, which WebKit decodes itself), polls
//! `GET /state`, and sends taps and typing with `POST /input`. Hand-written like `dns.rs`: four
//! routes don't justify an HTTP crate. Other users on the computer can reach the port, so every
//! request must carry the token, which the window gets through its environment.

use std::{
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use tether_core::{screen::proof_matches, Service};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpListener, TcpStream,
    },
};
use tracing::debug;

use super::{current, Link};

const BOUNDARY: &str = "tetherframe";

pub(crate) struct Server {
    pub addr: SocketAddr,
    pub token: String,
}

static SERVER: OnceLock<Server> = OnceLock::new();
static SERVICE: OnceLock<Service> = OnceLock::new();

/// The running server, started on first use. Needs a Tokio runtime.
pub(crate) fn server_for(svc: &Service) -> Result<&'static Server> {
    let _ = SERVICE.set(svc.clone());
    if let Some(s) = SERVER.get() {
        return Ok(s);
    }
    let std_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    if SERVER.set(Server { addr, token }).is_err() {
        // Another call won the race; its listener is the one in use.
        return SERVER.get().ok_or_else(|| anyhow!("local server missing"));
    }
    let listener = TcpListener::from_std(std_listener)?;
    tokio::spawn(async move {
        loop {
            // An accept error (out of file descriptors, a client gone mid-accept) is about one
            // connection; ending the loop would leave `SERVER` pointing at a dead listener.
            match listener.accept().await {
                Ok((stream, _)) => {
                    tokio::spawn(async move {
                        if let Err(e) = handle(stream).await {
                            debug!("phone screen feed: {e:#}");
                        }
                    });
                }
                Err(e) => {
                    debug!("phone screen feed: accept failed: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
            }
        }
    });
    SERVER.get().ok_or_else(|| anyhow!("local server missing"))
}

struct Request {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn param(&self, k: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.as_str())
    }
}

async fn read_request(rd: &mut OwnedReadHalf) -> Result<Request> {
    let mut buf = Vec::new();
    let head_end = loop {
        let mut chunk = [0u8; 2048];
        let n = tokio::time::timeout(Duration::from_secs(10), rd.read(&mut chunk)).await??;
        if n == 0 {
            anyhow::bail!("closed");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > 8192 {
            anyhow::bail!("request head too long");
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let method = first.next().unwrap_or("").to_string();
    let target = first.next().unwrap_or("").to_string();
    let len = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    if len > 64 * 1024 {
        anyhow::bail!("body too large");
    }
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < len {
        let mut chunk = vec![0u8; len - body.len()];
        let n = tokio::time::timeout(Duration::from_secs(10), rd.read(&mut chunk)).await??;
        if n == 0 {
            anyhow::bail!("closed");
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let query = query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Ok(Request {
        method,
        path: path.to_string(),
        query,
        body,
    })
}

async fn respond(wr: &mut OwnedWriteHalf, status: &str, kind: &str, body: &[u8]) -> Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST\r\n\
         Access-Control-Allow-Headers: content-type\r\nConnection: close\r\n\r\n",
        body.len()
    );
    wr.write_all(head.as_bytes()).await?;
    wr.write_all(body).await?;
    wr.flush().await?;
    Ok(())
}

async fn json_reply(wr: &mut OwnedWriteHalf, v: Value) -> Result<()> {
    respond(wr, "200 OK", "application/json", v.to_string().as_bytes()).await
}

async fn handle(stream: TcpStream) -> Result<()> {
    let _ = stream.set_nodelay(true);
    let (mut rd, mut wr) = stream.into_split();
    let req = read_request(&mut rd).await?;
    let token = SERVER.get().map(|s| s.token.as_str()).unwrap_or("");
    if token.is_empty() || !req.param("t").is_some_and(|t| proof_matches(t, token)) {
        return respond(&mut wr, "403 Forbidden", "text/plain", b"forbidden").await;
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("OPTIONS", _) => respond(&mut wr, "204 No Content", "text/plain", b"").await,
        ("GET", "/frames") => frames(rd, wr).await,
        ("GET", "/state") => json_reply(&mut wr, state()).await,
        ("POST", "/input") => {
            let v: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
            let r = current()
                .ok_or_else(|| anyhow!("not connected"))
                .and_then(|l| l.input(&v));
            match r {
                Ok(()) => json_reply(&mut wr, json!({"ok": true})).await,
                Err(e) => json_reply(&mut wr, json!({"ok": false, "error": e.to_string()})).await,
            }
        }
        ("POST", "/share") => {
            if let Some(l) = current() {
                l.share(true);
            }
            json_reply(&mut wr, json!({"ok": true})).await
        }
        _ => respond(&mut wr, "404 Not Found", "text/plain", b"not found").await,
    }
}

/// What the window shows over the picture: connecting, waiting for "Start now", declined, ended.
fn state() -> Value {
    if let Some(svc) = SERVICE.get() {
        super::poke(svc);
    }
    let link = current();
    json!({
        "connected": link.is_some(),
        "sharing": link.as_ref().map(|l| l.sharing()).unwrap_or_else(|| "off".into()),
        "name": link.as_ref().map(|l| l.hello.name.clone()),
        "width": link.as_ref().map(|l| l.hello.width),
        "height": link.as_ref().map(|l| l.hello.height),
        // The window names the button of Android's sharing question, which differs by version.
        "android": link.as_ref().map(|l| l.hello.sdk),
        "error": if link.is_some() { None } else { super::last_error() },
    })
}

/// Keeps the phone sharing while this stream is open.
struct Watching(Arc<Link>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.unwatch();
    }
}

/// Streams frames as they come until the window goes away. Survives the phone reconnecting: it
/// waits for the next connection and asks it to share again.
async fn frames(mut rd: OwnedReadHalf, mut wr: OwnedWriteHalf) -> Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary={BOUNDARY}\r\n\
         Cache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n"
    );
    wr.write_all(head.as_bytes()).await?;
    // The page never sends more; a read returning means it closed.
    let mut gone = Box::pin(async move {
        let mut b = [0u8; 64];
        while rd.read(&mut b).await.is_ok_and(|n| n > 0) {}
    });
    loop {
        let Some(link) = current() else {
            tokio::select! {
                _ = &mut gone => return Ok(()),
                _ = tokio::time::sleep(Duration::from_millis(500)) => continue,
            }
        };
        link.watch();
        let _watching = Watching(link.clone());
        let mut rx = link.frames();
        loop {
            let frame = rx.borrow_and_update().clone();
            if let Some(f) = frame {
                let part = format!(
                    "--{BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                    f.len()
                );
                wr.write_all(part.as_bytes()).await?;
                wr.write_all(&f).await?;
                wr.write_all(b"\r\n").await?;
                wr.flush().await?;
            }
            tokio::select! {
                _ = &mut gone => return Ok(()),
                changed = rx.changed() => if changed.is_err() { break },
            }
        }
    }
}
