//! Establishing an authenticated link over TCP + TLS.
//!
//! kdeconnect-kde:core/backends/lan/lanlinkprovider.cpp: the side that *opens* the TCP
//! connection (in response to a UDP announcement) sends its identity in plain text and then acts
//! as the TLS **server**; the side that accepted the connection reads that identity and acts as
//! the TLS **client**. With protocol v8 both sides then send their identity again inside TLS,
//! and only that copy is trusted.

use std::{net::SocketAddr, time::Duration};

use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use tracing::debug;

use crate::{
    cert,
    identity::{Identity, PROTOCOL_VERSION},
    packet::{Packet, MAX_PACKET_LEN},
    tls::TlsContext,
    Error, Result,
};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

fn handshake_timeout() -> Duration {
    if std::env::var_os("TETHER_PORT").is_none() {
        return HANDSHAKE_TIMEOUT;
    }
    std::env::var("TETHER_TEST_HANDSHAKE_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis)
        .unwrap_or(HANDSHAKE_TIMEOUT)
}
/// Applies to the plain identity and the one inside TLS alike; a real phone's is a few KiB
/// (kdeconnect-android caps it at 512 KiB, `LanLinkProvider.MAX_IDENTITY_PACKET_SIZE`).
const MAX_IDENTITY_LEN: usize = 64 * 1024;
/// Keepalive only probes an idle socket. Once we have written something the phone never
/// acknowledged (it walked out of Wi-Fi range mid-send), Linux retransmits for ~15 minutes
/// before giving up, and the device would show as connected all that time. This bounds it.
const USER_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Link {
    pub peer: Identity,
    pub peer_cert: Vec<u8>,
    pub addr: SocketAddr,
    /// Buffered so bytes that arrived right after the identity aren't lost.
    pub stream: BufReader<TlsStream<TcpStream>>,
}

/// We opened the connection to an address whose device we don't know yet.
pub async fn connect(addr: SocketAddr, local: &Identity, tls: &TlsContext) -> Result<Link> {
    connect_to(addr, local, tls, None).await
}

/// We opened the connection (after hearing the peer's announcement, or to redial it). With the
/// peer's id known, the plain identity names it: kdeconnect-kde 26.12 closes connections whose
/// `targetDeviceId` is missing (`DeviceInfo::isValidConnectionPacket`), and both upstreams close
/// one aimed at another device, so a stale address can't land on whoever holds it now.
pub async fn connect_to(
    addr: SocketAddr,
    local: &Identity,
    tls: &TlsContext,
    target: Option<&str>,
) -> Result<Link> {
    let _slot = tls.dial_slot()?;
    let mut hello = local.to_packet();
    if let Some(target) = target {
        hello.body.insert("targetDeviceId".into(), target.into());
        hello
            .body
            .insert("targetProtocolVersion".into(), PROTOCOL_VERSION.into());
    }
    timeout(handshake_timeout(), async {
        // A LAN or VPN peer answers in well under a second; an address that went nowhere
        // (a stale or made-up announcement) shouldn't hold a dial slot for the full handshake.
        let mut tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await??;
        configure(&tcp);
        tcp.write_all(&hello.to_line()).await?;
        let stream = TlsAcceptor::from(tls.server.clone()).accept(tcp).await?;
        finish(TlsStream::Server(stream), addr, local, None).await
    })
    .await?
}

/// The peer opened the connection to our TCP listener.
pub async fn accept(
    tcp: TcpStream,
    addr: SocketAddr,
    local: &Identity,
    tls: &TlsContext,
) -> Result<Link> {
    accept_with_slot(tcp, addr, local, tls, tls.handshake_slot()?).await
}

pub(crate) async fn accept_with_slot(
    mut tcp: TcpStream,
    addr: SocketAddr,
    local: &Identity,
    tls: &TlsContext,
    _slot: tokio::sync::OwnedSemaphorePermit,
) -> Result<Link> {
    timeout(handshake_timeout(), async {
        configure(&tcp);
        let line = read_plain_line(&mut tcp).await?;
        let hello = Packet::from_line(&line)?;
        // kdeconnect-android LanLinkProvider.kt `tcpPacketReceived`: optional, but when present
        // they must be us. (Android sends the version as a string, hence the lenient read.)
        if hello
            .str("targetDeviceId")
            .is_some_and(|t| t != local.device_id)
        {
            return Err(Error::Protocol(
                "connection meant for another device".into(),
            ));
        }
        if hello
            .i64("targetProtocolVersion")
            .is_some_and(|v| v != PROTOCOL_VERSION)
        {
            return Err(Error::Protocol(
                "connection for another protocol version".into(),
            ));
        }
        let announced = Identity::from_packet(&hello)?;
        let stream = TlsConnector::from(tls.client.clone())
            .connect(TlsContext::server_name(), tcp)
            .await?;
        finish(TlsStream::Client(stream), addr, local, Some(announced)).await
    })
    .await?
}

async fn finish(
    stream: TlsStream<TcpStream>,
    addr: SocketAddr,
    local: &Identity,
    announced: Option<Identity>,
) -> Result<Link> {
    let peer_cert = {
        let (_, conn) = stream.get_ref();
        conn.peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.to_vec())
            .ok_or_else(|| Error::Protocol("peer sent no certificate".into()))?
    };

    let mut stream = BufReader::new(stream);
    write_packet(&mut stream, &local.to_packet()).await?;
    let line = match next_line(&mut stream, MAX_IDENTITY_LEN as u64).await? {
        Line::Packet(l) => l,
        Line::TooLong => return Err(Error::Protocol("identity too long".into())),
        Line::Eof => return Err(Error::Protocol("closed before identity".into())),
    };
    let peer = Identity::from_packet(&Packet::from_line(&line)?)?;

    if peer.protocol_version < PROTOCOL_VERSION {
        return Err(Error::Protocol(format!(
            "unsupported protocol version {}",
            peer.protocol_version
        )));
    }
    if let Some(a) = announced {
        if a.device_id != peer.device_id {
            return Err(Error::Protocol("device id changed during handshake".into()));
        }
    }
    // The certificate is what gets pinned, so it must belong to the id it claims.
    if cert::common_name(&peer_cert).as_deref() != Some(peer.device_id.as_str()) {
        return Err(Error::Protocol(
            "certificate does not match device id".into(),
        ));
    }
    Ok(Link {
        peer,
        peer_cert,
        addr,
        stream,
    })
}

fn configure(tcp: &TcpStream) {
    let _ = tcp.set_nodelay(true);
    // Keepalive notices a phone that vanished (Wi-Fi off, out of range) without waiting for a write.
    let sock = socket2::SockRef::from(tcp);
    let ka = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(10))
        .with_interval(Duration::from_secs(5));
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let ka = ka.with_retries(3);
    let _ = sock.set_tcp_keepalive(&ka);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let _ = sock.set_tcp_user_timeout(Some(USER_TIMEOUT));
}

/// Reads one byte at a time so nothing past the newline (the TLS handshake) is consumed.
async fn read_plain_line(tcp: &mut TcpStream) -> Result<Vec<u8>> {
    let mut line = Vec::with_capacity(512);
    loop {
        let b = tcp.read_u8().await?;
        if b == b'\n' {
            return Ok(line);
        }
        if line.len() >= MAX_IDENTITY_LEN {
            return Err(Error::Protocol("identity too long".into()));
        }
        line.push(b);
    }
}

enum Line {
    Packet(Vec<u8>),
    TooLong,
    Eof,
}

async fn next_line<R: AsyncBufRead + Unpin>(r: &mut R, max: u64) -> Result<Line> {
    let mut buf = Vec::new();
    let n = r.take(max).read_until(b'\n', &mut buf).await?;
    if n == 0 {
        return Ok(Line::Eof);
    }
    if buf.last() == Some(&b'\n') {
        return Ok(Line::Packet(buf));
    }
    if n as u64 >= max {
        return Ok(Line::TooLong);
    }
    Ok(Line::Eof) // connection closed mid-line
}

/// Drops the rest of an over-long line without buffering it. False if the stream ended first.
async fn skip_line<R: AsyncBufRead + Unpin>(r: &mut R) -> Result<bool> {
    loop {
        let buf = r.fill_buf().await?;
        if buf.is_empty() {
            return Ok(false);
        }
        if let Some(i) = buf.iter().position(|&b| b == b'\n') {
            r.consume(i + 1);
            return Ok(true);
        }
        let n = buf.len();
        r.consume(n);
    }
}

/// One packet line, or `None` on end of stream. A line over `MAX_PACKET_LEN` is skipped and the
/// link kept, like kdeconnect-android `LanLink.startListening`: dropping the link instead made
/// the phone resend the same reply on reconnect (a long conversation, say), forever.
pub async fn read_line<R: AsyncBufRead + Unpin>(r: &mut R) -> Result<Option<Vec<u8>>> {
    loop {
        match next_line(r, MAX_PACKET_LEN).await? {
            Line::Packet(l) => return Ok(Some(l)),
            Line::Eof => return Ok(None),
            Line::TooLong => {
                debug!("skipping a packet over {MAX_PACKET_LEN} bytes");
                if !skip_line(r).await? {
                    return Ok(None);
                }
            }
        }
    }
}

pub async fn write_packet<W: AsyncWrite + Unpin>(w: &mut W, p: &Packet) -> Result<()> {
    w.write_all(&p.to_line()).await?;
    w.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cert::LocalCert, identity::new_device_id};
    use tokio::net::TcpListener;

    fn ident(id: &str) -> Identity {
        Identity {
            device_id: id.into(),
            device_name: "test".into(),
            device_type: "desktop".into(),
            protocol_version: 8,
            incoming_capabilities: vec![],
            outgoing_capabilities: vec![],
            tcp_port: Some(1716),
        }
    }

    #[tokio::test]
    async fn handshake_both_roles() -> Result<()> {
        let (ida, idb) = (new_device_id(), new_device_id());
        let (ca, cb) = (LocalCert::generate(&ida)?, LocalCert::generate(&idb)?);
        let (ta, tb) = (TlsContext::new(&ca)?, TlsContext::new(&cb)?);
        let (a, b) = (ident(&ida), ident(&idb));

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let (tcp, peer) = listener.accept().await?;
            accept(tcp, peer, &b, &tb).await
        });
        let la = connect(addr, &a, &ta).await?;
        let lb = server.await.map_err(|e| Error::Protocol(e.to_string()))??;
        assert_eq!(la.peer.device_id, idb);
        assert_eq!(lb.peer.device_id, ida);
        assert_eq!(lb.peer_cert, ca.cert_der);
        assert_eq!(la.peer_cert, cb.cert_der);
        Ok(())
    }

    #[tokio::test]
    async fn rejects_cert_for_other_id() -> Result<()> {
        let (ida, idb) = (new_device_id(), new_device_id());
        // A's certificate claims a different id than A announces.
        let ca = LocalCert::generate(&new_device_id())?;
        let cb = LocalCert::generate(&idb)?;
        let (ta, tb) = (TlsContext::new(&ca)?, TlsContext::new(&cb)?);
        let (a, b) = (ident(&ida), ident(&idb));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let (tcp, peer) = listener.accept().await?;
            accept(tcp, peer, &b, &tb).await
        });
        let _ = connect(addr, &a, &ta).await;
        let res = server.await.map_err(|e| Error::Protocol(e.to_string()))?;
        assert!(res.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn oversized_line_is_skipped_not_fatal() -> Result<()> {
        let mut data = vec![b'x'; MAX_PACKET_LEN as usize + 10];
        data.push(b'\n');
        let ping = Packet::new("kdeconnect.ping", serde_json::json!({}));
        data.extend_from_slice(&ping.to_line());
        let mut r = BufReader::new(&data[..]);
        let line = read_line(&mut r).await?;
        assert_eq!(line.map(|l| Packet::from_line(&l).ok()), Some(Some(ping)));
        assert_eq!(read_line(&mut r).await?, None);
        Ok(())
    }

    #[tokio::test]
    async fn link_sockets_bound_unacknowledged_writes() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let tcp = TcpStream::connect(listener.local_addr()?).await?;
        configure(&tcp);
        let sock = socket2::SockRef::from(&tcp);
        assert_eq!(sock.tcp_user_timeout()?, Some(USER_TIMEOUT));
        assert!(sock.keepalive()?);
        Ok(())
    }

    #[tokio::test]
    async fn oversized_secure_identity_is_refused() -> Result<()> {
        let (ida, idb) = (new_device_id(), new_device_id());
        let (ca, cb) = (LocalCert::generate(&ida)?, LocalCert::generate(&idb)?);
        let (ta, tb) = (TlsContext::new(&ca)?, TlsContext::new(&cb)?);
        let b = ident(&idb);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let (tcp, peer) = listener.accept().await?;
            accept(tcp, peer, &b, &tb).await
        });
        // A peer whose identity inside TLS carries a capability list of several MiB.
        let mut a = ident(&ida);
        let mut tcp = TcpStream::connect(addr).await?;
        tcp.write_all(&a.to_packet().to_line()).await?;
        let mut tls = TlsAcceptor::from(ta.server.clone()).accept(tcp).await?;
        a.incoming_capabilities = vec!["kdeconnect.x".repeat(1000); 400];
        let _ = tls.write_all(&a.to_packet().to_line()).await;
        let res = server.await.map_err(|e| Error::Protocol(e.to_string()))?;
        assert!(
            matches!(&res, Err(Error::Protocol(m)) if m == "identity too long"),
            "{:?}",
            res.map(|l| l.peer.device_id)
        );
        Ok(())
    }

    #[tokio::test]
    async fn connection_for_another_device_is_refused() -> Result<()> {
        let (ida, idb) = (new_device_id(), new_device_id());
        let (ca, cb) = (LocalCert::generate(&ida)?, LocalCert::generate(&idb)?);
        let (ta, tb) = (TlsContext::new(&ca)?, TlsContext::new(&cb)?);
        let (a, b) = (ident(&ida), ident(&idb));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let server = tokio::spawn(async move {
            let mut results = vec![];
            for _ in 0..2 {
                let (tcp, peer) = listener.accept().await?;
                results.push(accept(tcp, peer, &b, &tb).await.map(|l| l.peer.device_id));
            }
            Ok::<_, Error>(results)
        });
        let other = new_device_id();
        assert!(connect_to(addr, &a, &ta, Some(&other)).await.is_err());
        let la = connect_to(addr, &a, &ta, Some(&idb)).await?;
        assert_eq!(la.peer.device_id, idb);
        let results = server.await.map_err(|e| Error::Protocol(e.to_string()))??;
        assert!(results[0].is_err());
        assert_eq!(results[1].as_ref().ok(), Some(&ida));
        Ok(())
    }

    #[test]
    fn handshake_timeout_default_is_ten_seconds() {
        assert_eq!(HANDSHAKE_TIMEOUT, Duration::from_secs(10));
    }
}
