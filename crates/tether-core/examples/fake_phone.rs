//! Stand-in phone. Optional third argument: JSON-lines control socket.
//! `FAKE_SCREEN_PORT` also runs a stand-in Tether Screen app (see `sim::screen`).
use std::{path::PathBuf, time::Duration};
use tether_core::{sim::Simulator, Packet};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let addr = args
        .next()
        .unwrap_or_else(|| "127.0.0.1:1716".into())
        .parse()?;
    let dir = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "/tmp/tether-fake-phone".into()),
    );
    let omitted = std::env::var("FAKE_PHONE_OMIT_CAPABILITIES").unwrap_or_default();
    let keep = |cap: &String| !omitted.split(',').any(|omit| omit.trim() == cap);
    let sim = Simulator::with_capabilities(
        &dir,
        tether_core::plugins::outgoing_capabilities()
            .into_iter()
            .filter(keep)
            .collect(),
        tether_core::plugins::incoming_capabilities()
            .into_iter()
            .filter(keep)
            .collect(),
    )
    .await?;
    if let Some(socket) = args.next() {
        sim.control_socket(socket).await?;
    }
    media_test_control(sim.clone());
    file_control(sim.clone());
    screen_app(sim.clone()).await?;
    loop {
        if sim.connect(addr).await.is_ok() {
            if !dir.join("paired").exists() {
                sim.pair().await?;
                println!("asked to pair; run `tether accept`");
            }
            while sim.connected() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

/// Opt-in file control for testing/media: each `*.json` packet dropped into `$FAKE_PHONE_CONTROL`
/// is sent (with the file at `testPayloadPath` as its payload), every received packet is appended
/// to `received.jsonl`, and the newest received payload is written to `payload.bin`.
fn media_test_control(sim: Simulator) {
    let Some(dir) = std::env::var_os("FAKE_PHONE_CONTROL").map(PathBuf::from) else {
        return;
    };
    tokio::spawn(async move {
        use std::io::Write;
        let mut logged = 0;
        loop {
            let mut paths = std::fs::read_dir(&dir)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.extension().is_some_and(|e| e == "json"))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            paths.sort();
            for path in paths {
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let _ = std::fs::remove_file(&path);
                let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                    continue;
                };
                let payload_path = value
                    .as_object_mut()
                    .and_then(|v| v.remove("testPayloadPath"))
                    .and_then(|v| v.as_str().map(String::from));
                let Ok(packet) = serde_json::from_value::<Packet>(value) else {
                    continue;
                };
                match payload_path.map(std::fs::read) {
                    Some(Ok(data)) => {
                        let _ = sim.send_payload(packet, data).await;
                    }
                    Some(Err(_)) => {}
                    None => {
                        let _ = sim.send(packet).await;
                    }
                }
            }
            let received = sim.received();
            logged = logged.min(received.len());
            if received.len() > logged {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("received.jsonl"))
                {
                    for r in &received[logged..] {
                        let _ = writeln!(
                            f,
                            "{}",
                            serde_json::to_string(&r.packet).unwrap_or_default()
                        );
                        if !r.payload.is_empty() {
                            let _ = std::fs::write(dir.join("payload.bin"), &r.payload);
                        }
                    }
                }
                logged = received.len();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

/// Opt-in file control for testing/computer/test_computer.py: packets appended to
/// `$FAKE_COMPUTER_DIR/send.jsonl` are sent, and every packet the phone receives is appended to
/// `received.jsonl`. The JSON control socket does the same for tests that can hold a socket.
fn file_control(sim: Simulator) {
    let Some(dir) = std::env::var_os("FAKE_COMPUTER_DIR").map(PathBuf::from) else {
        return;
    };
    tokio::spawn(async move {
        use std::io::Write;
        let (mut sent, mut logged) = (0, 0);
        loop {
            if let Ok(text) = std::fs::read_to_string(dir.join("send.jsonl")) {
                for line in text.lines().skip(sent) {
                    if let Ok(packet) = Packet::from_line(line.as_bytes()) {
                        let _ = sim.send(packet).await;
                    }
                }
                sent = text.lines().count();
            }
            let received = sim.received();
            logged = logged.min(received.len());
            if received.len() > logged {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("received.jsonl"))
                {
                    for r in &received[logged..] {
                        let _ = writeln!(
                            f,
                            "{}",
                            serde_json::to_string(&r.packet).unwrap_or_default()
                        );
                    }
                }
                logged = received.len();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
}

/// Opt-in stand-in for the Tether Screen app on `127.0.0.1:$FAKE_SCREEN_PORT`. It "taps" every
/// `tetherscreen://` link the computer shares, as the real phone's notification would be tapped.
/// `FAKE_SCREEN_CONSENT` (grant, deny, wait) answers the sharing dialog; input received is appended
/// to `$FAKE_SCREEN_LOG` as JSON lines. Two-factor codes: `FAKE_SCREEN_CODES` holds otpauth:// links
/// the app starts with; `FAKE_SCREEN_CONFIRM=deny` makes the person on the phone say no to requests
/// that need a yes (agents always do). Writing `confirm-all deny` or `confirm-all allow` to
/// `$FAKE_SCREEN_CONTROL` turns "Confirm on this phone" on for every caller and answers no or yes.
async fn screen_app(sim: Simulator) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use tether_core::sim::screen::{Consent, FakeScreen};
    let Some(port) = std::env::var("FAKE_SCREEN_PORT").ok() else {
        return Ok(());
    };
    let screen = FakeScreen::start(format!("127.0.0.1:{port}").parse()?).await?;
    screen.set_consent(Consent::from_name(
        &std::env::var("FAKE_SCREEN_CONSENT").unwrap_or_default(),
    ));
    if let Ok(links) = std::env::var("FAKE_SCREEN_CODES") {
        for a in tether_core::otp::parse_links(&links)
            .map(|i| i.accounts)
            .unwrap_or_default()
        {
            screen.add_code(a);
        }
    }
    screen.set_confirm_answer(std::env::var("FAKE_SCREEN_CONFIRM").as_deref() != Ok("deny"));
    let log = std::env::var_os("FAKE_SCREEN_LOG").map(PathBuf::from);
    let control = std::env::var_os("FAKE_SCREEN_CONTROL").map(PathBuf::from);
    tokio::spawn(async move {
        use std::io::Write;
        let (mut seen, mut logged) = (0, 0);
        loop {
            let received = sim.received();
            seen = seen.min(received.len());
            for r in &received[seen..] {
                if let Some(url) = r.packet.body.get("url").and_then(|u| u.as_str()) {
                    if url.starts_with("tetherscreen://") {
                        println!("tether screen link opened: {}", screen.accept_link(url));
                    }
                }
            }
            seen = received.len();
            if let Some(cmd) = control.as_ref().and_then(|c| {
                let t = std::fs::read_to_string(c).ok()?;
                let _ = std::fs::remove_file(c);
                Some(t)
            }) {
                match cmd.trim() {
                    "landscape" => screen.set_landscape(true),
                    "portrait" => screen.set_landscape(false),
                    "confirm-all allow" | "confirm-all deny" => {
                        let allow = cmd.trim() == "confirm-all allow";
                        screen.set_confirm_all(!allow);
                        screen.set_confirm_answer(allow);
                    }
                    _ => {}
                }
            }
            let input = screen.input();
            if let (Some(log), true) = (&log, input.len() > logged) {
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(log)
                {
                    for v in &input[logged..] {
                        let _ = writeln!(f, "{v}");
                    }
                }
                logged = input.len();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    Ok(())
}
