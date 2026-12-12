//! Desktop MPRIS players exported to the phone. Wire fields follow
//! kdeconnect-kde/plugins/mpriscontrol/mpriscontrolplugin.cpp and Android plugins/mpris/MprisPlugin.kt.
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use tether_core::{
    plugins::{mpris, telephony::CallState, Update},
    Event, Packet, PairState, Service,
};
use zbus::{Connection, OwnedVariant, Proxy};
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
type Props = HashMap<String, OwnedVariant>;
fn text(p: &Props, k: &str) -> String {
    p.get(k)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .into()
}
fn boolean(p: &Props, k: &str) -> bool {
    p.get(k)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}
/// Players disagree on integer types (`mpris:length` is `x` in the spec, but some send `t`, `i`,
/// `u` or even a double), so take any number.
fn number(p: &Props, k: &str) -> Option<i64> {
    let v = p.get(k)?;
    i64::try_from(v)
        .ok()
        .or_else(|| {
            u64::try_from(v)
                .ok()
                .map(|n| i64::try_from(n).unwrap_or(i64::MAX))
        })
        .or_else(|| i32::try_from(v).ok().map(i64::from))
        .or_else(|| u32::try_from(v).ok().map(i64::from))
        .or_else(|| {
            f64::try_from(v)
                .ok()
                .filter(|f| f.is_finite())
                .map(|f| f as i64)
        })
}

fn integer(p: &Props, k: &str) -> i64 {
    number(p, k).unwrap_or(0)
}
async fn proxy<'a>(c: &'a Connection, bus: &'a str) -> zbus::Result<Proxy<'a>> {
    Proxy::new(c, bus, PATH, PLAYER).await
}
async fn properties(c: &Connection, bus: &str) -> zbus::Result<Props> {
    Proxy::new(c, bus, PATH, "org.freedesktop.DBus.Properties")
        .await?
        .call("GetAll", &(PLAYER,))
        .await
}
fn packet(name: &str, p: &Props) -> Packet {
    let meta: Props = p
        .get("Metadata")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Props::try_from(v).ok())
        .unwrap_or_default();
    // The spec says a list; some players send one string.
    let artists = meta
        .get("xesam:artist")
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<String>::try_from(v).ok())
        .map(|a| a.join(", "))
        .unwrap_or_else(|| text(&meta, "xesam:artist"));
    // -1 = unknown, as kdeconnect-kde mpriscontrolplugin.cpp sends; Android only offers seeking
    // when length >= 0 (MprisPlugin.kt `isSeekAllowed`).
    let length = number(&meta, "mpris:length").map_or(-1, |l| l / 1000);
    let volume = p
        .get("Volume")
        .and_then(|v| f64::try_from(v).ok())
        .unwrap_or(1.0);
    let mut body = json!({"player": name, "title": text(&meta,"xesam:title"), "artist": artists,
        "album": text(&meta,"xesam:album"), "albumArtUrl": text(&meta,"mpris:artUrl"), "length": length,
        "pos": integer(p,"Position") / 1000, "isPlaying": text(p,"PlaybackStatus") == "Playing", "volume": (volume * 100.0).round() as i64,
        "loopStatus": text(p,"LoopStatus"), "shuffle": boolean(p,"Shuffle")});
    for (wire, prop) in [
        ("canPause", "CanPause"),
        ("canPlay", "CanPlay"),
        ("canGoNext", "CanGoNext"),
        ("canGoPrevious", "CanGoPrevious"),
        ("canSeek", "CanSeek"),
    ] {
        body[wire] = json!(boolean(p, prop));
    }
    Packet::new(mpris::MPRIS, body)
}
/// Whether a call in `state` should silence desktop players under the `pause_media` setting:
/// "ringing" acts as soon as the phone rings, "talking" waits for the call to be answered.
fn pause_on(mode: &str, state: &CallState) -> bool {
    match state {
        CallState::Ringing => mode == "ringing",
        CallState::Talking => mode != "off",
        _ => false,
    }
}
fn list(players: &BTreeMap<String, (String, Value)>) -> Packet {
    Packet::new(
        mpris::MPRIS,
        json!({"playerList": players.keys().collect::<Vec<_>>(), "supportAlbumArtPayload": true}),
    )
}
fn broadcast(s: &Service, p: Packet) {
    for d in s.devices() {
        if d.connected && d.pair == PairState::Paired {
            let _ = s.send(&d.id, p.clone());
        }
    }
}
async fn scan(c: &Connection) -> BTreeMap<String, (String, Value)> {
    let mut players = BTreeMap::new();
    let Ok(dbus) = zbus::fdo::DBusProxy::new(c).await else {
        return players;
    };
    let own = crate::mprisd::bus_name();
    for bus in dbus.list_names().await.unwrap_or_default() {
        let bus = bus.as_str();
        if !bus.starts_with("org.mpris.MediaPlayer2.")
            || bus == "org.mpris.MediaPlayer2.tether"
            || bus == own
            || bus.starts_with("org.mpris.MediaPlayer2.kdeconnect")
        {
            continue;
        }
        if let Ok(p) = properties(c, bus).await {
            let identity = match Proxy::new(c, bus, PATH, "org.mpris.MediaPlayer2").await {
                Ok(p) => p
                    .get_property::<String>("Identity")
                    .await
                    .unwrap_or_default(),
                Err(_) => String::new(),
            };
            let mut name = if identity.is_empty() {
                bus.to_string()
            } else {
                identity
            };
            if players.contains_key(&name) {
                name = format!("{name} ({bus})");
            }
            players.insert(
                name.clone(),
                (bus.into(), Value::Object(packet(&name, &p).body)),
            );
        }
    }
    players
}
async fn request(
    c: &Connection,
    s: &Service,
    id: &str,
    p: &Packet,
    players: &BTreeMap<String, (String, Value)>,
) -> anyhow::Result<()> {
    if p.bool("requestPlayerList") == Some(true) {
        s.send(id, list(players))?;
    }
    let Some((bus, _)) = p.str("player").and_then(|n| players.get(n)) else {
        // Unknown or vanished player: the list tells the phone what is there now (once).
        if p.bool("requestPlayerList") != Some(true) {
            s.send(id, list(players))?;
        }
        return Ok(());
    };
    let player = proxy(c, bus).await?;
    if let Some(url) = p.str("albumArtUrl") {
        let current = packet(
            p.str("player").unwrap_or_default(),
            &properties(c, bus).await?,
        );
        if current.str("albumArtUrl") == Some(url) {
            if let Ok(url) = url::Url::parse(url) {
                if let Ok(path) = url.to_file_path() {
                    let reply = Packet::new(
                        mpris::MPRIS,
                        json!({"player": p.str("player"), "albumArtUrl": p.str("albumArtUrl"), "transferringAlbumArt": true}),
                    );
                    let svc = s.clone();
                    let id = id.to_string();
                    tokio::spawn(async move {
                        let _ = svc.send_payload(&id, reply, &path).await;
                    });
                }
            }
        }
        return Ok(());
    }
    if let Some(action) = p
        .str("action")
        .filter(|a| ["Play", "Pause", "PlayPause", "Next", "Previous", "Stop"].contains(a))
    {
        player.call::<_, _, ()>(action, &()).await?;
    }
    if let Some(v) = p.i64("setVolume") {
        player
            .set_property("Volume", (v.clamp(0, 100) as f64) / 100.0)
            .await?;
    }
    if let Some(v) = p
        .str("setLoopStatus")
        .filter(|v| ["None", "Track", "Playlist"].contains(v))
    {
        player.set_property("LoopStatus", v).await?;
    }
    if let Some(v) = p.bool("setShuffle") {
        player.set_property("Shuffle", v).await?;
    }
    if let Some(v) = p.i64("Seek") {
        player.call::<_, _, ()>("Seek", &(v,)).await?;
    }
    if let Some(v) = p.i64("SetPosition") {
        let pos = player.get_property::<i64>("Position").await?;
        player
            .call::<_, _, ()>(
                "Seek",
                &(v.max(0).saturating_mul(1000).saturating_sub(pos),),
            )
            .await?;
    }
    if p.bool("requestNowPlaying") == Some(true) || p.bool("requestVolume") == Some(true) {
        s.send(
            id,
            packet(
                p.str("player").unwrap_or_default(),
                &properties(c, bus).await?,
            ),
        )?;
    }
    Ok(())
}
pub async fn run(s: Service) {
    let builder = zbus::conn::Builder::session();
    let Ok(c) = builder
        .method_timeout(std::time::Duration::from_secs(2))
        .build()
        .await
    else {
        return;
    };
    // Player arrival, properties and Seeked (Position deliberately emits no property change).
    // Only MPRIS signals: every other signal on the bus used to rescan all players.
    let Some((owners, props)) = signal_rules() else {
        return;
    };
    let size = std::num::NonZeroUsize::new(128);
    let (Ok(owners), Ok(props)) = (
        zbus::MessageStream::for_match_rule(owners, &c, size).await,
        zbus::MessageStream::for_match_rule(props, &c, size).await,
    ) else {
        return;
    };
    let mut signals = futures_util::stream::select(owners, props);
    let mut events = s.subscribe();
    let mut previous = BTreeMap::new();
    let mut paused: HashMap<String, Option<f64>> = HashMap::new();
    let mut calls = HashSet::new();
    let mut rescan = true;
    loop {
        // Only after a player signal: phone events (each touchpad move, battery, notification)
        // used to rescan every player too.
        if std::mem::take(&mut rescan) {
            let players =
                match tokio::time::timeout(std::time::Duration::from_secs(4), scan(&c)).await {
                    Ok(p) => p,
                    Err(_) => previous.clone(),
                };
            if players.keys().collect::<Vec<_>>() != previous.keys().collect::<Vec<_>>() {
                broadcast(&s, list(&players));
            }
            for (name, (_, body)) in &players {
                if previous.get(name).map(|(_, v)| v) != Some(body) {
                    broadcast(&s, Packet::new(mpris::MPRIS, body.clone()));
                }
            }
            previous = players;
        }
        tokio::select! {
            msg = signals.next() => {
                // An error means the bus connection is gone; zbus ends the stream with it.
                let Some(Ok(msg)) = msg else { return };
                let h = msg.header();
                rescan = matches!(h.member().map(|m|m.as_str()),Some("NameOwnerChanged"|"PropertiesChanged"|"Seeked"));
            }
            ev = events.recv() => {
                match ev {
                    Ok(Event::Update { device_id, update: Update::DesktopRequest { packet } }) if packet.kind == mpris::REQUEST => {
                        if let Err(e) = tokio::time::timeout(std::time::Duration::from_secs(5),request(&c,&s,&device_id,&packet,&previous)).await { tracing::debug!("desktop media timed out: {e}"); }
                    }
                    Ok(Event::Device(d)) => { if d.connected && d.pair == PairState::Paired { let _ = s.send(&d.id,list(&previous)); } else { calls.remove(&d.id); } }
                    Ok(Event::Update { device_id, update: Update::Call(call) }) => {
                        let cfg = crate::config::Config::load().unwrap_or_default();
                        if pause_on(&cfg.pause_media, &call.state) {
                            calls.insert(device_id);
                            for (bus,body) in previous.values() {
                                if paused.contains_key(bus) || body.get("isPlaying") != Some(&json!(true)) { continue; }
                                let Ok(p) = proxy(&c,bus).await else { continue };
                                if cfg.mute_media { let v = p.get_property::<f64>("Volume").await.unwrap_or(1.0); if p.set_property("Volume",0.0f64).await.is_ok() { paused.insert(bus.clone(),Some(v)); } }
                                else if p.call::<_,_,()>(if body.get("canPause") == Some(&json!(true)) { "Pause" } else { "Stop" },&()).await.is_ok() { paused.insert(bus.clone(),None); }
                            }
                        }
                    }
                    Ok(Event::Update { device_id, update: Update::CallEnded }) => { calls.remove(&device_id); }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    _ => {}
                }
                if calls.is_empty() { for (bus,volume) in paused.drain() { if let Ok(p) = proxy(&c,&bus).await { if let Some(v) = volume { let _ = p.set_property("Volume",v).await; } else { let _ = p.call::<_,_,()>("Play",&()).await; } } } }
            }
        }
    }
}
/// Players appearing or leaving, and changes on the MPRIS object of any player.
fn signal_rules() -> Option<(zbus::MatchRule<'static>, zbus::MatchRule<'static>)> {
    let owners = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .arg0ns("org.mpris.MediaPlayer2")
        .build()
        .ok()?;
    let props = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .path("/org/mpris/MediaPlayer2")
        .build()
        .ok()?;
    Some((owners, props))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_player_signals_are_watched() {
        let (owners, props) = signal_rules().expect("valid match rules");
        assert_eq!(
            owners.to_string(),
            "type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0namespace='org.mpris.MediaPlayer2'"
        );
        assert_eq!(
            props.to_string(),
            "type='signal',path='/org/mpris/MediaPlayer2'"
        );
    }
    #[test]
    fn wire_units_and_capabilities() {
        let p = HashMap::from([
            ("Position".into(), OwnedVariant::from(1234000i64)),
            ("Volume".into(), OwnedVariant::from(0.42f64)),
            ("CanSeek".into(), OwnedVariant::from(true)),
        ]);
        let packet = packet("Test", &p);
        assert_eq!(packet.i64("pos"), Some(1234));
        assert_eq!(packet.i64("length"), Some(-1), "unknown length");
        assert_eq!(packet.i64("volume"), Some(42));
        assert_eq!(packet.bool("canSeek"), Some(true));
        assert_eq!(
            list(&BTreeMap::new()).bool("supportAlbumArtPayload"),
            Some(true)
        );
    }
    #[test]
    fn metadata_and_loop_fields() {
        let p = HashMap::from([
            (
                "PlaybackStatus".into(),
                OwnedVariant::try_from(zbus::Variant::from("Playing")).unwrap(),
            ),
            (
                "LoopStatus".into(),
                OwnedVariant::try_from(zbus::Variant::from("Track")).unwrap(),
            ),
            ("Shuffle".into(), OwnedVariant::from(true)),
        ]);
        let packet = packet("Test", &p);
        assert_eq!(packet.bool("isPlaying"), Some(true));
        assert_eq!(packet.str("loopStatus"), Some("Track"));
        assert_eq!(packet.bool("shuffle"), Some(true));
        assert_eq!(packet.str("player"), Some("Test"));
    }
    #[test]
    fn odd_metadata_types_still_read() {
        let meta: Props = HashMap::from([
            ("mpris:length".into(), OwnedVariant::from(200_000_000u64)),
            (
                "xesam:artist".into(),
                OwnedVariant::try_from(zbus::Variant::from("Solo")).unwrap(),
            ),
        ]);
        let p = HashMap::from([(
            "Metadata".into(),
            OwnedVariant::try_from(zbus::Variant::from(meta)).unwrap(),
        )]);
        let packet = packet("Test", &p);
        assert_eq!(packet.i64("length"), Some(200_000));
        assert_eq!(packet.str("artist"), Some("Solo"));
    }
    #[test]
    fn call_states_pause_by_setting() {
        assert!(pause_on("ringing", &CallState::Ringing));
        assert!(pause_on("ringing", &CallState::Talking));
        assert!(!pause_on("talking", &CallState::Ringing));
        assert!(pause_on("talking", &CallState::Talking));
        assert!(!pause_on("off", &CallState::Ringing));
        assert!(!pause_on("off", &CallState::Talking));
    }
}
