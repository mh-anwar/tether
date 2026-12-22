//! Notices the computer waking from sleep and the network changing. `NetWatch::poll` compares
//! cheap kernel state (boot clock against the monotonic clock, the routing table); `Wakeups` says
//! when to poll: the kernel's route netlink groups report link and route changes, and a
//! timerfd armed with `TFD_TIMER_CANCEL_ON_SET` is cancelled when the wall clock jumps, which the
//! kernel also does on resume (`timekeeping_resume` calls `timerfd_resume`). No D-Bus: it works the
//! same on every desktop, with or without logind or NetworkManager. Where either source can't be
//! opened, `Wakeups::complete` is false and the caller keeps polling on a short timer.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    net::UdpSocket,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

use tokio::io::unix::AsyncFd;

/// Sleeps shorter than this keep their links: the phone usually still has them open.
const LONG_SLEEP: Duration = Duration::from_secs(20);

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// Woke from a sleep long enough that open links are probably dead.
    pub woke: bool,
    pub network: bool,
}

pub struct NetWatch {
    start: Instant,
    /// Time asleep so far: boot clock minus the monotonic clock, which stops during suspend.
    slept: Option<f64>,
    net: Option<u64>,
}

impl Default for NetWatch {
    fn default() -> Self {
        Self::new()
    }
}

impl NetWatch {
    pub fn new() -> Self {
        let mut w = NetWatch {
            start: Instant::now(),
            slept: None,
            net: None,
        };
        w.slept = w.slept_secs();
        w.net = network_fingerprint();
        w
    }

    pub fn poll(&mut self) -> Change {
        let mut c = Change::default();
        if let Some(now) = self.slept_secs() {
            if let Some(before) = self.slept {
                c.woke = now - before > LONG_SLEEP.as_secs_f64();
            }
            self.slept = Some(now);
        }
        let net = network_fingerprint();
        c.network = net.is_some() && self.net.is_some() && net != self.net;
        if net.is_some() {
            self.net = net;
        }
        c
    }

    fn slept_secs(&self) -> Option<f64> {
        Some(boot_uptime()? - self.start.elapsed().as_secs_f64())
    }
}

/// Changes come in bursts (an interface goes down, its addresses and routes follow); wait for the
/// burst to end before looking, so one change is one poll.
const SETTLE: Duration = Duration::from_millis(500);

/// Kernel notifications that the network or the clock changed. Each is only a hint to call
/// `NetWatch::poll`, which decides whether anything that matters changed.
pub struct Wakeups {
    netlink: Option<AsyncFd<OwnedFd>>,
    clock: Option<AsyncFd<OwnedFd>>,
    /// When the last event taken from the kernel will have settled. Kept across cancelled calls
    /// of `changed`, so an event is never lost and its wait doesn't start over.
    settled_at: Option<tokio::time::Instant>,
}

impl Wakeups {
    /// Must be called inside a Tokio runtime.
    pub fn new() -> Self {
        Wakeups {
            netlink: open_netlink().and_then(watch),
            clock: open_clock_watch().and_then(watch),
            settled_at: None,
        }
    }

    /// True when both sources are open, so nothing is missed between polls.
    pub fn complete(&self) -> bool {
        self.netlink.is_some() && self.clock.is_some()
    }

    /// Resolves after the network or the wall clock changed (resume included), once the burst
    /// has settled. Never resolves if neither source could be opened. Cancel-safe.
    pub async fn changed(&mut self) {
        let at = match self.settled_at {
            Some(at) => at,
            None => {
                self.wait_for_event().await;
                *self.settled_at.insert(tokio::time::Instant::now() + SETTLE)
            }
        };
        tokio::time::sleep_until(at).await;
        if let Some(fd) = &self.netlink {
            let _ = drain(fd.get_ref());
        }
        if let Some(fd) = &self.clock {
            let _ = rearm_clock_watch(fd.get_ref());
        }
        self.settled_at = None;
    }

    async fn wait_for_event(&mut self) {
        let netlink = async {
            match &self.netlink {
                Some(fd) => readable(fd, drain).await,
                None => std::future::pending().await,
            }
        };
        let clock = async {
            match &self.clock {
                Some(fd) => readable(fd, rearm_clock_watch).await,
                None => std::future::pending().await,
            }
        };
        let (netlink_ok, clock_ok) = tokio::select! {
            ok = netlink => (ok, true),
            ok = clock => (true, ok),
        };
        // A source that failed hard stops reporting; drop it so it isn't a busy loop, and the
        // caller sees `complete()` turn false and goes back to polling.
        if !netlink_ok {
            self.netlink = None;
        }
        if !clock_ok {
            self.clock = None;
        }
    }
}

impl Default for Wakeups {
    fn default() -> Self {
        Self::new()
    }
}

fn watch(fd: OwnedFd) -> Option<AsyncFd<OwnedFd>> {
    // SAFETY: the `OwnedFd` moves into the `AsyncFd`, so the descriptor stays open and the same
    // for as long as it is registered.
    unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }.ok()
}

/// Waits until `fd` is readable and `consume` takes an event from it. False if the fd is broken.
async fn readable(fd: &AsyncFd<OwnedFd>, consume: fn(&OwnedFd) -> Option<bool>) -> bool {
    loop {
        let Ok(mut guard) = fd.readable().await else {
            return false;
        };
        let got = consume(fd.get_ref());
        guard.clear_ready();
        match got {
            Some(true) => return true,
            Some(false) => continue,
            None => return false,
        }
    }
}

/// Reads every queued netlink message. True if there was at least one, or the queue overflowed
/// (ENOBUFS: events were lost, so something changed).
fn drain(fd: &OwnedFd) -> Option<bool> {
    let mut buf = [0u8; 8192];
    let mut any = false;
    loop {
        // SAFETY: `buf` is valid for `buf.len()` bytes for the duration of the call.
        let n = unsafe {
            libc::recv(
                fd.as_raw_fd(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                libc::MSG_DONTWAIT,
            )
        };
        if n > 0 {
            any = true;
            continue;
        }
        if n == 0 {
            return Some(any);
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOBUFS) => any = true,
            Some(libc::EINTR) => {}
            Some(libc::EAGAIN) => return Some(any),
            _ => return None,
        }
    }
}

/// A route netlink socket subscribed to link and route changes, IPv4 and IPv6. Not address changes:
/// the kernel reports every address lifetime refresh (20 a minute on a busy machine, each a wakeup
/// for nothing), while a new network always changes routes too (a default or a subnet route). An
/// address that changes with no route change is still caught by the minute's fallback tick.
fn open_netlink() -> Option<OwnedFd> {
    // SAFETY: plain socket creation; the fd is owned right away.
    let raw = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        )
    };
    if raw < 0 {
        return None;
    }
    // SAFETY: `raw` is a fresh fd nobody else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: sockaddr_nl is plain data; all-zero is valid.
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_groups = (libc::RTMGRP_LINK | libc::RTMGRP_IPV4_ROUTE | libc::RTMGRP_IPV6_ROUTE) as u32;
    // SAFETY: `addr` is a valid sockaddr_nl and the length matches it.
    let r = unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&addr as *const libc::sockaddr_nl).cast(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    };
    (r == 0).then_some(fd)
}

/// A timerfd on the wall clock, set far ahead with `TFD_TIMER_CANCEL_ON_SET`: it becomes readable
/// (the read fails with ECANCELED) when the wall clock is set or the computer resumes.
fn open_clock_watch() -> Option<OwnedFd> {
    // SAFETY: plain timerfd creation; the fd is owned right away.
    let raw = unsafe {
        libc::timerfd_create(libc::CLOCK_REALTIME, libc::TFD_NONBLOCK | libc::TFD_CLOEXEC)
    };
    if raw < 0 {
        return None;
    }
    // SAFETY: `raw` is a fresh fd nobody else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    arm_clock_watch(&fd).then_some(fd)
}

fn arm_clock_watch(fd: &OwnedFd) -> bool {
    // SAFETY: itimerspec is plain data; all-zero is valid.
    let mut spec: libc::itimerspec = unsafe { std::mem::zeroed() };
    // Absolute time far in the future (year 2286): the timer itself never fires.
    spec.it_value.tv_sec = 9_999_999_999;
    // SAFETY: `spec` is valid; the old value isn't wanted.
    let r = unsafe {
        libc::timerfd_settime(
            fd.as_raw_fd(),
            libc::TFD_TIMER_ABSTIME | libc::TFD_TIMER_CANCEL_ON_SET,
            &spec,
            std::ptr::null_mut(),
        )
    };
    r == 0
}

/// Clears a cancelled clock watch and arms it again for the next jump. True if it had been
/// cancelled (the clock jumped); None if it can't be armed again.
fn rearm_clock_watch(fd: &OwnedFd) -> Option<bool> {
    let mut n = 0u64;
    // SAFETY: reads at most 8 bytes into `n`.
    let r = unsafe { libc::read(fd.as_raw_fd(), (&mut n as *mut u64).cast(), 8) };
    let jumped = r < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECANCELED);
    arm_clock_watch(fd).then_some(jumped)
}

/// /proc/uptime counts time in suspend (CLOCK_BOOTTIME); `Instant` doesn't.
fn boot_uptime() -> Option<f64> {
    let s = std::fs::read_to_string("/proc/uptime").ok()?;
    s.split_whitespace().next()?.parse().ok()
}

/// The routing table plus the address we'd use to reach the internet: changes when Wi-Fi
/// switches networks, a cable is plugged in, a VPN comes up, or DHCP hands out a new address.
fn network_fingerprint() -> Option<u64> {
    let mut h = DefaultHasher::new();
    let mut any = false;
    // Only the columns that describe a route; RefCnt and Use are counters.
    for (path, cols) in [
        ("/proc/net/route", &[0usize, 1, 2, 3, 6, 7][..]),
        ("/proc/net/ipv6_route", &[0, 1, 2, 3, 4, 5, 8, 9][..]),
    ] {
        if let Ok(s) = std::fs::read_to_string(path) {
            for line in s.lines() {
                let f: Vec<&str> = line.split_whitespace().collect();
                for &c in cols {
                    f.get(c).hash(&mut h);
                }
            }
            any = true;
        }
    }
    // Connecting a UDP socket sends nothing; it only picks the outgoing address.
    if let Ok(addr) = UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("192.0.2.1:9").map(|_| s))
        .and_then(|s| s.local_addr())
    {
        addr.ip().hash(&mut h);
        any = true;
    }
    any.then(|| h.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_system_reports_nothing() {
        let mut w = NetWatch::new();
        assert_eq!(w.poll(), Change::default());
    }

    #[tokio::test]
    async fn kernel_sources_open() {
        // Both are plain unprivileged kernel interfaces; if this fails on a machine, Tether falls
        // back to polling there.
        let w = Wakeups::new();
        assert!(w.complete());
    }

    #[test]
    fn a_jump_in_the_boot_clock_is_a_wake() {
        let mut w = NetWatch::new();
        // Pretend we last looked before a 60 s sleep.
        w.slept = w.slept.map(|s| s - 60.0);
        assert!(w.poll().woke);
        assert!(!w.poll().woke);
    }
}
