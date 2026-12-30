//! Pairing with the phone's wireless debugging: by QR code, or by the 6-digit code.

use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tether_core::Service;
use tracing::{info, warn};

use super::{
    connect_phone, new_attempt, online_device, paired_marker, phone_addrs, services, set_if, state,
    tool, MdnsKind, Phase,
};
use crate::exec::run_input;

const PAIR_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) fn random_hex(n: usize) -> String {
    let mut s = String::new();
    while s.len() < n {
        s.push_str(&uuid::Uuid::new_v4().simple().to_string());
    }
    s.truncate(n);
    s
}

pub fn pair_qr(svc: &Service) -> Result<Value> {
    tool("adb").ok_or_else(|| anyhow!("adb isn't installed"))?;
    let name = format!("tether-{}", random_hex(6));
    let password = random_hex(12);
    let attempt = new_attempt(Some(Phase::Waiting), Some((name.clone(), password.clone())));
    let svc = svc.clone();
    tokio::spawn(async move {
        let result = wait_for_scan(&svc, &name, &password, attempt).await;
        match result {
            Ok(ip) => finish_connect(&svc, Some(ip), attempt).await,
            Err(e) => {
                set_if(attempt, Phase::Idle, Some(e.to_string()));
            }
        }
    });
    Ok(json!(true))
}

async fn wait_for_scan(svc: &Service, name: &str, password: &str, attempt: u64) -> Result<String> {
    let start = Instant::now();
    let mut tried = HashSet::new();
    let mut round = 0u32;
    while start.elapsed() < PAIR_TIMEOUT {
        if state().attempt != attempt {
            bail!("cancelled");
        }
        // Asked every round: KDE Connect may reconnect, or the phone change address, meanwhile.
        let ips = phone_addrs(svc);
        if let Some(m) = services(&ips)
            .await
            .into_iter()
            .find(|m| m.kind == MdnsKind::Pairing && m.instance == name)
        {
            if !set_if(attempt, Phase::Pairing, None) {
                bail!("cancelled");
            }
            match try_pair(&m.addr, password).await? {
                PairResult::Paired => return Ok(m.addr.ip().to_string()),
                PairResult::WrongCode => {
                    bail!("Pairing didn't work. Show a new code and scan it again.")
                }
                PairResult::Failed => bail!(PAIR_FAILED),
            }
        }
        // Nothing heard yet: the network may hide the phone's announcements altogether. After a few
        // seconds, and then now and then, try our password on the phone's open ports instead.
        if round % 8 == 4 {
            if let Some(addr) = pair_by_sweep(&ips, password, &mut tried, attempt).await? {
                return Ok(addr.ip().to_string());
            }
        }
        round += 1;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!(
        "Your phone didn't answer. Check that it's on the same Wi-Fi as this computer, then show a \
         new code and scan it again."
    )
}

const PAIR_FAILED: &str =
    "Pairing didn't work. Open Wireless debugging on the phone and try again.";

enum PairResult {
    Paired,
    /// The port was the pairing port, but the code or password was wrong.
    WrongCode,
    /// Anything else, including a port that isn't the pairing port at all.
    Failed,
}

async fn try_pair(addr: &SocketAddr, secret: &str) -> Result<PairResult> {
    // adb reads the code from stdin when it isn't an argument (adb client/commandline.cpp, "pair").
    let prog = tool("adb").ok_or_else(|| anyhow!("adb isn't installed"))?;
    let out = match run_input(
        &prog,
        &["pair", &addr.to_string()],
        Some(secret),
        Duration::from_secs(20),
    )
    .await
    {
        Ok((_, out)) => out,
        Err(e) => {
            warn!("adb pair {addr}: {e:#}");
            return Ok(PairResult::Failed);
        }
    };
    if out.contains("Successfully paired") {
        let marker = paired_marker();
        if let Some(dir) = marker.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(marker, "");
        info!("paired with the phone for apps at {addr}");
        return Ok(PairResult::Paired);
    }
    // adb says "Wrong password or connection was dropped" for both, so it only means a wrong code
    // when we know this is the pairing port.
    info!("adb pair {addr}: {}", out.trim());
    if out.to_lowercase().contains("wrong password") {
        return Ok(PairResult::WrongCode);
    }
    Ok(PairResult::Failed)
}

/// The last resort when the phone's announcements never arrive: try `secret` on each TCP port open on
/// the phone (see mdns_probe::open_ports). Ports that failed once are in `tried` and skipped later,
/// so the connect port isn't retried every round.
async fn pair_by_sweep(
    ips: &[IpAddr],
    secret: &str,
    tried: &mut HashSet<SocketAddr>,
    attempt: u64,
) -> Result<Option<SocketAddr>> {
    for ip in ips.iter().filter(|ip| ip.is_ipv4()) {
        let ports = crate::mdns_probe::open_ports(*ip).await;
        // KDE Connect's own ports are never adb's.
        let candidates: Vec<SocketAddr> = ports
            .into_iter()
            .filter(|p| !(1714..=1764).contains(p))
            .map(|p| SocketAddr::new(*ip, p))
            .filter(|a| !tried.contains(a))
            .collect();
        if !candidates.is_empty() {
            info!("phone apps: trying ports on the phone directly: {candidates:?}");
        }
        for addr in candidates {
            if state().attempt != attempt {
                bail!("cancelled");
            }
            match try_pair(&addr, secret).await? {
                PairResult::Paired => return Ok(Some(addr)),
                PairResult::WrongCode => {
                    bail!("The code didn't match. Check it and try again.")
                }
                PairResult::Failed => {
                    tried.insert(addr);
                }
            }
        }
    }
    Ok(None)
}

/// After pairing, the phone advertises its connect port; adb often connects by itself.
async fn finish_connect(svc: &Service, ip: Option<String>, attempt: u64) {
    if !set_if(attempt, Phase::Connecting, None) {
        return;
    }
    for _ in 0..30 {
        if state().attempt != attempt {
            return;
        }
        if let Ok(Some(_)) = online_device(svc).await {
            set_if(attempt, Phase::Idle, None);
            return;
        }
        let mut ips = phone_addrs(svc);
        if let Some(a) = ip.as_ref().and_then(|ip| ip.parse::<IpAddr>().ok()) {
            ips = vec![a];
        }
        if matches!(connect_phone(&ips, attempt).await, Ok(true)) {
            set_if(attempt, Phase::Idle, None);
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    set_if(
        attempt,
        Phase::Idle,
        Some(
            "Paired, but the phone can't be reached. Check that Wireless debugging is still on."
                .into(),
        ),
    );
}

/// Pairs with the 6-digit code from "Pair device with pairing code". `address` is only for the rare
/// case it was typed by hand; normally Tether has spotted the pairing port, or finds it now.
pub async fn pair_code(svc: &Service, address: Option<&str>, code: &str) -> Result<Value> {
    let typed: Option<SocketAddr> = match address.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => Some(a.parse().map_err(|_| {
            anyhow!("Type the address as shown on the phone, like 192.168.1.20:41234.")
        })?),
        None => None,
    };
    let code: String = code.chars().filter(char::is_ascii_digit).collect();
    if code.len() != 6 {
        bail!("The pairing code has 6 digits.");
    }
    let spotted = state().code_addr;
    let attempt = new_attempt(Some(Phase::Pairing), None);
    let result = pair_with_code(svc, typed.or(spotted), &code, attempt).await;
    match result {
        Ok(addr) => {
            let svc = svc.clone();
            tokio::spawn(async move {
                finish_connect(&svc, Some(addr.ip().to_string()), attempt).await
            });
            Ok(json!(true))
        }
        Err(e) => {
            set_if(attempt, Phase::Idle, None);
            Err(e)
        }
    }
}

async fn pair_with_code(
    svc: &Service,
    known: Option<SocketAddr>,
    code: &str,
    attempt: u64,
) -> Result<SocketAddr> {
    let mut tried = HashSet::new();
    if let Some(addr) = known {
        match try_pair(&addr, code).await? {
            PairResult::Paired => return Ok(addr),
            PairResult::WrongCode => bail!("The code didn't match. Check it and try again."),
            PairResult::Failed => {
                tried.insert(addr);
            }
        }
    }
    let ips = phone_addrs(svc);
    if ips.is_empty() {
        bail!(
            "Tether can't see your phone right now. Check that it shows as connected in Tether and \
             is on the same Wi-Fi."
        );
    }
    match pair_by_sweep(&ips, code, &mut tried, attempt).await? {
        Some(addr) => Ok(addr),
        None => bail!(
            "Couldn't reach the pairing screen on your phone. Keep the screen with the code open, \
             check Wireless debugging is still on, and try again."
        ),
    }
}

pub fn cancel() -> Value {
    new_attempt(None, None);
    json!(true)
}

/// Code pairing: watch for the phone's pairing service so the window can fill in the address and the
/// owner types only the 6 digits. Runs until another attempt starts or the timeout.
pub fn find_pairing_port(svc: &Service) -> Value {
    let attempt = new_attempt(None, None);
    let svc = svc.clone();
    tokio::spawn(async move {
        let start = Instant::now();
        while start.elapsed() < PAIR_TIMEOUT && state().attempt == attempt {
            let ips = phone_addrs(&svc);
            let found = services(&ips)
                .await
                .into_iter()
                .find(|m| m.kind == MdnsKind::Pairing && ips.contains(&m.addr.ip()));
            {
                let mut s = state();
                if s.attempt != attempt {
                    return;
                }
                s.code_addr = found.map(|m| m.addr);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    json!(true)
}

/// The QR code as an SVG path, dark modules on a light square with the standard quiet zone.
pub(super) fn qr_svg(data: &str) -> Result<String> {
    let code = qrcode::QrCode::new(data.as_bytes()).map_err(|e| anyhow!("QR code: {e}"))?;
    let w = code.width();
    let colors = code.to_colors();
    let quiet = 4;
    let size = w + 2 * quiet;
    let mut path = String::new();
    for y in 0..w {
        for x in 0..w {
            if colors[y * w + x] == qrcode::Color::Dark {
                path.push_str(&format!("M{} {}h1v1h-1z", x + quiet, y + quiet));
            }
        }
    }
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" shape-rendering="crispEdges"><rect width="{size}" height="{size}" fill="#fff"/><path d="{path}" fill="#000"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr() {
        let svg = qr_svg("WIFI:T:ADB;S:tether-abc123;P:0123456789ab;;").unwrap();
        assert!(svg.starts_with("<svg") && svg.contains("h1v1h-1z"));
    }
}
