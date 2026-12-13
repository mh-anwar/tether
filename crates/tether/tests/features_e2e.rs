//! Settings > Features against the real daemon: a feature turned off is left out of the identity the
//! phone gets (so the phone doesn't load its plugin, docs/protocol.md section 6), nothing of it is
//! sent, and what a phone sends for it anyway is dropped.
mod support;
use serde_json::{json, Value};
use support::{start_daemon_configured, Daemon, WAIT};
use tether_core::{
    sim::{Result, Simulator},
    Packet,
};

fn kinds_sent(sim: &Simulator) -> Vec<String> {
    sim.received().into_iter().map(|r| r.packet.kind).collect()
}

fn our_identity(sim: &Simulator) -> Result<Packet> {
    sim.received()
        .into_iter()
        .map(|r| r.packet)
        .find(|p| p.kind == "kdeconnect.identity")
        .ok_or_else(|| "no identity from the daemon".into())
}

fn listed(identity: &Packet, list: &str, kind: &str) -> bool {
    identity.body[list]
        .as_array()
        .is_some_and(|a| a.iter().any(|k| k == kind))
}

async fn battery_is(api: &Daemon, sim: &Simulator, charge: i64) -> Result<()> {
    api.until(
        "device_data",
        json!({"device": sim.identity().device_id}),
        |v| v["battery"]["charge"] == charge,
    )
    .await?;
    Ok(())
}

fn battery(charge: i64) -> Packet {
    Packet::new(
        "kdeconnect.battery",
        json!({"currentCharge": charge, "isCharging": false, "thresholdEvent": 0}),
    )
}

#[tokio::test]
async fn features_turned_off_are_neither_advertised_sent_nor_kept() -> Result<()> {
    let api = start_daemon_configured(
        false,
        &[],
        json!({"features": {"messages": false, "notifications": false, "calls": false, "files": false}}),
    )
    .await?;
    let sim = api.paired().await?;

    let me = our_identity(&sim)?;
    for kind in [
        "kdeconnect.sms.messages",
        "kdeconnect.notification",
        "kdeconnect.telephony",
        "kdeconnect.sftp",
        "kdeconnect.photo",
    ] {
        assert!(
            !listed(&me, "incomingCapabilities", kind),
            "{kind} advertised"
        );
    }
    for kind in [
        "kdeconnect.sms.request_conversations",
        "kdeconnect.notification.request",
        "kdeconnect.telephony.request_mute",
        "kdeconnect.sftp.request",
    ] {
        assert!(
            !listed(&me, "outgoingCapabilities", kind),
            "{kind} advertised"
        );
    }
    // What stays on is still there, and sending this computer's notifications keeps its own types.
    assert!(listed(&me, "incomingCapabilities", "kdeconnect.mpris"));
    assert!(listed(
        &me,
        "incomingCapabilities",
        "kdeconnect.contacts.response_vcards"
    ));
    assert!(listed(
        &me,
        "outgoingCapabilities",
        "kdeconnect.notification"
    ));

    // The phone sends them anyway (an app that ignores capabilities): nothing is kept.
    sim.send(Packet::new(
        "kdeconnect.sms.messages",
        json!({"messages": [{"_id": 1, "thread_id": 9, "body": "hello", "date": 1, "type": 1,
            "read": 0, "addresses": [{"address": "+15550100"}]}]}),
    ))
    .await?;
    sim.send(Packet::new(
        "kdeconnect.notification",
        json!({"id": "n1", "appName": "Chat", "title": "Hi", "text": "there", "isClearable": true}),
    ))
    .await?;
    // Packets on one link arrive in order, so once this one is in, the two above were handled.
    sim.send(battery(41)).await?;
    battery_is(&api, &sim, 41).await?;
    let device = json!({"device": sim.identity().device_id});
    assert_eq!(api.call("threads", device.clone()).await?, json!([]));
    let data = api.call("device_data", device.clone()).await?;
    assert!(
        data["notifications"]
            .as_object()
            .is_none_or(|m| m.is_empty()),
        "{data}"
    );

    // Asking for them is refused with a sentence the window can show, and nothing goes out.
    let mark = sim.received().len();
    for (method, params) in [
        ("request_threads", json!({})),
        (
            "sms_send",
            json!({"addresses": ["+15550100"], "body": "hi"}),
        ),
        (
            "notification_reply",
            json!({"reply_id": "r", "message": "ok"}),
        ),
        ("call_dial", json!({"number": "123"})),
        ("photos_list", json!({})),
        // A link preview fetches the page: nothing goes out for a turned-off Messages.
        ("link_preview", json!({"url": "https://example.org/"})),
        // Clipboard sync is off in the test config.
        ("clipboard", json!({"content": "copied"})),
    ] {
        let err = api
            .device_call(&sim, method, params)
            .await
            .err()
            .ok_or_else(|| format!("{method} went through"))?;
        assert!(err.to_string().contains("turned off"), "{method}: {err}");
    }
    assert_eq!(api.call("scheduled_list", json!({})).await?, json!([]));
    api.device_call(&sim, "ping", json!({})).await?;
    sim.wait_for("kdeconnect.ping", Value::Null, mark, WAIT)
        .await?;
    let sent = kinds_sent(&sim);
    for kind in &sent {
        assert!(
            !kind.starts_with("kdeconnect.sms")
                && !kind.starts_with("kdeconnect.notification.")
                && !kind.starts_with("kdeconnect.telephony")
                && !kind.starts_with("kdeconnect.sftp")
                && !kind.starts_with("kdeconnect.clipboard"),
            "sent {kind}: {sent:?}"
        );
    }

    // The window learns what is off with the identity.
    let features = api.call("identity", json!({})).await?["features"].clone();
    assert_eq!(features["messages"], false);
    assert_eq!(features["media"], true);
    assert_eq!(
        features["clipboard"], false,
        "clipboard_sync is off in tests"
    );
    Ok(())
}

#[tokio::test]
async fn two_factor_codes_have_their_own_switch_and_pair_with_phone_apps_off() -> Result<()> {
    // Codes off: the Codes page, `tether code` and the window's copy are refused.
    let api = start_daemon_configured(false, &[], json!({"features": {"codes": false}})).await?;
    for (method, params) in [
        ("codes_status", json!({})),
        ("code_get", json!({"account": "x", "from": "window"})),
        ("code_copy", json!({"account": "x", "from": "cli"})),
        (
            "codes_import",
            json!({"text": "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP"}),
        ),
    ] {
        let err = api
            .call(method, params)
            .await
            .err()
            .ok_or_else(|| format!("{method} went through"))?;
        assert!(
            err.to_string().contains("Two-factor codes is turned off"),
            "{method}: {err}"
        );
    }
    let features = api.call("identity", json!({})).await?["features"].clone();
    assert_eq!(features["codes"], false);
    assert_eq!(features["apps"], true);
    drop(api);

    // Phone apps off, codes on: the Codes page can still pair the phone app.
    let api = start_daemon_configured(false, &[], json!({"features": {"apps": false}})).await?;
    let sim = api.paired().await?;
    let mark = sim.received().len();
    api.call("screen_pair", json!({"device": sim.identity().device_id}))
        .await?;
    sim.wait_for("kdeconnect.share.request", json!({}), mark, WAIT)
        .await?;
    assert!(api.call("apps_status", json!({})).await.is_err());
    Ok(())
}

#[tokio::test]
async fn media_turned_off_sends_no_player_requests() -> Result<()> {
    let api = start_daemon_configured(false, &[], json!({"features": {"media": false}})).await?;
    let sim = api.sim().await?;
    sim.pair().await?;
    api.pair_state(&sim, "requested_by_peer").await?;
    api.device_call(&sim, "accept", json!({})).await?;
    api.pair_state(&sim, "paired").await?;
    // The simulator greets with its player list right after; the battery is part of the same
    // greeting, and a battery of our own after it means the greeting is all in.
    battery_is(&api, &sim, 82).await?;
    sim.send(battery(40)).await?;
    battery_is(&api, &sim, 40).await?;
    let data = api
        .call("device_data", json!({"device": sim.identity().device_id}))
        .await?;
    assert!(
        data["media"].as_object().is_none_or(|m| m.is_empty()),
        "{data}"
    );
    let mark = sim.received().len();
    api.device_call(&sim, "ping", json!({})).await?;
    sim.wait_for("kdeconnect.ping", Value::Null, mark, WAIT)
        .await?;
    let sent = kinds_sent(&sim);
    assert!(
        !sent.iter().any(|k| k.starts_with("kdeconnect.mpris")),
        "{sent:?}"
    );
    // Texts stay on: the usual greeting asked for them.
    assert!(
        sent.iter()
            .any(|k| k == "kdeconnect.sms.request_conversations"),
        "{sent:?}"
    );
    Ok(())
}

/// "Quit Tether": the service ends with success (so a login service's Restart=on-failure leaves it
/// stopped), takes its socket with it, and tells open windows to close first.
#[tokio::test]
async fn quit_stops_the_service_cleanly() -> Result<()> {
    let mut api = start_daemon_configured(false, &[], json!({})).await?;
    // A window: a connection that stays open and hears events.
    let window = tokio::net::UnixStream::connect(api.dir.join("run/tether/tether.sock")).await?;
    let (rd, mut wr) = window.into_split();
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    wr.write_all(b"{\"id\":1,\"method\":\"identity\",\"params\":{}}\n")
        .await?;
    let mut lines = tokio::io::BufReader::new(rd).lines();
    // Its first answer means the service is serving it, events included, as a real window waits.
    tokio::time::timeout(WAIT, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if serde_json::from_str::<Value>(&line).is_ok_and(|v| v["id"] == 1) {
                break;
            }
        }
    })
    .await?;
    api.call("quit", json!({})).await?;
    let told = tokio::time::timeout(WAIT, async {
        while let Ok(Some(line)) = lines.next_line().await {
            if serde_json::from_str::<Value>(&line).is_ok_and(|v| v["event"] == "quit") {
                return true;
            }
        }
        false
    })
    .await?;
    assert!(told, "open windows weren't told to close");
    let status = api.exited(WAIT).await.ok_or("still running after quit")?;
    assert!(status.success(), "{status}");
    assert!(!api.dir.join("run/tether/tether.sock").exists());
    Ok(())
}
