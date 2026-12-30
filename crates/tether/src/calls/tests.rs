use super::*;
use crate::bus::testing::Bus;
use zbus::{interface, OwnedVariant, Variant};

fn phone(name: &str, address: &str, connected: bool) -> BtDevice {
    BtDevice {
        address: address.into(),
        name: name.into(),
        paired: true,
        connected,
        hfp: true,
    }
}

fn gateway(address: &str, calls: Vec<RawCall>) -> Gateway {
    Gateway {
        path: OwnedObjectPath::try_from(format!("{ROOT}/ag1")).unwrap(),
        address: address.into(),
        transport: "idle".into(),
        calls,
    }
}

fn raw(path: &str, number: &str, state: &str) -> RawCall {
    RawCall {
        path: path.into(),
        number: number.into(),
        name: String::new(),
        state: state.into(),
    }
}

#[test]
fn blockers_in_order() {
    let names = vec!["Galaxy S23".to_string()];
    let none = Bluetooth::Devices(vec![]);
    assert_eq!(summarize(None, &none, &names).0, Some("service"));
    assert_eq!(
        summarize(Some(&[]), &Bluetooth::Missing, &names).0,
        Some("bluetooth")
    );
    assert_eq!(
        summarize(Some(&[]), &Bluetooth::Off, &names).0,
        Some("adapter_off")
    );
    assert_eq!(summarize(Some(&[]), &none, &names).0, Some("pair"));
    // A headset is paired but isn't a phone: still nothing to call with.
    let headset = Bluetooth::Devices(vec![BtDevice {
        hfp: false,
        ..phone("Buds", "11:11", true)
    }]);
    assert_eq!(summarize(Some(&[]), &headset, &names).0, Some("pair"));
    let paired = Bluetooth::Devices(vec![phone("Galaxy S23", "AA:BB", false)]);
    let (b, name, gw) = summarize(Some(&[]), &paired, &names);
    assert_eq!(
        (b, name.as_deref(), gw),
        (Some("connect"), Some("Galaxy S23"), None)
    );
}

#[test]
fn gateway_wins_and_matches_the_phone() {
    let names = vec!["galaxy s23".to_string()];
    let bt = Bluetooth::Devices(vec![
        phone("Pixel", "11:22", true),
        phone("Galaxy  S23", "AA:BB", true),
    ]);
    let gws = [
        gateway("11:22", vec![]),
        Gateway {
            path: OwnedObjectPath::try_from(format!("{ROOT}/ag2")).unwrap(),
            ..gateway("aa:bb", vec![])
        },
    ];
    let (b, name, gw) = summarize(Some(&gws), &bt, &names);
    assert_eq!(b, None);
    assert_eq!(name.as_deref(), Some("Galaxy  S23"));
    assert_eq!(gw.unwrap().address, "aa:bb");
    // BlueZ unreadable: the gateway still works, just without a name.
    let (b, name, gw) = summarize(Some(&gws[..1]), &Bluetooth::Missing, &names);
    assert_eq!(
        (b, name, gw.map(|g| g.address.as_str())),
        (None, None, Some("11:22"))
    );
}

#[test]
fn tracker_keeps_direction_and_answer_time() {
    let mut t = Tracker::default();
    let lookup = |n: &str| (n == "+15550001").then(|| "Alice".to_string());
    let calls = t.calls(&[raw("/c1", "+15550001", "incoming")], &lookup, 10);
    assert_eq!(
        (calls[0].incoming, calls[0].since, calls[0].name.as_deref()),
        (true, None, Some("Alice"))
    );
    let calls = t.calls(&[raw("/c1", "+15550001", "active")], &lookup, 20);
    assert_eq!((calls[0].incoming, calls[0].since), (true, Some(20)));
    // Held and resumed keeps the first answer time.
    t.calls(&[raw("/c1", "+15550001", "held")], &lookup, 30);
    let calls = t.calls(&[raw("/c1", "+15550001", "active")], &lookup, 40);
    assert_eq!(calls[0].since, Some(20));
    // Disconnected calls disappear, and a new call on the same path starts fresh.
    assert!(t
        .calls(&[raw("/c1", "+15550001", "disconnected")], &lookup, 50)
        .is_empty());
    let calls = t.calls(&[raw("/c1", "123", "dialing")], &lookup, 60);
    assert_eq!(
        (calls[0].incoming, calls[0].since, calls[0].name.clone()),
        (false, None, None)
    );
}

#[test]
fn numbers() {
    assert_eq!(clean_number(" (555) 010-9999 ").unwrap(), "5550109999");
    assert_eq!(clean_number("+44 20 7946 0958").unwrap(), "+442079460958");
    assert_eq!(clean_number("*#06#").unwrap(), "*#06#");
    assert!(clean_number("").is_err());
    assert!(clean_number("+").is_err());
    assert!(clean_number("555;ATH").is_err());
    assert!(clean_number("1+2").is_err());
    assert!(clean_number(&"1".repeat(80)).is_ok());
    assert!(clean_number(&"1".repeat(81)).is_err());
}

#[test]
fn keypad_tones() {
    assert_eq!(clean_tones("1 2 3").unwrap(), "123");
    assert_eq!(clean_tones("*#abcd").unwrap(), "*#ABCD");
    assert!(clean_tones("").is_err());
    assert!(clean_tones("1;ATH").is_err());
    assert!(clean_tones("E").is_err());
    assert!(clean_tones(&"1".repeat(33)).is_err());
}

#[test]
fn calls_from_every_phone_go_to_their_own_gateway() {
    let a = gateway(
        "11:22",
        vec![raw(&format!("{ROOT}/ag1/call1"), "1", "active")],
    );
    let b = Gateway {
        path: OwnedObjectPath::try_from(format!("{ROOT}/ag2")).unwrap(),
        ..gateway(
            "33:44",
            vec![raw(&format!("{ROOT}/ag2/call1"), "2", "incoming")],
        )
    };
    let gws = [a, b];
    // The chosen phone's calls come first, a second phone's still show.
    let numbers: Vec<_> = all_calls(&gws, Some(&gws[1]))
        .into_iter()
        .map(|c| c.number)
        .collect();
    assert_eq!(numbers, ["2", "1"]);
    assert_eq!(all_calls(&gws, None).len(), 2);
    assert_eq!(
        ag_of(&format!("{ROOT}/ag2/call1")).unwrap().as_str(),
        format!("{ROOT}/ag2")
    );
    assert!(ag_of("nonsense").is_err());
}

#[test]
fn bus_errors_read_plainly() {
    let gone = zbus::Error::FDO(Box::new(zbus::fdo::Error::UnknownObject("x".into())));
    assert_eq!(friendly(gone).to_string(), "That call has ended");
    let silent = zbus::Error::FDO(Box::new(zbus::fdo::Error::NoReply("x".into())));
    assert!(friendly(silent).to_string().contains("didn't respond"));
}

/// The repo's stand-in wpctl, with its microphone state in a folder of the test's own.
fn stand_in_wpctl(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("tether-calls-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = dir.join("muted");
    let wpctl = dir.join("wpctl");
    let stand_in = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testing/calls/wpctl");
    let _ = std::fs::remove_file(&wpctl);
    std::os::unix::fs::symlink(stand_in, &wpctl).unwrap();
    (dir, wpctl, state)
}

/// Tether muted the microphone for a call, then crashed or was restarted before the call ended:
/// the new Tether still gives it back once no call is live, and only then.
#[tokio::test]
async fn mute_from_before_a_restart_is_given_back() {
    let (dir, wpctl, state) = stand_in_wpctl("restart");
    let marker = dir.join("state").join("mic-muted-for-call");
    std::fs::write(&state, "1").unwrap();
    let new = || {
        Watcher::new(
            None,
            None,
            Box::new(|_| None),
            Box::new(Vec::<String>::new),
            mic::Mic::Wpctl(wpctl.clone()),
            Some(marker.clone()),
            None,
        )
    };
    // No marker: a microphone muted by someone else stays muted.
    new().refresh().await;
    assert_eq!(std::fs::read_to_string(&state).unwrap().trim(), "1");
    let w = new();
    w.mark_muted(true);
    assert!(marker.exists());
    // A new Tether finds the marker, sees no call and unmutes.
    new().refresh().await;
    assert_eq!(std::fs::read_to_string(&state).unwrap().trim(), "0");
    assert!(!marker.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The watch loop and a call action both re-read. A read that started first and finished last must
/// not put back the state from before the action, and a failed read is not "no calls".
#[tokio::test]
async fn stale_or_failed_reads_never_win() {
    let Some(bus) = Bus::start() else {
        eprintln!("dbus-daemon not installed; skipping");
        return;
    };
    let fake: Shared = Arc::new(Mutex::new(Fake {
        gateway: true,
        transport: "idle".into(),
        ..Default::default()
    }));
    let _tel = serve(&bus, &fake).await;
    let w = Arc::new(Watcher::new(
        Some(bus.conn().await),
        None,
        Box::new(|_| None),
        Box::new(Vec::<String>::new),
        mic::Mic::None,
        None,
        None,
    ));
    fake.lock().unwrap().calls.push((
        format!("{AG1}/call1"),
        "+15550001".into(),
        "incoming".into(),
    ));
    // A failed read keeps the last state by design, and on a busy CI runner the first read can
    // fail while the fake settles: read again, as the next signal or tick would.
    for _ in 0..40 {
        w.refresh().await;
        if !w.status().calls.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        w.status().calls.first().map(|c| c.state.clone()).as_deref(),
        Some("incoming")
    );

    fake.lock().unwrap().slow_next_read = true;
    let bg = w.clone();
    let first = tokio::spawn(async move { bg.refresh().await });
    eventually("the slow read to start", || {
        !fake.lock().unwrap().slow_next_read
    })
    .await;
    fake.lock().unwrap().calls[0].2 = "active".into();
    w.refresh().await;
    first.await.unwrap();
    assert_eq!(
        w.status().calls[0].state,
        "active",
        "the older read landed last"
    );

    fake.lock().unwrap().fail_next_read = true;
    w.refresh().await;
    assert_eq!(w.status().calls.len(), 1, "a failed read dropped the call");
}

// ---------- fake PipeWire telephony and BlueZ on a private bus ----------

type Tree = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, Variant<'static>>>>;

fn path(p: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(p.to_string()).unwrap()
}

#[derive(Default)]
struct Fake {
    gateway: bool,
    transport: String,
    calls: Vec<(String, String, String)>, // path, number, state
    dialed: Vec<String>,
    tones: Vec<String>,
    /// The next read of the calls fails (a busy PipeWire) or is slow; see `stale_or_failed_reads_never_win`.
    fail_next_read: bool,
    slow_next_read: bool,
}

type Shared = Arc<Mutex<Fake>>;
const AG1: &str = "/org/pipewire/Telephony/ag1";

/// PipeWire's errors and their descriptions (telephony_error_to_dbus and _to_description in
/// spa/plugins/bluez5/telephony.c).
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.pipewire.Telephony.Error")]
enum PwError {
    #[zbus(error)]
    ZBus(zbus::Error),
    InvalidState(String),
    InvalidFormat(String),
}

fn invalid_state() -> PwError {
    PwError::InvalidState("The current state does not allow this method call".into())
}

fn invalid_format() -> PwError {
    PwError::InvalidFormat("Invalid phone number or tones".into())
}

struct Manager(Shared);

#[interface(name = "org.freedesktop.DBus.ObjectManager")]
impl Manager {
    fn get_managed_objects(&self) -> Tree {
        let f = self.0.lock().unwrap();
        let mut t = Tree::new();
        if f.gateway {
            let ag = HashMap::from([("Address".to_string(), Variant::from("AA:BB:CC:DD:EE:FF"))]);
            let tr = HashMap::from([("State".to_string(), Variant::from(f.transport.clone()))]);
            t.insert(
                path(AG1),
                HashMap::from([(AG.to_string(), ag), (AG_TRANSPORT.to_string(), tr)]),
            );
        }
        t
    }
}

struct GatewayCalls(Shared);

#[interface(name = "org.freedesktop.DBus.ObjectManager")]
impl GatewayCalls {
    async fn get_managed_objects(&self) -> zbus::fdo::Result<Tree> {
        let (tree, slow) = {
            let mut f = self.0.lock().unwrap();
            if std::mem::take(&mut f.fail_next_read) {
                return Err(zbus::fdo::Error::NoReply("busy".into()));
            }
            let tree = f
                .calls
                .iter()
                .map(|(p, number, state)| {
                    let props = HashMap::from([
                        (
                            "LineIdentification".to_string(),
                            Variant::from(number.clone()),
                        ),
                        ("IncomingLine".to_string(), Variant::from("")),
                        ("State".to_string(), Variant::from(state.clone())),
                        ("Name".to_string(), Variant::from("")),
                        ("Multiparty".to_string(), Variant::from(false)),
                    ]);
                    (path(p), HashMap::from([(CALL.to_string(), props)]))
                })
                .collect();
            (tree, std::mem::take(&mut f.slow_next_read))
        };
        // Taken at the start, answered late: what a round that read first but finished last sees.
        if slow {
            // A thread and a channel: tokio's timers don't run on zbus's executor.
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(600));
                let _ = tx.send(());
            });
            let _ = rx.await;
        }
        Ok(tree)
    }
}

/// Any signal from the service makes the watcher re-read, so one generic change notice is enough.
async fn changed(conn: &Connection, at: &str) {
    let props: HashMap<&str, Variant> = HashMap::new();
    conn.emit_signal(
        None::<&str>,
        at,
        "org.freedesktop.DBus.Properties",
        "PropertiesChanged",
        &(CALL, props, Vec::<&str>::new()),
    )
    .await
    .unwrap();
}

/// PipeWire replies once the phone says OK to the AT command, and the call changes when the phone's
/// +CIEV / +CLCC follow (rfcomm_cmd_done in backend-native.c): the change lands after the reply.
fn later(
    conn: &Connection,
    f: impl FnOnce(Connection) -> futures_util::future::BoxFuture<'static, ()> + Send + 'static,
) {
    // Interface methods run on zbus's own executor, where tokio's timers and spawn don't work.
    let conn = conn.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        zbus::block_on(f(conn));
    });
}

async fn add_call(conn: &Connection, fake: &Shared, number: &str, state: &str) {
    let p = {
        let mut f = fake.lock().unwrap();
        // find_free_object_id in telephony.c: one past the highest live id, so paths come back.
        let n = f
            .calls
            .iter()
            .filter_map(|c| c.0.rsplit_once("call")?.1.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        let p = format!("{AG1}/call{}", n + 1);
        f.calls.push((p.clone(), number.into(), state.into()));
        p
    };
    conn.object_server()
        .at(p.as_str(), FakeCall(fake.clone(), p.clone()))
        .await
        .unwrap();
    changed(conn, AG1).await;
}

/// A call ending the normal way: State "disconnected" first, then the object goes
/// (telephony_call_destroy after the last notify, backend-native.c).
async fn end_call(conn: &Connection, fake: &Shared, p: &str) {
    if let Some(c) = fake.lock().unwrap().calls.iter_mut().find(|c| c.0 == p) {
        c.2 = "disconnected".into();
    }
    changed(conn, p).await;
    fake.lock().unwrap().calls.retain(|c| c.0 != p);
    let _ = conn.object_server().remove::<FakeCall, _>(p).await;
    changed(conn, AG1).await;
}

/// The phone's Bluetooth link dropping mid-call: PipeWire removes the calls without a
/// "disconnected" state, then the gateway (rfcomm_free -> telephony_ag_destroy).
async fn drop_link(conn: &Connection, fake: &Shared) {
    let gone: Vec<_> = {
        let mut f = fake.lock().unwrap();
        f.gateway = false;
        f.calls.drain(..).map(|c| c.0).collect()
    };
    for p in gone {
        let _ = conn.object_server().remove::<FakeCall, _>(p.as_str()).await;
    }
    changed(conn, ROOT).await;
}

/// validate_phone_number / validate_tones in telephony.c.
fn dial_chars(s: &str, extra: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_digit() || "ABCD#*".contains(c) || extra.contains(c))
}

struct AudioGateway(Shared);

#[interface(name = "org.pipewire.Telephony.AudioGateway1")]
impl AudioGateway {
    async fn dial(
        &self,
        number: String,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<(), PwError> {
        if !dial_chars(&number, "+,") || number.len() > 80 {
            return Err(invalid_format());
        }
        self.0.lock().unwrap().dialed.push(number.clone());
        let fake = self.0.clone();
        later(conn, move |c| {
            Box::pin(async move { add_call(&c, &fake, &number, "dialing").await })
        });
        Ok(())
    }
    /// PipeWire refuses HoldAndAnswer without an active and a waiting call, and SwapCalls without a
    /// held one (backend-native.c); both then send AT+CHLD=2.
    async fn hold_and_answer(&self, #[zbus(connection)] conn: &Connection) -> Result<(), PwError> {
        chld2(&self.0, conn, &["active", "waiting"])
    }
    async fn swap_calls(&self, #[zbus(connection)] conn: &Connection) -> Result<(), PwError> {
        chld2(&self.0, conn, &["held"])
    }
    fn send_tones(&self, tones: String) -> Result<(), PwError> {
        let mut f = self.0.lock().unwrap();
        if !f.calls.iter().any(|c| c.2 == "active") {
            return Err(invalid_state());
        }
        if !dial_chars(&tones, "") {
            return Err(invalid_format());
        }
        f.tones.push(tones);
        Ok(())
    }
    async fn hangup_all(&self, #[zbus(connection)] conn: &Connection) {
        let gone: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .calls
            .iter()
            .map(|c| c.0.clone())
            .collect();
        if gone.is_empty() {
            // hfp_hf_hangup_all sends no AT command, so nothing ever replies.
            std::future::pending::<()>().await;
        }
        let fake = self.0.clone();
        later(conn, move |c| {
            Box::pin(async move {
                for p in gone {
                    end_call(&c, &fake, &p).await;
                }
            })
        });
    }
}

/// The desktop's notification server: records pop-ups and closes, and hands out ids from 41.
#[derive(Default)]
struct Notes {
    shown: Vec<(u32, String, String, Vec<String>)>, // id, summary, body, actions
    closed: Vec<u32>,
}

struct FakeNotifications(Arc<Mutex<Notes>>);

#[interface(name = "org.freedesktop.Notifications")]
impl FakeNotifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        _app: String,
        _replaces: u32,
        _icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        _hints: HashMap<String, OwnedVariant>,
        _timeout: i32,
    ) -> u32 {
        let mut n = self.0.lock().unwrap();
        let id = 41 + n.shown.len() as u32;
        n.shown.push((id, summary, body, actions));
        id
    }
    fn close_notification(&self, id: u32) {
        self.0.lock().unwrap().closed.push(id);
    }
}

async fn eventually(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..100 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn chld2(fake: &Shared, conn: &Connection, needs: &[&str]) -> Result<(), PwError> {
    {
        let f = fake.lock().unwrap();
        if !needs.iter().all(|n| f.calls.iter().any(|c| c.2 == *n)) {
            return Err(invalid_state());
        }
    }
    let fake = fake.clone();
    later(conn, move |c| {
        Box::pin(async move {
            for call in fake.lock().unwrap().calls.iter_mut() {
                call.2 = match call.2.as_str() {
                    "active" => "held".into(),
                    "waiting" | "held" => "active".into(),
                    s => s.into(),
                };
            }
            changed(&c, AG1).await;
        })
    });
    Ok(())
}

struct Transport(Shared);

#[interface(name = "org.pipewire.Telephony.AudioGatewayTransport1")]
impl Transport {
    async fn activate(&self, #[zbus(connection)] conn: &Connection) {
        self.0.lock().unwrap().transport = "active".into();
        changed(conn, AG1).await;
    }
}

struct FakeCall(Shared, String);

#[interface(name = "org.pipewire.Telephony.Call1")]
impl FakeCall {
    /// Answer works only on an "incoming" call (a waiting one goes through HoldAndAnswer).
    async fn answer(&self, #[zbus(connection)] conn: &Connection) -> Result<(), PwError> {
        if !self
            .0
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| c.0 == self.1 && c.2 == "incoming")
        {
            return Err(invalid_state());
        }
        let (fake, p) = (self.0.clone(), self.1.clone());
        later(conn, move |c| {
            Box::pin(async move {
                if let Some(call) = fake.lock().unwrap().calls.iter_mut().find(|x| x.0 == p) {
                    call.2 = "active".into();
                }
                changed(&c, &p).await;
            })
        });
        Ok(())
    }
    async fn hangup(&self, #[zbus(connection)] conn: &Connection) {
        let (fake, p) = (self.0.clone(), self.1.clone());
        later(conn, move |c| {
            Box::pin(async move { end_call(&c, &fake, &p).await })
        });
    }
}

/// Objects first, then the name, as PipeWire does: a call reaching a name whose objects aren't
/// served yet can go unanswered.
async fn serve(bus: &Bus, fake: &Shared) -> Connection {
    let tel = bus.conn().await;
    let os = tel.object_server();
    os.at(ROOT, Manager(fake.clone())).await.unwrap();
    os.at(AG1, GatewayCalls(fake.clone())).await.unwrap();
    os.at(AG1, AudioGateway(fake.clone())).await.unwrap();
    os.at(AG1, Transport(fake.clone())).await.unwrap();
    tel.request_name(TELEPHONY).await.unwrap();
    tel
}

struct Bluez;

#[interface(name = "org.freedesktop.DBus.ObjectManager")]
impl Bluez {
    fn get_managed_objects(&self) -> Tree {
        let adapter = HashMap::from([("Powered".to_string(), Variant::from(true))]);
        let device = HashMap::from([
            ("Address".to_string(), Variant::from("AA:BB:CC:DD:EE:FF")),
            ("Alias".to_string(), Variant::from("Galaxy S23")),
            ("Paired".to_string(), Variant::from(true)),
            ("Connected".to_string(), Variant::from(true)),
            (
                "UUIDs".to_string(),
                Variant::from(vec![HFP_AG_UUID.to_string()]),
            ),
        ]);
        HashMap::from([
            (
                path("/org/bluez/hci0"),
                HashMap::from([(ADAPTER.to_string(), adapter)]),
            ),
            (
                path("/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF"),
                HashMap::from([(DEVICE.to_string(), device)]),
            ),
        ])
    }
}

async fn until(
    rx: &mut tokio::sync::watch::Receiver<Status>,
    what: &str,
    ok: impl Fn(&Status) -> bool,
) -> Status {
    let found = match tokio::time::timeout(Duration::from_secs(4), rx.wait_for(|s| ok(s))).await {
        Ok(Ok(s)) => Some(s.clone()),
        _ => None,
    };
    found.unwrap_or_else(|| {
        panic!(
            "timed out waiting for {what}; last status {:?}",
            *rx.borrow()
        )
    })
}

#[tokio::test]
async fn drives_a_fake_phone_over_dbus() {
    let Some(bus) = Bus::start() else {
        eprintln!("dbus-daemon not installed; skipping");
        return;
    };
    let fake: Shared = Arc::new(Mutex::new(Fake {
        transport: "idle".into(),
        ..Default::default()
    }));
    let bluez = bus.conn().await;
    bluez.object_server().at("/", Bluez).await.unwrap();
    bluez.request_name(BLUEZ).await.unwrap();
    let notes: Arc<Mutex<Notes>> = Arc::default();
    let desktop = bus.conn().await;
    desktop
        .object_server()
        .at(
            "/org/freedesktop/Notifications",
            FakeNotifications(notes.clone()),
        )
        .await
        .unwrap();
    desktop
        .request_name("org.freedesktop.Notifications")
        .await
        .unwrap();

    let lookup: Lookup = Box::new(|n| (n == "+15551234567").then(|| "Alice".to_string()));
    let names: Names = Box::new(|| vec!["Galaxy S23".to_string()]);
    let (dir, wpctl, state) = stand_in_wpctl("bus");
    let mic_state = || std::fs::read_to_string(&state).unwrap_or_default();
    let w = Arc::new(Watcher::new(
        Some(bus.conn().await),
        Some(bus.conn().await),
        lookup,
        names,
        mic::Mic::Wpctl(wpctl.clone()),
        None,
        None,
    ));
    let mut rx = w.subscribe();
    let bg = w.clone();
    let task = tokio::spawn(async move { bg.watch().await });

    // Nothing serves org.pipewire.Telephony yet.
    w.refresh().await;
    assert_eq!(w.status().blocker, Some("service"));

    let tel = serve(&bus, &fake).await;
    // The service appearing has no signal of its own; the watcher finds it on its next round.
    w.poke.notify_one();
    let s = until(&mut rx, "connect", |s| s.blocker == Some("connect")).await;
    assert_eq!(s.phone.as_deref(), Some("Galaxy S23"));

    fake.lock().unwrap().gateway = true;
    changed(&tel, ROOT).await;
    until(&mut rx, "ready", |s| s.blocker.is_none()).await;

    add_call(&tel, &fake, "+15551234567", "incoming").await;
    let s = until(&mut rx, "ringing", |s| s.calls.len() == 1).await;
    let c = &s.calls[0];
    assert_eq!(
        (c.state.as_str(), c.incoming, c.name.as_deref()),
        ("incoming", true, Some("Alice"))
    );

    // The ringing call pops up on the desktop with Answer and Decline; Answer there picks it up.
    eventually("the call pop-up", || {
        !notes.lock().unwrap().shown.is_empty()
    })
    .await;
    let (id, summary, body, actions) = notes.lock().unwrap().shown[0].clone();
    assert_eq!(summary, "Incoming call");
    assert!(
        body.contains("Alice") && body.contains("+15551234567"),
        "{body}"
    );
    for a in ["answer", "decline", "text", "default"] {
        assert!(actions.contains(&a.to_string()), "{actions:?}");
    }
    // Another program's pop-up being clicked is none of ours.
    desktop
        .emit_signal(
            None::<()>,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
            &(7u32, "answer"),
        )
        .await
        .unwrap();
    desktop
        .emit_signal(
            None::<()>,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
            &(id, "answer"),
        )
        .await
        .unwrap();
    let s = until(&mut rx, "answered", |s| {
        s.calls.first().is_some_and(|c| c.state == "active")
    })
    .await;
    assert!(s.calls[0].since.is_some());
    // Answered: its pop-up goes away.
    eventually("the pop-up to close", || {
        notes.lock().unwrap().closed == vec![id]
    })
    .await;
    // The phone refusing shows its reason rather than a generic failure.
    let err = w
        .answer(Some(&s.calls[0].id))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("changed meanwhile"), "{err}");

    w.audio_here().await.unwrap();
    let s = until(&mut rx, "audio", |s| s.audio_here).await;
    assert!(s.can_mute && !s.muted);

    // A second call while talking rings as "waiting"; Answer holds the first, Switch goes back.
    assert!(w.swap(None).await.is_err(), "nothing on hold yet");
    add_call(&tel, &fake, "+15550000002", "waiting").await;
    until(&mut rx, "waiting", |s| s.calls.len() == 2).await;
    w.answer(None).await.unwrap();
    let s = until(&mut rx, "held", |s| {
        s.calls.iter().any(|c| c.state == "held") && s.calls.iter().any(|c| c.state == "active")
    })
    .await;
    let held = s
        .calls
        .iter()
        .find(|c| c.state == "held")
        .unwrap()
        .id
        .clone();
    w.swap(Some(&held)).await.unwrap();
    until(&mut rx, "switched", |s| {
        s.calls.iter().any(|c| c.id == held && c.state == "active")
    })
    .await;
    let second = s.calls.iter().find(|c| c.id != held).unwrap().id.clone();
    w.hangup(Some(&second)).await.unwrap();
    until(&mut rx, "one call left", |s| s.calls.len() == 1).await;

    w.tones("1 2#a").await.unwrap();
    // One key per SendTones: HFP's AT+VTS takes a single key.
    assert_eq!(fake.lock().unwrap().tones, ["1", "2", "#", "A"]);

    w.mute(true).await.unwrap();
    until(&mut rx, "muted", |s| s.muted).await;
    assert_eq!(mic_state().trim(), "1");

    w.hangup(None).await.unwrap();
    let s = until(&mut rx, "hung up", |s| s.calls.is_empty()).await;
    assert!(!s.muted);
    // Tether muted it for the call, so it gives the microphone back.
    eventually("the microphone given back", || mic_state().trim() == "0").await;
    assert!(w.mute(true).await.is_err(), "no call to mute");

    // A microphone the desktop muted before the call shows as muted and stays muted afterwards.
    std::fs::write(&state, "1").unwrap();
    add_call(&tel, &fake, "+15551234567", "incoming").await;
    until(&mut rx, "pre-muted call", |s| s.calls.len() == 1 && s.muted).await;
    // Declined from its pop-up's Text button this time (the third pop-up: the call waiting above had
    // the second), which also opens a new message to the caller.
    eventually("the third pop-up", || {
        notes.lock().unwrap().shown.len() == 3
    })
    .await;
    let second = notes.lock().unwrap().shown[2].0;
    desktop
        .emit_signal(
            None::<()>,
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
            &(second, "text"),
        )
        .await
        .unwrap();
    until(&mut rx, "pre-muted hung up", |s| s.calls.is_empty()).await;
    assert_eq!(mic_state().trim(), "1");
    std::fs::write(&state, "0").unwrap();

    w.dial("(555) 010-9999").await.unwrap();
    let s = until(&mut rx, "dialing", |s| s.calls.len() == 1).await;
    assert_eq!(fake.lock().unwrap().dialed, vec!["5550109999".to_string()]);
    assert_eq!(
        (s.calls[0].state.as_str(), s.calls[0].incoming),
        ("dialing", false)
    );
    w.hangup(Some(&s.calls[0].id)).await.unwrap();
    until(&mut rx, "outgoing ended", |s| s.calls.is_empty()).await;

    // PipeWire's HangupAll never replies with no call; Tether says so at once instead of waiting.
    let err = w.hangup(None).await.unwrap_err().to_string();
    assert!(err.contains("no call"), "{err}");

    // The phone's Bluetooth drops mid-call: the call goes without a "disconnected" state, then the
    // phone. The call leaves the window and the microphone Tether muted comes back.
    add_call(&tel, &fake, "+15551234567", "incoming").await;
    let s = until(&mut rx, "a call to lose", |s| s.calls.len() == 1).await;
    w.answer(Some(&s.calls[0].id)).await.unwrap();
    until(&mut rx, "talking", |s| {
        s.calls.iter().any(|c| c.state == "active")
    })
    .await;
    w.mute(true).await.unwrap();
    assert_eq!(mic_state().trim(), "1");
    drop_link(&tel, &fake).await;
    until(&mut rx, "phone gone", |s| {
        s.blocker == Some("connect") && s.calls.is_empty()
    })
    .await;
    eventually("the microphone given back", || mic_state().trim() == "0").await;
    assert!(w.dial("5550100").await.is_err(), "no phone to dial with");
    fake.lock().unwrap().gateway = true;
    changed(&tel, ROOT).await;
    until(&mut rx, "phone back", |s| s.blocker.is_none()).await;

    assert!(w.dial("call me").await.is_err());
    assert!(w
        .hangup(Some("/org/pipewire/Telephony/ag1/call99"))
        .await
        .is_err());

    // PipeWire going away (restart, Bluetooth off) reports the setup state again.
    drop(tel);
    w.poke.notify_one();
    until(&mut rx, "service gone", |s| s.blocker == Some("service")).await;
    // ... and comes back under a new connection: its signals reach the watcher again.
    let tel = serve(&bus, &fake).await;
    w.poke.notify_one();
    until(&mut rx, "service back", |s| s.blocker.is_none()).await;
    add_call(&tel, &fake, "+15551234567", "incoming").await;
    until(&mut rx, "ringing after the restart", |s| s.calls.len() == 1).await;
    task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

fn live(id: &str, number: &str, state: &str, incoming: bool, since: Option<i64>) -> Call {
    Call {
        id: id.into(),
        number: number.into(),
        name: None,
        state: state.into(),
        incoming,
        since,
    }
}

#[test]
fn ended_calls_become_history() {
    let mut h = History::default();
    let mut none = HashSet::new();
    assert!(h
        .ended(
            &[live("/c1", "5550001", "incoming", true, None)],
            &mut none,
            1_000
        )
        .is_empty());
    assert!(h
        .ended(
            &[live("/c1", "5550001", "active", true, Some(3_000))],
            &mut none,
            3_000
        )
        .is_empty());
    let done = h.ended(&[], &mut none, 63_000);
    assert_eq!(done.len(), 1);
    assert_eq!(
        (done[0].kind, done[0].at, done[0].duration),
        (CallKind::Incoming, 1_000, 60)
    );
    // Rang and stopped: missed, unless it was turned down from here.
    h.ended(
        &[live("/c2", "5550002", "incoming", true, None)],
        &mut none,
        70_000,
    );
    assert_eq!(h.ended(&[], &mut none, 80_000)[0].kind, CallKind::Missed);
    h.ended(
        &[live("/c3", "5550003", "incoming", true, None)],
        &mut none,
        90_000,
    );
    let mut declined = HashSet::from(["/c3".to_string()]);
    assert_eq!(
        h.ended(&[], &mut declined, 95_000)[0].kind,
        CallKind::Declined
    );
    // Dialed from here and never answered is still an outgoing call.
    h.ended(
        &[live("/c4", "", "dialing", false, None)],
        &mut none,
        100_000,
    );
    let done = h.ended(&[], &mut none, 110_000);
    assert_eq!(
        (done[0].kind, done[0].number.clone(), done[0].duration),
        (CallKind::Outgoing, None, 0)
    );
}

/// A Bluetooth scan makes BlueZ send signals by the hundred. zbus stops reading a connection while
/// one of its streams is full, replies included, so they have to be read while a round waits.
#[tokio::test]
async fn a_burst_of_signals_does_not_stall_the_calls() {
    let Some(bus) = Bus::start() else {
        eprintln!("dbus-daemon not installed; skipping");
        return;
    };
    let fake: Shared = Arc::new(Mutex::new(Fake {
        gateway: true,
        transport: "idle".into(),
        ..Default::default()
    }));
    let tel = serve(&bus, &fake).await;
    let w = Arc::new(Watcher::new(
        Some(bus.conn().await),
        None,
        Box::new(|_| None),
        Box::new(Vec::<String>::new),
        mic::Mic::None,
        None,
        None,
    ));
    let mut rx = w.subscribe();
    let bg = w.clone();
    let task = tokio::spawn(async move { bg.watch().await });
    until(&mut rx, "ready", |s| s.blocker.is_none()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    fake.lock().unwrap().slow_next_read = true;
    changed(&tel, AG1).await;
    eventually("a slow read", || !fake.lock().unwrap().slow_next_read).await;
    for _ in 0..600 {
        changed(&tel, AG1).await;
    }
    add_call(&tel, &fake, "+15550001", "incoming").await;
    until(&mut rx, "the call after the burst", |s| s.calls.len() == 1).await;
    task.abort();
}
