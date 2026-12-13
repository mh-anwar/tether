//! Phone apps through Tether Screen with no phone and no display: the real daemon, the stand-in
//! KDE Connect phone, the stand-in Tether Screen app (`sim::screen`) and a stand-in window
//! (`testing/screen/window`, which reads the frame feed with curl).
mod support;
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use support::{start_daemon_with, Daemon, WAIT};
use tether_core::sim::{
    screen::{Consent, FakeScreen},
    Result, Simulator,
};

struct Window(PathBuf);
impl Window {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().join(format!(
            "tether-screen-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..10]
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Window(dir))
    }
    fn started(&self) -> Option<Vec<(String, String)>> {
        let text = std::fs::read_to_string(self.0.join("started")).ok()?;
        Some(
            text.lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }
    fn get(&self, k: &str) -> String {
        self.started()
            .and_then(|s| s.into_iter().find(|(key, _)| key == k).map(|(_, v)| v))
            .unwrap_or_default()
    }
    fn frames(&self) -> Vec<u8> {
        std::fs::read(self.0.join("frames.bin")).unwrap_or_default()
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn eventually(what: &str, check: impl Fn() -> bool) -> Result<()> {
    tokio::time::timeout(WAIT, async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .map_err(|_| format!("timed out waiting for {what}").into())
}

/// The link the computer sent through KDE Connect, opened on the stand-in phone.
async fn open_link(sim: &Simulator, screen: &FakeScreen, after: usize) -> Result<()> {
    let got = sim
        .wait_for("kdeconnect.share.request", json!({}), after, WAIT)
        .await?;
    let url = got.packet.body["url"].as_str().unwrap_or("").to_string();
    assert!(url.starts_with("tetherscreen://pair?v=1&"), "{url}");
    assert!(screen.accept_link(&url));
    Ok(())
}

async fn http(win: &Window, method: &str, path: &str, body: &str) -> Result<Value> {
    tokio::time::timeout(WAIT, http_once(win, method, path, body))
        .await
        .map_err(|_| format!("{method} {path} timed out"))?
}

async fn http_once(win: &Window, method: &str, path: &str, body: &str) -> Result<Value> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let url = win.get("url");
    let host = url.trim_start_matches("http://");
    let mut s = tokio::net::TcpStream::connect(host).await?;
    let req = format!(
        "{method} {path}?t={} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n\r\n{body}",
        win.get("token"),
        body.len()
    );
    s.write_all(req.as_bytes()).await?;
    let mut out = String::new();
    s.read_to_string(&mut out).await?;
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    if !head.starts_with("HTTP/1.1 200") {
        return Err(head.lines().next().unwrap_or("").to_string().into());
    }
    Ok(serde_json::from_str(body)?)
}

async fn daemon(screen: &FakeScreen, win: &Window) -> Result<Daemon> {
    let addr = screen.addr().to_string();
    let bin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testing/screen/window");
    // No adb on purpose: the Apps page must work through Tether Screen alone.
    let none = std::path::Path::new("/nonexistent");
    start_daemon_with(
        false,
        &[
            ("TETHER_SCREEN_ADDR", addr.as_ref()),
            ("TETHER_TEST_SCREEN_POKE_MS", "100".as_ref()),
            ("TETHER_APP_BIN", bin.as_os_str()),
            ("FAKE_WINDOW_DIR", win.0.as_os_str()),
            ("TETHER_ADB", none.as_os_str()),
            ("TETHER_SCRCPY", none.as_os_str()),
        ],
    )
    .await
}

fn screen_status(v: &Value) -> &Value {
    &v["screen"]
}

#[tokio::test]
async fn phone_apps_through_tether_screen() -> Result<()> {
    let screen = FakeScreen::start("127.0.0.1:0".parse()?).await?;
    let win = Window::new()?;
    let api = daemon(&screen, &win).await?;
    let sim = api.paired().await?;
    let device = json!({"device": sim.identity().device_id});

    // On by default (the Apps page offers it first), and nothing happens until it is paired.
    let st = api.call("apps_status", json!({})).await?;
    assert_eq!(screen_status(&st)["enabled"], true);
    assert_eq!(screen_status(&st)["paired"], false);
    assert!(screen_status(&st)["error"].is_null(), "{st}");

    api.call("settings_set", json!({"screen_companion": true}))
        .await?;
    api.call("screen_pair", device.clone()).await?;
    let st = api.call("apps_status", json!({})).await?;
    assert_eq!(screen_status(&st)["paired"], true);
    assert_eq!(screen_status(&st)["confirmed"], false);
    // Until the link is opened on the phone, the Apps page says to open it.
    let st = api
        .until("apps_status", json!({}), |v| {
            v["screen"]["error"].is_string()
        })
        .await?;
    assert!(
        st["screen"]["error"]
            .as_str()
            .unwrap_or("")
            .contains("notification"),
        "{st}"
    );
    open_link(&sim, &screen, 0).await?;
    let st = api
        .until("apps_status", json!({}), |v| {
            v["screen"]["connected"] == true
        })
        .await?;
    assert_eq!(screen_status(&st)["confirmed"], true);
    assert_eq!(screen_status(&st)["phoneName"], "Fake phone");
    // The pairing file is private: it holds the secret.
    use std::os::unix::fs::PermissionsExt;
    let file = api.dir.join("data/tether/screen.json");
    assert_eq!(
        std::fs::metadata(&file)?.permissions().mode() & 0o777,
        0o600
    );

    let apps = api.call("apps_list", json!({})).await?;
    let names: Vec<&str> = apps
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(names, ["Chat", "Maps", "Notes"]);

    // Opening an app starts it on the phone and opens the one Phone screen window.
    let r = api
        .call(
            "apps_open",
            json!({"package": "org.example.maps", "title": "Maps"}),
        )
        .await?;
    assert_eq!(r["sharedScreen"], true, "{r}");
    assert_eq!(screen.launched(), ["org.example.maps"]);
    eventually("the window", || win.started().is_some()).await?;
    assert_eq!(win.get("title"), "Phone screen");
    assert_eq!(win.get("size"), "378x872");
    // The window's feed asks the phone to share; frames arrive as JPEG parts.
    eventually("frames", || {
        let f = win.frames();
        f.windows(4).any(|w| w == b"\xff\xd8\xff\xe0") && f.starts_with(b"--tetherframe")
    })
    .await?;
    assert!(screen.sharing());
    let st = http(&win, "GET", "/state", "").await?;
    assert_eq!(st["sharing"], "on");
    assert_eq!(st["width"], 1080);

    // Input from the window reaches the phone, checked and clamped on the way.
    http(&win, "POST", "/input", r#"{"type":"tap","x":0.25,"y":2}"#).await?;
    http(&win, "POST", "/input", r#"{"type":"text","text":"hello"}"#).await?;
    let bad = http(&win, "POST", "/input", r#"{"type":"shell","cmd":"reboot"}"#).await?;
    assert_eq!(bad["ok"], false);
    eventually("input", || screen.input().len() == 2).await?;
    assert_eq!(screen.input()[0], json!({"type":"tap","x":0.25,"y":1.0}));
    assert_eq!(screen.input()[1]["text"], "hello");
    // Without the token the feed refuses.
    let refused = {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let url = win.get("url");
        let mut s = tokio::net::TcpStream::connect(url.trim_start_matches("http://")).await?;
        s.write_all(b"GET /state?t=nope HTTP/1.1\r\n\r\n").await?;
        let mut out = String::new();
        s.read_to_string(&mut out).await?;
        out
    };
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");

    // A second app shares the same window; opening the screen again says it's open.
    let r = api
        .call(
            "apps_open",
            json!({"package": "org.example.notes", "title": "Notes"}),
        )
        .await?;
    assert_eq!(r["sharedScreen"], true);
    let r = api
        .call("apps_open", json!({"title": "Phone screen"}))
        .await?;
    assert_eq!(r["alreadyOpen"], true);
    let windows = api.call("apps_windows", json!({})).await?;
    assert_eq!(windows.as_array().map(Vec::len), Some(1), "{windows}");
    let err = api
        .call(
            "apps_open",
            json!({"package": "org.example.missing", "title": "Gone"}),
        )
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(err.contains("isn't on the phone"), "{err}");

    // Close on the Apps page ends the window.
    api.call("apps_close", json!({})).await?;
    api.until("apps_windows", json!({}), |v| {
        v.as_array().is_some_and(Vec::is_empty)
    })
    .await?;

    // The phone ends sharing (locked, or stopped from its status bar): the window is told.
    screen.stop_sharing();
    tokio::time::timeout(WAIT, async {
        while !http(&win, "GET", "/state", "")
            .await
            .is_ok_and(|s| s["sharing"] == "stopped")
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn repairing_declined_sharing_and_forgetting() -> Result<()> {
    let screen = FakeScreen::start("127.0.0.1:0".parse()?).await?;
    screen.set_consent(Consent::Deny);
    let win = Window::new()?;
    let api = daemon(&screen, &win).await?;
    let sim = api.paired().await?;
    let device = json!({"device": sim.identity().device_id});
    api.call("settings_set", json!({"screen_companion": true}))
        .await?;

    api.call("screen_pair", device.clone()).await?;
    open_link(&sim, &screen, 0).await?;
    api.until("apps_status", json!({}), |v| {
        v["screen"]["connected"] == true
    })
    .await?;
    // The phone forgets this computer: after the connection drops, the page says to pair again.
    screen.forget_all();
    let after = sim.received().len();
    api.call("screen_pair", device.clone()).await?;
    let st = api.call("apps_status", json!({})).await?;
    assert_eq!(st["screen"]["confirmed"], false);
    open_link(&sim, &screen, after).await?;
    api.until("apps_status", json!({}), |v| {
        v["screen"]["connected"] == true
    })
    .await?;

    // Sharing declined on the phone: the window's state says so.
    api.call("apps_open", json!({"title": "Phone screen"}))
        .await?;
    eventually("the window", || win.started().is_some()).await?;
    tokio::time::timeout(WAIT, async {
        loop {
            if http(&win, "GET", "/state", "")
                .await
                .is_ok_and(|s| s["sharing"] == "denied")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;

    // Forgetting on this computer closes the window and the page goes back to pairing.
    api.call("screen_forget", json!({})).await?;
    let st = api.call("apps_status", json!({})).await?;
    assert_eq!(st["screen"]["paired"], false);
    api.until("apps_windows", json!({}), |v| {
        v.as_array().is_some_and(Vec::is_empty)
    })
    .await?;
    Ok(())
}

/// Two-factor codes: the computer only ever gets codes, the phone decides who must be confirmed,
/// and accounts added on the computer go to the phone.
#[tokio::test]
async fn two_factor_codes_from_the_phone() -> Result<()> {
    use tether_core::otp;
    let screen = FakeScreen::start("127.0.0.1:0".parse()?).await?;
    let win = Window::new()?;
    let api = daemon(&screen, &win).await?;
    let sim = api.paired().await?;

    // Not set up: the page says so, and asking for a code says what to do.
    let st = api.call("codes_status", json!({})).await?;
    assert_eq!(st["paired"], false);
    assert!(api
        .call("code_get", json!({"account": "x", "from": "window"}))
        .await
        .is_err());

    // The Codes page pairs the phone's app the same way as the Apps page, without the
    // experimental switch.
    api.call("screen_pair", json!({"device": sim.identity().device_id}))
        .await?;
    open_link(&sim, &screen, 0).await?;
    let st = api
        .until("codes_status", json!({}), |v| v["connected"] == true)
        .await?;
    assert_eq!(st["confirmed"], true);
    assert_eq!(st["outdated"], false);

    let gh =
        otp::parse_otpauth("otpauth://totp/GitHub:octo?secret=JBSWY3DPEHPK3PXP&issuer=GitHub")?;
    let id = screen.add_code(gh.clone());
    let list = api
        .call("codes_list", json!({"current": true, "from": "window"}))
        .await?;
    let acct = &list["accounts"][0];
    assert_eq!(acct["issuer"], "GitHub");
    assert!(acct.get("secret").is_none(), "{list}");
    assert!(
        acct["code"].as_str().is_some_and(|c| c.len() == 6),
        "{list}"
    );

    let got = api
        .call("code_get", json!({"account": id, "from": "window"}))
        .await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    // Either side of a period boundary.
    let want = [gh.code_at(now).0, gh.code_at(now.saturating_sub(2)).0];
    assert!(
        want.contains(&got["code"].as_str().unwrap_or("").to_string()),
        "{got}"
    );
    assert_eq!(got["kind"], "totp");
    assert!(got["left"].as_u64().is_some_and(|l| (1..=30).contains(&l)));
    assert!(
        got.get("type").is_none() && got.get("id").is_none(),
        "{got}"
    );

    // Agents (and callers that don't say who they are) get codes without the phone asking by
    // default (owner's decision, 2026-12-12)...
    screen.set_confirm_answer(false);
    let list = api.call("codes_list", json!({"current": true})).await?;
    assert_eq!(list["confirm"], false);
    assert!(api.call("code_get", json!({"account": id})).await.is_ok());
    // ...and need its yes with "Ask on my phone before an agent gets a code".
    api.call("settings_set", json!({"agents_codes_confirm": true}))
        .await?;
    let list = api.call("codes_list", json!({"current": true})).await?;
    assert_eq!(list["confirm"], true);
    assert!(list["accounts"][0].get("code").is_none(), "{list}");
    let denied = api.call("code_get", json!({"account": id})).await;
    assert!(denied.is_err());
    // The window isn't asked unless the phone's switch says so.
    assert!(api
        .call("code_get", json!({"account": id, "from": "window"}))
        .await
        .is_ok());
    screen.set_confirm_all(true);
    assert!(api
        .call("code_get", json!({"account": id, "from": "cli"}))
        .await
        .is_err());
    assert_eq!(
        screen.code_requests(),
        ["window", "agent", "agent", "window", "cli"]
    );
    screen.set_confirm_all(false);
    screen.set_confirm_answer(true);

    // Adding from the computer: a preview first, duplicates marked, then saved on the phone.
    let text = "otpauth://totp/GitHub:octo?secret=JBSWY3DPEHPK3PXP&issuer=GitHub\n\
                otpauth://hotp/Bank:me?secret=GEZDGNBVGY3TQOJQ&counter=3&issuer=Bank\n";
    let preview = api.call("codes_import", json!({"text": text})).await?;
    assert_eq!(preview["new"], 1, "{preview}");
    assert_eq!(preview["accounts"][0]["duplicate"], true);
    assert_eq!(preview["accounts"][1]["duplicate"], false);
    assert_eq!(screen.codes().len(), 1, "a preview saves nothing");
    let saved = api
        .call("codes_import", json!({"text": text, "save": true}))
        .await?;
    assert_eq!(saved["added"], 1);
    let codes = screen.codes();
    assert_eq!(codes.len(), 2);
    assert_eq!(codes[1].issuer, "Bank");
    assert!(api
        .call("codes_import", json!({"text": "hello"}))
        .await
        .is_err());

    // Counter-based codes move the phone's counter on each request.
    let list = api.call("codes_list", json!({"from": "window"})).await?;
    let bank = list["accounts"][1]["id"].clone();
    let first = api
        .call("code_get", json!({"account": bank, "from": "window"}))
        .await?;
    let second = api
        .call("code_get", json!({"account": bank, "from": "window"}))
        .await?;
    assert_eq!(first["kind"], "hotp");
    assert_ne!(first["code"], second["code"]);
    assert_eq!(screen.codes()[1].counter, 5);
    Ok(())
}
