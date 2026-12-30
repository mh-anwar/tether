//! Protocol edge cases against the real daemon: pairing races, duplicate links, malformed input
//! and short payloads. Each test names the upstream behaviour it holds us to.
mod support;
use serde_json::json;
use std::time::Duration;
use support::{start_daemon, start_daemon_configured, Daemon, WAIT};
use tether_core::{
    plugins::{sms::REQUEST_CONVERSATIONS, BATTERY, PING},
    sim::{Result, Simulator},
    Packet,
};

fn battery(charge: i64) -> Packet {
    Packet::new(
        "kdeconnect.battery",
        json!({"currentCharge":charge,"isCharging":false,"thresholdEvent":0}),
    )
}

async fn battery_is(api: &Daemon, sim: &Simulator, charge: i64) -> Result<()> {
    api.until(
        "device_data",
        json!({"device":sim.identity().device_id}),
        |v| v["battery"]["charge"] == charge,
    )
    .await?;
    Ok(())
}

/// The simulator greets with battery 82 once paired; wait for it so it can't land after ours.
async fn greeted(api: &Daemon, sim: &Simulator) -> Result<()> {
    battery_is(api, sim, 82).await
}

/// A phone for link tests. Don't make these tests wait for cover art: all simulators
/// on the host compete for the same 26 payload ports. The daemon asks for conversations
/// exactly once per link, so its request also tells us which link it has installed.
async fn paired_link(api: &Daemon) -> Result<Simulator> {
    let sim = Simulator::with_capabilities(
        api.dir.join("phone"),
        vec![PING.into(), REQUEST_CONVERSATIONS.into()],
        vec![BATTERY.into()],
    )
    .await?;
    sim.connect(([127, 0, 0, 1], api.port).into()).await?;
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    api.device_call(&sim, "accept", json!({})).await?;
    sim.wait_for(REQUEST_CONVERSATIONS, json!({}), 0, WAIT)
        .await?;
    greeted(api, &sim).await?;
    Ok(sim)
}

/// A ping from the daemon reaches this simulator: its link is the live one.
async fn ping_reaches(api: &Daemon, sim: &Simulator) -> Result<()> {
    let mark = sim.received().len();
    api.device_call(sim, "ping", json!({})).await?;
    sim.wait_for("kdeconnect.ping", serde_json::Value::Null, mark, WAIT)
        .await?;
    Ok(())
}

async fn until_closed(sim: &Simulator) -> Result<()> {
    tokio::time::timeout(WAIT, async {
        while sim.connected() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    Ok(())
}

fn now_secs() -> i64 {
    tether_core::packet::now_millis() / 1000
}

/// Upstream `requestPairing` accepts when the phone already asked. A fresh request of ours left
/// the phone paired and us waiting until the timeout unpaired it again.
#[tokio::test]
async fn pair_while_phone_asked_accepts() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.sim().await?;
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    let mark = sim.received().len();
    api.device_call(&sim, "pair", json!({})).await?;
    api.pair_state(&sim, "paired").await?;
    let reply = sim
        .wait_for("kdeconnect.pair", json!({"pair":true}), mark, WAIT)
        .await?;
    assert!(
        reply.packet.body.get("timestamp").is_none(),
        "an accept carries no timestamp"
    );
    greeted(&api, &sim).await?;
    sim.send(battery(41)).await?;
    battery_is(&api, &sim, 41).await
}

/// kdeconnect-kde device.cpp `privateReceivedPacket`: a non-pair packet from an unpaired device
/// unpairs, which also cancels the phone's pending request on our side.
#[tokio::test]
async fn packet_from_unpaired_phone_cancels_its_request() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.sim().await?;
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    let mark = sim.received().len();
    sim.send(battery(12)).await?;
    sim.wait_for("kdeconnect.pair", json!({"pair":false}), mark, WAIT)
        .await?;
    api.pair_state(&sim, "unpaired").await?;
    assert!(api.device_call(&sim, "accept", json!({})).await.is_err());
    Ok(())
}

/// Idle candidates leave the device list, but opening the pairing prompt buys the full
/// request timeout, and a paired phone can stay connected indefinitely.
#[tokio::test]
async fn only_idle_unpaired_links_expire() -> Result<()> {
    let api = start_daemon_configured(
        false,
        &[
            ("TETHER_TEST_UNPAIRED_IDLE_MS", "500".as_ref()),
            ("TETHER_TEST_TICK_MS", "50".as_ref()),
            ("TETHER_TEST_PHONE_LETS_GO_MS", "50".as_ref()),
        ],
        json!({}),
    )
    .await?;
    let paired = paired_link(&api).await?;
    let pending = Simulator::new(api.dir.join("pending")).await?;
    let addr = ([127, 0, 0, 1], api.port).into();
    pending.connect(addr).await?;
    pending.pair().await?;
    api.pair_state(&pending, "requested_by_peer").await?;
    let idle = Simulator::new(api.dir.join("idle")).await?;
    idle.connect(addr).await?;
    api.pair_state(&idle, "unpaired").await?;
    until_closed(&idle).await?;
    let devices = api.call("devices", json!({})).await?;
    assert_eq!(devices.as_array().map(Vec::len), Some(2));
    ping_reaches(&api, &paired).await?;
    api.device_call(&pending, "reject", json!({})).await?;
    pending
        .wait_for("kdeconnect.pair", json!({"pair":false}), 0, WAIT)
        .await?;
    until_closed(&pending).await?;
    Ok(())
}

/// Requests outside the 30-minute window are refused, and so is a pair:true without a timestamp
/// (a late accept of a request that already timed out).
#[tokio::test]
async fn stale_or_missing_pair_timestamp_is_refused() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.sim().await?;
    for ts in [Some(now_secs() - 3600), Some(now_secs() + 3600), None] {
        let mark = sim.received().len();
        sim.pair_at(ts).await?;
        sim.wait_for("kdeconnect.pair", json!({"pair":false}), mark, WAIT)
            .await?;
        api.pair_state(&sim, "unpaired").await?;
    }
    // A request 20 minutes off is inside the window.
    sim.pair_at(Some(now_secs() - 1200)).await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    Ok(())
}

/// Both sides ask at once: each sees the other's request as the answer to its own.
#[tokio::test]
async fn both_sides_request_at_once() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.sim().await?;
    let (ours, theirs) = tokio::join!(api.device_call(&sim, "pair", json!({})), sim.pair());
    ours?;
    theirs?;
    api.pair_state(&sim, "paired").await?;
    Ok(())
}

/// The phone cancels while our request is pending, then asks again with the same id.
#[tokio::test]
async fn phone_cancels_mid_request_then_pairs() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.sim().await?;
    api.device_call(&sim, "pair", json!({})).await?;
    api.pair_state(&sim, "requested_by_us").await?;
    // Otherwise a late request can cross the cancellation and answer the next request.
    sim.wait_for("kdeconnect.pair", json!({"pair":true}), 0, WAIT)
        .await?;
    sim.unpair().await?;
    api.pair_state(&sim, "unpaired").await?;
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    let mark = sim.received().len();
    api.device_call(&sim, "accept", json!({})).await?;
    api.pair_state(&sim, "paired").await?;
    api.greeted_and_answered(&sim, mark).await?;
    // A paired phone asking again (it was reset) is a new request, not an accept.
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    Ok(())
}

/// kdeconnect-kde lanlinkprovider.cpp `addLink`: a second connection for a connected id with a
/// different certificate is closed; the live link stays.
#[tokio::test]
async fn second_link_with_another_certificate_is_refused() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.sim().await?;
    let imposter_dir = api.dir.join("imposter");
    std::fs::create_dir_all(&imposter_dir)?;
    std::fs::write(imposter_dir.join("device_id"), &sim.identity().device_id)?;
    let imposter = Simulator::new(&imposter_dir).await?;
    assert_eq!(imposter.identity().device_id, sim.identity().device_id);
    imposter.connect(([127, 0, 0, 1], api.port).into()).await?;
    until_closed(&imposter).await?;
    assert!(sim.connected());
    // The original link still works: pairing completes over it.
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    api.device_call(&sim, "accept", json!({})).await?;
    api.pair_state(&sim, "paired").await?;
    Ok(())
}

/// Same id and certificate on a new connection (the phone redialled): the new link replaces the
/// old one, which is closed, and only one stays live.
#[tokio::test]
async fn second_link_with_same_certificate_replaces_the_first() -> Result<()> {
    let api = start_daemon().await?;
    let first = api.paired().await?;
    let second = Simulator::new(api.dir.join("phone")).await?;
    second.connect(([127, 0, 0, 1], api.port).into()).await?;
    until_closed(&first).await?;
    assert!(second.connected());
    ping_reaches(&api, &second).await?;
    let devices = api.call("devices", json!({})).await?;
    assert_eq!(devices.as_array().map(Vec::len), Some(1));
    assert_eq!(devices[0]["connected"], true);
    Ok(())
}

/// After the service restarts (an update), the phone has to send its battery and signal again,
/// and there is no packet that asks for them. A phone still holding the old connection takes the
/// new one as its replacement and sends nothing (kdeconnect-android `LanLinkProvider.kt`
/// `addOrUpdateLink`, `LanLink.kt` `reset`). So the daemon waits before announcing after a start,
/// and closes the connection once when the battery doesn't come, so the phone starts over.
#[tokio::test]
async fn restart_gets_battery_and_signal_again() -> Result<()> {
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    let announce_to = udp.local_addr()?.to_string();
    // Keep PHONE_LETS_GO above the simulator's 300 ms replace window so the first restart still
    // lets the phone start fresh, while shortening the second restart's silent-link detection.
    let mut api = start_daemon_configured(
        false,
        &[
            ("TETHER_TEST_PHONE_LETS_GO_MS", "450".as_ref()),
            ("TETHER_TEST_FRESH_LINK_WAIT_MS", "400".as_ref()),
            ("TETHER_TEST_TICK_MS", "100".as_ref()),
        ],
        json!({"addresses": [announce_to]}),
    )
    .await?;
    let sim = api.paired().await?;
    greeted(&api, &sim).await?;
    sim.answer_announcements(udp);
    let device = json!({"device": sim.identity().device_id});
    let fresh = |v: &serde_json::Value| {
        v["battery"]["charge"] == 82 && v["signal"]["1"]["network_type"] == "5G"
    };

    // The phone sees the old connection end and lets go before the restarted daemon announces.
    api.restart().await?;
    api.until("device_data", device.clone(), fresh).await?;

    // This phone never noticed the old connection end, so it keeps its state to itself at first.
    sim.miss_next_close();
    api.restart().await?;
    api.until("devices", json!({}), |v| v[0]["connected"] == true)
        .await?;
    assert!(api.call("device_data", device.clone()).await?["battery"].is_null());
    tokio::time::timeout(Duration::from_secs(20), async {
        while !api
            .call("device_data", device.clone())
            .await
            .is_ok_and(|v| fresh(&v))
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    let log = std::fs::read_to_string(api.dir.join("daemon.log"))?;
    assert_eq!(log.matches("reconnecting so it sends").count(), 1, "{log}");
    Ok(())
}

/// Upstream dials on every UDP announcement, connected or not: a phone that announces after a
/// network change has already lost its end of the old link.
#[tokio::test]
async fn announcement_from_a_connected_phone_redials() -> Result<()> {
    let api = start_daemon().await?;
    let sim = paired_link(&api).await?;
    let mark = sim.received().len();
    sim.announce_again(([127, 0, 0, 1], api.port).into())
        .await?;
    // Both peers send their identity before reading the other's. The simulator finishing
    // TLS doesn't mean the daemon has installed the new socket yet. Wait for its request
    // on that socket before sending one ping, rather than retrying through the handover.
    sim.wait_for(REQUEST_CONVERSATIONS, json!({}), mark, WAIT)
        .await?;
    ping_reaches(&api, &sim).await
}

/// Garbage on a paired link is skipped line by line; the link stays and later packets arrive.
/// Packets split across writes and several in one write are both framed correctly.
#[tokio::test]
async fn malformed_and_split_packets_keep_the_link() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.paired().await?;
    greeted(&api, &sim).await?;
    for raw in [
        b"not json\n".to_vec(),
        b"[1,2,3]\n".to_vec(),
        b"\xff\xfe\xfd\n".to_vec(),
        b"{\"type\":5,\"body\":{}}\n".to_vec(),
        b"\n".to_vec(),
        br#"{"id":"17","type":"kdeconnect.unknown.thing","body":{"x":1}}"#.to_vec(),
        b"\n".to_vec(),
    ] {
        sim.send_raw(raw).await?;
    }
    let line = battery(21).to_line();
    let (a, b) = line.split_at(line.len() / 2);
    sim.send_raw(a.to_vec()).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    sim.send_raw(b.to_vec()).await?;
    battery_is(&api, &sim, 21).await?;
    let mut two = battery(22).to_line();
    two.extend_from_slice(&battery(23).to_line());
    sim.send_raw(two).await?;
    battery_is(&api, &sim, 23).await?;
    assert!(sim.connected());
    Ok(())
}

/// A line over the 16 MiB limit is skipped like kdeconnect-kde `LanDeviceLink::dataReceived`,
/// rather than dropping the link (the phone would resend the same reply on every reconnect).
#[tokio::test]
async fn oversized_line_is_skipped() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.paired().await?;
    greeted(&api, &sim).await?;
    let mut huge = vec![b'x'; 17 * 1024 * 1024];
    huge.push(b'\n');
    sim.send_raw(huge).await?;
    sim.send(battery(64)).await?;
    battery_is(&api, &sim, 64).await?;
    assert!(sim.connected());
    Ok(())
}

async fn wait_file(path: &std::path::Path, want: &[u8]) -> Result<()> {
    tokio::time::timeout(WAIT, async {
        loop {
            if std::fs::read(path).ok().as_deref() == Some(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    Ok(())
}

/// A payload that ends before `payloadSize` is a failed transfer and leaves no file behind; a
/// size of -1 (kdeconnect-android `FilesHelper` when the size is unknown) is read to the end.
#[tokio::test]
async fn short_and_unsized_payloads() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.paired().await?;
    let downloads = api.dir.join("downloads");
    sim.send_payload_sized(
        Packet::new("kdeconnect.share.request", json!({"filename":"short.bin"})),
        b"only part".to_vec(),
        1000,
    )
    .await?;
    sim.send_payload_sized(
        Packet::new("kdeconnect.share.request", json!({"filename":"stream.bin"})),
        b"unknown length".to_vec(),
        -1,
    )
    .await?;
    wait_file(&downloads.join("stream.bin"), b"unknown length").await?;
    tokio::time::timeout(WAIT, async {
        loop {
            let left: Vec<_> = std::fs::read_dir(&downloads)
                .map(|d| d.flatten().map(|e| e.file_name()).collect())
                .unwrap_or_default();
            if !left
                .iter()
                .any(|n| n.to_string_lossy().starts_with("short"))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    Ok(())
}

/// kdeconnect-kde sends an empty file as a share.request with a filename and no payload at all
/// (networkpacket.h `hasPayload` is `payloadSize != 0`); it still lands as an empty file.
#[tokio::test]
async fn empty_file_without_a_payload_is_saved() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.paired().await?;
    let downloads = api.dir.join("downloads");
    sim.send(Packet::new(
        "kdeconnect.share.request",
        json!({"filename":"empty.txt"}),
    ))
    .await?;
    wait_file(&downloads.join("empty.txt"), b"").await?;
    tokio::time::timeout(WAIT, async {
        while downloads.join("empty.txt.part").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    Ok(())
}

/// kdeconnect-kde connects to a payload port whenever a packet carries transfer info, then waits for
/// bytes that an empty file never has; every file queued behind it is lost. Upstream sends none.
#[tokio::test]
async fn empty_file_is_sent_without_a_payload_connection() -> Result<()> {
    let api = start_daemon().await?;
    let sim = api.paired().await?;
    let source = api.dir.join("nothing.txt");
    std::fs::write(&source, b"")?;
    let mark = sim.received().len();
    api.device_call(&sim, "share_file", json!({"path":source}))
        .await?;
    let got = sim
        .wait_for(
            "kdeconnect.share.request",
            json!({"filename":"nothing.txt"}),
            mark,
            WAIT,
        )
        .await?;
    assert_eq!(got.packet.payload_size, Some(0));
    assert!(
        got.packet.payload_transfer_info.is_none(),
        "an empty file must not offer a payload port"
    );
    Ok(())
}

/// Our own announcement (looped back by the network) never creates a device.
#[tokio::test]
async fn own_announcement_is_ignored() -> Result<()> {
    let api = start_daemon().await?;
    let me = api.call("identity", json!({})).await?;
    let mut body = me.clone();
    body["tcpPort"] = json!(api.port);
    let line = Packet::new("kdeconnect.identity", body).to_line();
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    for _ in 0..3 {
        udp.send_to(&line, ("127.0.0.1", api.port)).await?;
    }
    tokio::time::sleep(Duration::from_millis(250)).await;
    let devices = api.call("devices", json!({})).await?;
    assert_eq!(devices.as_array().map(Vec::len), Some(0), "{devices}");
    Ok(())
}

/// Protocol 7 peers are refused after TLS (kdeconnect-kde ignores `protocolVersion < 8`).
#[tokio::test]
async fn protocol_seven_is_refused() -> Result<()> {
    let api = start_daemon().await?;
    let id = tether_core::identity::new_device_id();
    let cert = tether_core::cert::LocalCert::generate(&id)?;
    let tls = tether_core::tls::TlsContext::new(&cert)?;
    let old = tether_core::Identity {
        device_id: id,
        device_name: "Old phone".into(),
        device_type: "phone".into(),
        protocol_version: 7,
        incoming_capabilities: vec![],
        outgoing_capabilities: vec![],
        tcp_port: None,
    };
    let _ = tether_core::link::connect(([127, 0, 0, 1], api.port).into(), &old, &tls).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let devices = api.call("devices", json!({})).await?;
    assert_eq!(devices.as_array().map(Vec::len), Some(0), "{devices}");
    Ok(())
}

/// kdeconnect-kde `Device::sendPacket`: a type the phone doesn't list as incoming is refused at
/// once with a reason, instead of vanishing on the phone (or waiting out a timeout).
#[tokio::test]
async fn packets_the_phone_does_not_take_are_refused() -> Result<()> {
    use tether_core::plugins;
    let api = start_daemon().await?;
    let incoming: Vec<String> = plugins::outgoing_capabilities()
        .into_iter()
        .filter(|c| c != "kdeconnect.findmyphone.request")
        .collect();
    let sim = Simulator::with_capabilities(
        api.dir.join("phone"),
        incoming,
        plugins::incoming_capabilities(),
    )
    .await?;
    sim.connect(([127, 0, 0, 1], api.port).into()).await?;
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    api.device_call(&sim, "accept", json!({})).await?;
    api.pair_state(&sim, "paired").await?;
    let mark = sim.received().len();
    let err = api.device_call(&sim, "ring", json!({})).await;
    assert!(
        err.as_ref()
            .is_err_and(|e| e.to_string().contains("doesn't support")),
        "{err:?}"
    );
    ping_reaches(&api, &sim).await?;
    assert!(sim
        .received()
        .iter()
        .skip(mark)
        .all(|r| r.packet.kind != "kdeconnect.findmyphone.request"));
    Ok(())
}
