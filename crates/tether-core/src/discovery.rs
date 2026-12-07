//! UDP announcements on port 1716.
//! kdeconnect-kde:core/backends/lan/lanlinkprovider.cpp `broadcastToNetwork` / `udpBroadcastReceived`.

use std::net::{Ipv4Addr, SocketAddr};

use tokio::net::UdpSocket;

use crate::{identity::UDP_PORT, Result};

/// Binds the announcement socket exclusively. No SO_REUSEADDR: with it, a KDE Connect or Valent
/// still running on 1716 would silently receive some of the phone's announcements instead of us.
/// Override both discovery and TCP ports for isolated daemon tests.
pub fn port() -> Result<u16> {
    match std::env::var("TETHER_PORT") {
        Ok(v) => v
            .parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or_else(|| crate::Error::Protocol("invalid TETHER_PORT".into())),
        Err(std::env::VarError::NotPresent) => Ok(UDP_PORT),
        Err(e) => Err(crate::Error::Protocol(e.to_string())),
    }
}

/// The address every socket we listen on binds to: all interfaces, unless `TETHER_BIND` names one.
/// Tests set it to a loopback or private address so a real device on the LAN can't reach them; a
/// value that isn't an IPv4 address is an error rather than a silent fall back to every interface.
pub fn bind_ip() -> Result<Ipv4Addr> {
    parse_bind(std::env::var("TETHER_BIND").ok().as_deref())
}

fn parse_bind(value: Option<&str>) -> Result<Ipv4Addr> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(Ipv4Addr::UNSPECIFIED),
        Some(v) => v
            .parse()
            .map_err(|_| crate::Error::Protocol("invalid TETHER_BIND".into())),
    }
}

/// True when `TETHER_BIND` limits us to one address. Then nothing is broadcast or sent to
/// multicast groups either: those leave through whatever interface the system picks, which would
/// announce a test run to the whole LAN. Phones are reached by manual address only.
pub fn isolated() -> bool {
    bind_ip().map_or(true, |ip| !ip.is_unspecified())
}

pub fn bind() -> Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::from((bind_ip()?, port()?)).into())?;
    Ok(UdpSocket::from_std(s.into())?)
}

/// A send-only socket for when 1716 is taken: we can still announce, peers then connect to us.
pub async fn bind_send_only() -> Result<UdpSocket> {
    let s = UdpSocket::bind((bind_ip()?, 0)).await?;
    s.set_broadcast(true)?;
    Ok(s)
}

pub fn broadcast_targets(manual: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut v = vec![];
    if !isolated() {
        v.push(SocketAddr::from((
            Ipv4Addr::BROADCAST,
            port().unwrap_or(UDP_PORT),
        )));
    }
    v.extend_from_slice(manual);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_defaults_to_every_interface() {
        assert_eq!(parse_bind(None).unwrap(), Ipv4Addr::UNSPECIFIED);
        assert_eq!(parse_bind(Some("  ")).unwrap(), Ipv4Addr::UNSPECIFIED);
    }

    #[test]
    fn bind_takes_one_address_and_refuses_anything_else() {
        assert_eq!(parse_bind(Some("127.0.0.1")).unwrap(), Ipv4Addr::LOCALHOST);
        // A typo must not quietly listen on the LAN.
        assert!(parse_bind(Some("localhost")).is_err());
        assert!(parse_bind(Some("::1")).is_err());
    }
}
