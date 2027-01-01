# Testing

Climb only as far as the change reaches (see AGENTS.md "Checks"). Build with
`box heavy -- cargo build -p tether -p tether-app` (always that pair, see gotchas.md). On NixOS, run every
build and window test inside `nix-shell` (the repo's `shell.nix` has the system libraries CI installs).

## Unit tests
`box heavy -- cargo test --workspace`: handshake in both TLS roles, cert/id mismatch, payload roundtrip, SMS
parsing, vCards, file-name sanitising.

## Two Tether daemons on one box
Give each its own `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_RUNTIME_DIR` (short paths). The second can't bind
UDP 1716 and runs announce-only on TCP 1717. Broadcast doesn't loop back here, so join them with
`XDG_RUNTIME_DIR=... tether connect 127.0.0.1` from the second.

## Real KDE Connect (protocol compatibility)
`testing/kdeconnect-peer/` (README there): KDE Connect 26.08.2 in rootless Docker. For anything with
payloads (files), run Tether in a second container on the same Docker network; from the host, payload
connections can't reach in or come back.

## Clipboard sync
Two daemons as above, the first on its own Xvfb (`DISPLAY=:58`), the second with `"clipboard_sync": false`.
Phone to desktop: `tether clip "x"` from the second, then `testing/ui/clip.py :58 get`. Desktop to phone:
`tether watch` on the second, `clip.py :58 set "y" 4` and look for a `clipboard` update.

## Packages
`gh workflow run release.yml` builds them on GitHub; `gh run download <id>` fetches them. `install.sh` can be
tried with a temporary `HOME` (it falls back to XDG autostart there, since systemd can't see that home).

## Window tests over WebDriver (preferred)
`testing/ui/wd.sh` runs `testing/ui/test_window.py` against the real window: virtual screen `:59`, fake
phone, `tauri-driver` on port 14444 (it starts the window through WebKitWebDriver). Tests find elements by
role and text and report every step, so layout changes don't break them and nothing needs eyeballing.
The checks include pairing through to the app grid and reconnecting with the connect announcement hidden.
Each run resets phone-apps state (stand-in adb/scrcpy, not paired for apps).
```sh
box heavy -- cargo build -p tether -p tether-app && box heavy -- cargo build -p tether-core --example fake_phone
testing/ui/run.sh start && testing/ui/run.sh accept && testing/ui/run.sh stop   # first time only: pair the fake phone
testing/ui/wd.sh                       # or: testing/ui/wd.sh path/to/other_test.py
```
Setup on a new machine: `cargo install tauri-driver --locked`; WebKitWebDriver is the package
`webkitgtk-webdriver` on Debian/Ubuntu (`webkit2gtk4.1-devel` ships it on Fedora). Add a check to
`test_window.py` for every new screen or flow. Screenshots (below) are still how to judge looks.
Each step prints how long it took (`ok    name (3.2 s)`), so a slow step shows in the CI log. `WD_SHOTS=0`
skips every non-failure screenshot (including the light and dark gallery, the dark call banner, and in-step
pictures) so CI saves time while still writing failure screenshots. Leave it unset when you want to look at
the window.

Hermetic runs: every test daemon is started with `TETHER_BIND=127.0.0.1` (`wd.sh`, `run.sh`, the tray, media,
computer and calls scripts, and `tests/support` for the Rust e2e suites). That binds its TCP, UDP and payload
ports to loopback only and turns off UDP broadcast and mDNS, so a real KDE Connect device on the LAN (an unpaired
"Ix" used to turn up in window runs) or a Docker container on the bridge can't reach it. `wd.sh` then runs
`testing/ui/assert_hermetic.sh`, which fails the run unless every socket of the daemon is on 127.0.0.1 and its
port refuses connections to the machine's other addresses. Phones are reached by address (`tether connect
127.0.0.1:PORT`), never by discovery. The one test that needs the real network, the mDNS e2e in
`protocol_e2e.rs`, passes `TETHER_BIND=0.0.0.0`. In production `TETHER_BIND` is unset and nothing changes.
Window runs and the interop run no longer interfere through the Docker bridge, but still run one after the
other on this box (they share CPU and timing).

Calls: `testing/ui/wd.sh testing/ui/test_calls.py` starts `testing/ui/fake_telephony.py` (a stand-in for
PipeWire's `org.pipewire.Telephony`, driven by stdin: `gateway`, `ring <number>`, `remote_hangup`) on the
window's session bus and checks setup steps, answer, decline, sound here, dial and hang up; it saves
`call-*.png` (mute, keypad and two calls included). Mute uses the stand-in `testing/calls/wpctl`
(`TETHER_WPCTL`, state in `FAKE_WPCTL_STATE`). `cargo test -p tether calls` runs the daemon side against a
fake on a private dbus-daemon, with a fake notification server for the ringing pop-up's buttons.
`testing/ui/tray_e2e.sh` also answers, mutes and hangs up a call from the tray menu.
`python3 testing/calls/cli_e2e.py` drives `tether call` (status, pickup, mute, keys, decline, hang up, dial)
against the fake telephony on a private bus. `python3 testing/calls/missed_e2e.py` has the fake phone send a
missed call and checks the pop-up's Call back and Send a text buttons through a stand-in notification
server (`testing/calls/fake_notifications.py`); Call back must make the phone dial. Both need `tether` and
the `fake_phone` example built, and take `TETHER_UI_DIR`/`TETHER_PORT`.
Real Bluetooth isn't on this box: sound and the phone's side need the owner's laptop.

## Tray icon
`testing/ui/tray_e2e.sh` checks the D-Bus tray as on a Wayland KDE desktop (private session bus, no X display):
`sniwatcher.py --check` plays the desktop's tray, reads the tooltip, status, themed icon and the menu over
dbusmenu, clicks "Ring my phone" (the fake phone must receive `kdeconnect.findmyphone.request`), ticks the
pause, checks the launcher badge, and clicks "Quit Tether" (the service must exit).
`testing/ui/tray_xembed.sh` checks the X11 bar tray: the icon docks into `trayhost.py`, a right-click opens
the menu, Down Down Enter rings the phone, Escape and a click outside close it. It saves screenshots of the
bar and the open menu; look at them. Both take `TETHER_UI_DIR` and `TETHER_PORT` (and `WD_DISPLAY` for the
X one) so they can run next to other tests:
```sh
box heavy -- cargo build -p tether && box heavy -- cargo build -p tether-core --example fake_phone
TETHER_UI_DIR=/tmp/tw-tray TETHER_PORT=14840 testing/ui/tray_e2e.sh
TETHER_UI_DIR=/tmp/tw-tray TETHER_PORT=14840 WD_DISPLAY=:82 testing/ui/tray_xembed.sh
```
`testing/ui/tray_polybar.sh` does the same with a real polybar (`internal/tray`) and real `xdotool` clicks: left
click starts the window (a stand-in `tether-app` records it), middle click does nothing, right click opens the
menu, a second click on the icon, Escape and a click elsewhere close it. It skips when polybar is missing
(`sudo apt install polybar xdotool`); `WITH_I3=1` adds i3. The stand-in `trayhost.py` can't catch icons that
miss the button press, polybar can.
By hand: `testing/ui/trayhost.py :57` is a stand-in bar tray next to `run.sh start`; click the icon with
`drive.py :57 click 1230 30` (`rclick` for the menu). `sniwatcher.py` without `--check`, run with the
service's `DBUS_SESSION_BUS_ADDRESS` (from `/proc/<service pid>/environ`), prints the title and icon sizes and
calls Activate. `wd.sh` gives the window its own session bus and `XDG_CURRENT_DESKTOP=GNOME`, so Settings
shows the "no tray" note, which `test_window.py` checks.

## Window speed
`testing/ui/wd.sh testing/ui/perf_window.py` fills the window with 500 conversations and 1500 contacts and
times each kind of update, layout included; it fails if one incoming text takes over 50 ms. Run it after
changing how lists render (`swap`, `renderList`, `invalidate` in `ui/app.js`).
`testing/ui/wd.sh testing/ui/perf_messages.py` does the same for one conversation of 600 texts (a third
with links): opening it, an incoming text and scrolling up. Budgets: 120 ms to open, 50 ms per text.

## Messages: links and previews
`node --test testing/ui/links.test.js` checks link, email and phone-number detection (`linkify` in
`ui/messages.js`), no window needed. `box heavy -- cargo test -p tether linkpreview` checks the preview
fetcher against a stand-in web server on 127.0.0.1: private addresses refused before any request, redirects
checked and capped, reading stopped at the size cap, the cache. `testing/ui/wd.sh testing/ui/test_messages.py`
runs its own web server for the linked pages and checks the window: links shown as links, the number menu,
preview cards from a contact and from an unknown number, the setting, search, a text's menu
(mouse and keyboard), older texts asked for on scrolling up; it saves `messages-previews.png` and
`messages-previews-dark.png`.

## Idle cost and features
`testing/perf/measure.py` measures what the service costs at rest (memory, wakeups, threads, helper
runs) and, with `--window`, the window's start-up, memory and close; [performance.md](performance.md) has
the commands and the last numbers. `testing/ui/wd.sh testing/ui/test_features.py` checks Settings >
Features: turning Messages or Phone apps off removes their page, menu entries and Ctrl+K commands, and the
"Keep running in the background" switch; it saves `features.png` and `features-off.png`.
`cargo test -p tether --test features_e2e` checks the daemon side: features off are not advertised to the
phone, nothing is sent for them, their calls are refused, and `quit` stops the service for good.

## Stand-in phone + the window (UI)
`crates/tether-core/examples/fake_phone.rs` speaks the real protocol with made-up texts, contacts and
notifications (WhatsApp and Spotify with app icons as payloads); sent texts are echoed back and answered
after 4 s. It answers "Take a photo" at once with a JPEG (`FAKE_PHONE_DELAY=1` waits a second first, for
it and for picture-message attachments; `FAKE_PHONE_PHOTO=cancel` closes the camera instead); `FAKE_PHONE_OMIT_CAPABILITIES=kdeconnect.photo.request` acts as a current Android app without it.

```sh
box heavy -- cargo build -p tether -p tether-app && box heavy -- cargo build -p tether-core --example fake_phone
testing/ui/run.sh start            # or: start dark
testing/ui/run.sh accept           # first time only, pairs the fake phone
uv run --no-project --with pillow python testing/ui/shot.py :57 /path/to/shot.png
uv run --no-project --with python-xlib python testing/ui/drive.py :57 click 380 190 type "Hi" key Return
testing/ui/run.sh stop
```
Look at every screenshot you take. Unset `RUST_LOG` when calling `uv` (it changes uv's logging).
The window is 1200x780 at the top-left (no window manager); there is no drag-and-drop or resizing.

## Phone files (sftp)
`testing/phone-files/serve.sh WORKDIR DATA_HOME [PORT]` runs a user-level sshd that accepts the test
service's key and serves two screenshots; it prints the `FAKE_SFTP` value that makes `fake_phone` answer
`kdeconnect.sftp.request`. `wd.sh` starts it by itself once the service's key exists (from the second run
on) and checks Copy on the screenshot notification, the Files page (browse, create, rename, upload, save,
delete; the stand-in starts from a clean folder each run) and the Photos page.

## Updates (nothing published)
`testing/update/fake-release.sh DIR PORT [VERSION]` serves a stand-in GitHub release (latest.json, the
no-admin tarball built from the debug binaries with a marker line appended, SHA256SUMS). Set
`"update_url": "http://127.0.0.1:PORT/latest.json"` in the test config. Binaries under `target/` never
update, so copy them to a folder that mimics an install and point the UI script at it:
`CARGO_TARGET_DIR=/tmp/x testing/ui/run.sh start` with `/tmp/x/debug/{tether,tether-app,examples/fake_phone}`.
Then Ctrl+K, "Check for updates", Update, Restart Tether; `tail -c 40 /tmp/x/debug/tether` shows the marker.

## Phone apps (no phone needed)
`box heavy -- cargo test -p tether --test apps_e2e` runs the real daemon with the stand-ins below: code
pairing, the app list, one window per app, closing it, the error from a phone without virtual displays,
an Android 9 phone sharing the phone screen window, and missing or too-old helpers.

`testing/apps/adb` and `testing/apps/scrcpy` stand in for the real helpers; their state is files in
`$FAKE_APPS_DIR` and every call is logged to `calls.log`. Export before `run.sh start` (the window starts the
daemon, which inherits them):
```sh
export FAKE_APPS_DIR=/tmp/tether-ui-$USER/apps TETHER_ADB=$PWD/testing/apps/adb TETHER_SCRCPY=$PWD/testing/apps/scrcpy TETHER_SSH=$PWD/testing/apps/ssh
```
Act as the phone scanning the QR: decode it from a screenshot (`uv run --no-project --with zxing-cpp --with
pillow`), write `"<name> <password>" > $FAKE_APPS_DIR/scanned`. Pair-by-code accepts `123456`. The package
`com.example.broken` fails like an old phone. `echo 28 > $FAKE_APPS_DIR/sdk` makes the phone Android 9;
`echo 2.4 > $FAKE_APPS_DIR/version` makes scrcpy too old for app windows. `touch $FAKE_APPS_DIR/codeopen` acts as the phone showing its
pairing-code screen (the form then fills in the address). `TETHER_SCRCPY=` (empty) shows the helper-download screen.
Use the stand-ins here rather than the real adb: its server listens on localhost:5037, shared with everyone on the box.

## Tether Screen (no phone needed, or the Android emulator)
- Protocol and handshake: `cargo test -p tether-core screen` (HMAC vectors, the pairing link, framing,
  and the TLS handshake against `sim::screen::FakeScreen`: pairing, pinning, strangers refused).
- Daemon end to end: `box heavy -- cargo test -p tether --test screen_e2e`: the real daemon, the stand-in
  KDE Connect phone, `FakeScreen`, and `testing/screen/window` (a stand-in window that reads the frame feed
  with curl). Covers pairing by link, the app list, open, the window feed, input, Close, declined sharing,
  forgetting.
- Window: `testing/ui/wd.sh testing/ui/test_screen.py`. wd.sh starts the fake phone with
  `FAKE_SCREEN_PORT`, so it "taps" the pairing link like a person would. The Phone screen window is its own
  process, so the test checks it with `xdotool` and a screenshot of the virtual display.
- Real app on the emulator (this box has KVM): SDK in `~/android-sdk`, JDK 21 in `~/jdks/21`.
  ```sh
  export ANDROID_HOME=~/android-sdk JAVA_HOME=~/jdks/21 PATH=~/android-sdk/platform-tools:$PATH
  (cd android/tether-screen && ./gradlew assembleDebug)
  ~/android-sdk/emulator/emulator -avd ts34 -no-window -no-audio -gpu swiftshader_indirect -port 5580 &
  adb -s emulator-5580 install -r android/tether-screen/app/build/outputs/apk/debug/app-debug.apk
  adb -s emulator-5580 shell settings put secure enabled_accessibility_services app.tether.screen/app.tether.screen.ScreenService
  adb -s emulator-5580 forward tcp:17652 tcp:1765
  ```
  Run a daemon with `TETHER_SCREEN_ADDR=127.0.0.1:17652` and `"screen_companion": true`. The emulator has
  no KDE Connect, so write `screen.json` (`{"phone":"emulator","secret":"<64 hex>"}`) in the daemon's data
  folder and open the same link on the emulator: `adb shell am start -a android.intent.action.VIEW -d
  '"tetherscreen://pair?v=1&id=<device_id>&name=Test&fp=<sha256 of cert.der>&s=<secret>"'`, then tap Allow.
  "Start now" is at the lower right of the dialog. See gotchas.md before using `uiautomator`.
- The whole flow on the emulator, with the real window: `testing/ui/test_screen_emulator.py` (its
  docstring has the command). It resets the app, walks every setup screen on the phone and the
  computer, opens Settings from the computer, answers "Start", clicks and types in the Phone screen
  window, rotates, toggles airplane mode, kills the app's process, stops sharing, turns the phone
  while Android's sharing question is open, covers the question with an app and answers the new one,
  refuses sharing, and force-stops the app, with a screenshot of each step and the reconnect times.
  It works with the debug build and with a release build signed as below. Use
  `adb emu redir add tcp:PORT:1765` rather than `adb forward`: the forward goes through adbd and
  survives airplane mode, so it can't test a network change. An Android 16 AVD:
  `sdkmanager "system-images;android-36;default;x86_64"`, then `avdmanager create avd -n NAME -k
  "system-images;android-36;default;x86_64" -d pixel_6`.
- Release build of the app: `./gradlew assembleRelease` gives an unsigned APK without the CI secrets;
  sign it with the debug key (`apksigner sign --ks ~/.android/debug.keystore --ks-pass pass:android`)
  to install it on the emulator and check that R8 kept everything.

## Two-factor codes
See authenticator.md (Tests). In short: `cargo test -p tether-core otp`, `cargo test -p tether --test
screen_e2e two_factor`, `testing/ui/wd.sh testing/ui/test_codes.py`, and `./gradlew testDebugUnitTest` in
`android/tether-screen`. On the emulator the Tether Screen steps above apply without the accessibility
line; `adb shell pm grant app.tether.screen android.permission.POST_NOTIFICATIONS` so confirmations can
show. Codes screens block screenshots (FLAG_SECURE); in a debug build,
`adb shell "run-as app.tether.screen sh -c 'mkdir -p files && touch files/allow-screenshots'"` lifts that
for checking them by eye. `uiautomator` restarts the accessibility service, which drops the computer's
connection; don't run it while a request waits.

## GitHub Actions
System packages come from a cache (`.github/actions/apt`): the mirror once took 8 of the window job's 10 minutes.
The window job fills it, and a new runner image (about weekly) starts a new one. A push to main that has the same
files as its tested pull request skips the tests, unless Cargo.lock changed: that run refills the build cache.

## Window pages: Files, Contacts, Keyboard, Devices
`test_window.py` covers each and checks that 720 and 1000 px wide windows don't scroll sideways. Unless
`WD_SHOTS=0`, it writes light and dark screenshots of each page and the narrow layouts to
`$TETHER_SHOTS` (default: `shots/` next to the test's config folder); the README's pictures in
`docs/screenshots/` come from there. `wd.sh` starts its own daemon and points the fake phone at the port it
got (so other daemons on 1716-1718 don't matter), and sets
`FAKE_MOUSEPAD_LOG`: every `kdeconnect.mousepad.request` the fake phone receives is appended there as JSON
and answered with an `isAck` echo. Run one `wd.sh` at a time per `TETHER_UI_DIR` and display.

## Desktop media and sharing
`uv run testing/media/e2e.py` (or `python3 testing/media/e2e.py`, which re-runs itself through `uv`; the
Python packages it needs are listed in the script's header) starts its own session bus, a desktop
player/notification server (`testing/media/standin.py`) and the real fake phone. Build `tether`, `tether-app`
and the `fake_phone` example first; `CARGO_TARGET_DIR` defaults to `./target`, `MEDIA_DISPLAY` to `:72`.
If the stand-in can't start, the run stops with its log instead of waiting. It checks MPRIS list/metadata,
commands, property signals, art payload, call pause/resume, notification forwarding/dismissal and
shared files/URLs/text. It prints its temporary artifact folder. `FAKE_PHONE_CONTROL` enables an opt-in
fake-phone test inbox: numbered JSON packets, optional top-level `testPayloadPath`; received packets
are appended to `received.jsonl` and payloads saved as `payload.bin`. No real phone data is used.

It also covers the app blocklist, that mirrored phone notifications are not sent back, and the
"pause when talking" + "mute instead" call modes. `testing/media/window.sh [shot.png]` runs the window
checks (received-files list with Open / Show in folder and progress, the new Settings rows, Ctrl+K "Send
text or link") on its own display (`:72`), its own daemon port and `TETHER_UI_DIR`, so it works while another
daemon owns UDP/TCP 1716 and other tauri-drivers run (`WD_PORT`, `MEDIA_DISPLAY` override the defaults).
`xdg-open` is faked by a script in the e2e's PATH; clicking Open / Show in folder on the desktop
notification itself (needs a notification server that emits ActionInvoked) is not automated.
## Computer controls (stand-in phone)

With `CARGO_TARGET_DIR` pointing at your private target directory:

```sh
box heavy -- cargo build -p tether -p tether-app
box heavy -- cargo build -p tether-core --example fake_phone
uv run testing/computer/test_computer.py   # or python3 testing/computer/test_computer.py
```

The test owns Xvfb :71 (`WD_DISPLAY`) if unused, a private daemon under `/tmp/tw-computer/protocol`, and a paired TLS
stand-in phone. It checks configured command execution, XTest pointer movement/presenter, keyboard
acknowledgements (including Unicode), helper-based lock/volume, ring toggling/stop, and all permission
switches. Mock loginctl/pactl/sound helpers are prepended to PATH. `FAKE_COMPUTER_DIR` on fake_phone
opts into append-only send.jsonl / received.jsonl packet control, isolated from normal demo behaviour.
The real-window `test_window.py` also checks adding, editing and removing a command.

`wd.sh` takes `TETHER_SKIP_PHONE=1` to start no stand-in phone, and `TETHER_PHONE_ADDRESS` to point it at
another daemon.

Looks: with the window running under Xvfb and the stand-in phone paired to that daemon, append
`{"id":1,"type":"kdeconnect.findmyphone.request","body":{}}` to `$FAKE_COMPUTER_DIR/send.jsonl` to show the
"finding this computer" card (Stop ends it), then `testing/ui/shot.py` as usual. Check Settings > "What your
phone can do on this computer" and "Commands your phone can run" the same way.

## Scriptable protocol peer and daemon integration tests

`cargo test --workspace` includes `crates/tether/tests/protocol_e2e.rs`: real daemon processes with
independent `/tmp/ts-*` XDG directories, random `TETHER_PORT` TCP/UDP ports, real TLS and real payload
sockets. No physical phone, display, D-Bus session, or Docker is required. Each daemon is killed and
reaped even when a test fails. Clipboard sync and desktop notification popups are disabled; incoming
clipboard content is asserted through API events. Production timeout defaults (30 s pairing timeout, 10 s
handshake timeout, 1.5 s restart wait, 3 s fresh-link wait) are locked by unit tests in `tether-core`; the
integration tests shorten them via test-only `TETHER_TEST_*` env vars (honored only when `TETHER_PORT` is
set) so `protocol_e2e` finishes in ~2 s instead of 31 s. Run just it with:

```sh
box heavy -- cargo test -p tether --test protocol_e2e -- --nocapture
```

On another machine omit `box heavy --`. `TETHER_PORT` must be a nonzero u16;
when set the daemon binds that exact TCP and UDP port, with no silent fallback. Normal installations
retain the standard ports. Discovery still accepts only protocol-standard advertised peer TCP ports.
The simulator temporarily uses a free loopback listener in 1717–1738 for discovery and the standard
1739–1764 payload range. Tests run concurrently without binding the host's standard discovery port.

Coverage: identity, UDP identity delivery and `connect` announcements, pairing in both directions,
rejection, expiration, unpair, ignoring untrusted traffic, certificate pin changes, ping, battery/signal,
notification list/reply/action/dismiss/icons, SMS threads/thread/send/attachment download, contacts,
clipboard API in both directions, share text/URL/files in both directions, ringing/mute, phone MPRIS
controls/album art, and dropped-link reconnect. UDP identity delivery is unicast to loopback because
broadcast does not loop back on some hosts; actual Wi-Fi discovery still needs a network compatibility
check. SFTP starts `testing/phone-files/serve.sh` and checks listing/download when user-level `sshd` and
`sftp` work; otherwise it prints a clear `SKIP` with the reason (`--nocapture` shows it). Hardware clipboard
ownership and Android permissions are covered separately above. New feature branches should add cases
for their new API methods when merged.

The old screenshot command and seeded responses still work:

```sh
cargo run -p tether-core --example fake_phone -- 127.0.0.1:1716 /tmp/phone /tmp/phone-control.sock
```

The optional third argument opens a Unix socket. Connect using a JSON-lines client (e.g. `socat -
UNIX-CONNECT:/tmp/phone-control.sock`). Each command gets `{"result":...}` or `{"error":"..."}`:

```json
{"command":"send","packet":{"type":"kdeconnect.battery","body":{"currentCharge":42,"isCharging":true}}}
{"command":"send_payload","packet":{"type":"kdeconnect.share.request","body":{"filename":"hello.txt"}},"bytes":[72,105]}
{"command":"wait_for","type":"kdeconnect.ping","match":{},"after":0,"timeout":5000}
{"command":"received"}
{"command":"pair"}
{"command":"accept"}
{"command":"reject"}
{"command":"unpair"}
{"command":"disconnect"}
{"command":"reconnect"}
```

`timeout` is milliseconds; `after` is a zero-based history offset. `match` compares body keys exactly
(a shallow subset). `received` keeps history across reconnects and returns `packet`, `payload` (byte
array), and `payload_error`. `identity`, `connect {address}`, and `discover {address}` are also supported.
Use a fresh directory to reset device identity/certificate and pairing. Socket paths must be short.
The screenshot wrapper automatically redials; use the Rust API for deterministic disconnect tests.

To add a case, copy `plugins_and_payloads` and use `tests/support/mod.rs`:

```rust,ignore
let api = start_daemon().await?;
let sim = api.paired().await?;
let after = sim.received().len();
api.device_call(&sim, "ring", json!({})).await?;
sim.wait_for("kdeconnect.findmyphone.request", json!({}), after, WAIT).await?;
sim.send(Packet::new("kdeconnect.battery", json!({"currentCharge":42}))).await?;
api.until("device_data", json!({"device":sim.identity().device_id}),
    |data| data["battery"]["charge"] == 42).await?;
```

`Simulator` lives in `tether_core::sim`; Android-style seeded request handlers live separately in
`sim/scenario.rs`, so new plugins can add responses without changing connection/control code.
Prefer `until`/`wait_for` with an observable assertion over fixed sleeps. Snapshot `received().len()`
before a command so old packets cannot satisfy a new assertion. Every API call has a deadline.

CI (`.github/workflows/ci.yml`) runs only when Rust, UI, test or Cargo files change (docs-only and
Android-only PRs skip it). The `rust` job checks formatting, all-target clippy and `cargo nextest` on
`tether-core` and `tether` (plus `testing/ui/links.test.js`) without installing GTK/WebKitGTK. The `window`
job (required) installs tauri-driver/WebKitWebDriver, clippy-checks `tether-app`, builds `tether`,
`tether-app` and `fake_phone` in one command, and runs `testing/ui/ci_window.sh`, which pairs the stand-in
phone once and runs all 8 WebDriver suites and the 5 stand-in scripts in parallel across 4 isolated workers;
its logs are uploaded on failure.
The X tray scripts, `media/window.sh` and the Docker interop run stay manual (a bar or window each, Docker).

The simulator keeps the phone's rule for a new connection while it still holds a link (kdeconnect-android
`LanLinkProvider.kt` `addOrUpdateLink`): within 300 ms of the old one ending, or while it hasn't noticed the
end, the new connection only replaces the socket and it doesn't greet (no battery or signal); after
`disconnect()` or a longer gap it greets again. `miss_next_close()` makes it miss the daemon closing the link
(a computer that lost power), `answer_announcements(udp)` dials the daemon on each UDP announcement (put the
socket's address in the daemon's `addresses`), and `Daemon::restart()` restarts the service on the same
folders and port. `edge_e2e::restart_gets_battery_and_signal_again` uses all three.

Readiness: `Simulator::with_capabilities(dir, incoming, outgoing)` supplies phone-perspective capability lists. `FAKE_PHONE_OMIT_CAPABILITIES=kdeconnect.sms.messages` removes comma-separated types in the demo peer. The protocol integration suite checks missing SMS through both APIs. `test_window.py` checks the checklist and shared missing-capability hints and saves `readiness.png` / `readiness-dark.png` with `d.save_screenshot`. Use `WD_DISPLAY`, `WD_PORT`, `TETHER_UI_DIR`, and `TETHER_SHOTS` for isolation. Android plugin switches and permissions still need a real phone check.
mDNS codec and malformed-packet coverage lives in `tether_core::mdns`.
`protocol_e2e` additionally queries the real daemon's DNS-SD responder, advertises a simulator over
mDNS alone, and pairs it over TLS. Other daemon fixtures disable mDNS to keep discovery isolated.
The suite also holds eight silent TCP clients through their ten-second expiry, verifies the ninth is
closed, then connects a real simulator; oversized API requests must close only their own API socket.
Physical Android/Avahi coexistence and discovery on real Wi-Fi still need a device/network check.

## Real KDE Connect interop
`testing/kdeconnect-peer/interop.py` runs Tether against upstream kdeconnectd 26.08.2, both in containers on
a private Docker network, and checks discovery, manual connect, pairing (accept, reject and 30 s timeout from
each side, unpair from each side, re-pair, verification key equal on both), the plugins the peer loads for
Tether, ping, share text/URL/files (empty, non-ASCII name, 5 MiB, both ways, checksummed), clipboard,
find my phone, battery, run command, media control both ways, desktop notifications both ways without echo,
sftp refusal, and reconnecting after the peer restarts, Tether restarts and a 20 s network drop. README
"Automated interop run" in that folder has the commands and what each log holds.
```sh
box heavy -- cargo build -p tether -p tether-app
testing/kdeconnect-peer/interop.py --build     # later runs without --build; --quick skips the slow ones
```
It exits 1 if any scenario fails; `findings.json` in the log folder lists log lines that point at protocol
mismatches even when every scenario passed.

## Stock KDE Connect on the emulator
The real Android app against a test daemon, for link and plugin behaviour the simulator can't prove. F-Droid
builds `org.kde.kdeconnect_tp` from source; check the download's SHA-256 against F-Droid's `index-v2.json`
and its `.asc` against F-Droid's key (37D2C98789D8311948394E3E41E7044E1DBA2E89) before installing.
```sh
A="adb -s emulator-5590"   # always name the emulator: a real phone may be attached too
~/android-sdk/emulator/emulator -avd ts34 -read-only -no-window -no-audio -gpu swiftshader_indirect -port 5590 -no-snapshot &
$A install -r org.kde.kdeconnect_tp_13706.apk
for p in POST_NOTIFICATIONS READ_PHONE_STATE READ_CONTACTS; do $A shell pm grant org.kde.kdeconnect_tp android.permission.$p; done
$A shell settings put secure enabled_notification_listeners org.kde.kdeconnect_tp/org.kde.kdeconnect.plugins.notifications.NotificationReceiver
$A emu redir add udp:1716:1716   # our announcements reach the phone; it sees them from 10.0.2.2
$A forward tcp:1716 tcp:1716     # our redials reach the phone's listener
$A shell cmd notification post -t "Test title" testtag "Test body"   # a notification to mirror
```
Run the daemon with its own `XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_RUNTIME_DIR`, `TETHER_BIND=127.0.0.1`
(no LAN broadcast, no mDNS), `TETHER_PORT` in 1716..1764 but not 1716 (the phone dials 10.0.2.2:port, which is
the host's loopback), and `"addresses":["127.0.0.1:1716"]` in config.json. Pair with `tether pair` and tap
Accept in the app (`$A shell uiautomator dump` gives the button's bounds for `input tap`). `adb logcat` shows
the app's link decisions: `Creating a new link` (plugins start, battery and signal sent) versus `Reusing same
link` (socket swapped, nothing sent). The emulator's TLS handshake takes ~500 ms, so after a plain restart the
phone has always let go first; to make it reuse the link, `kill -STOP` the running daemon, start a second one on
a copy of its data folder (same identity) and another port and runtime folder, then `kill -KILL` the first.

## Agents (`tether mcp`)

```sh
box heavy -- cargo test -p tether --test mcp_e2e -- --nocapture
testing/ui/wd.sh testing/ui/test_agents.py      # the Settings > Agents tab, screenshots in shots/
```

`mcp_e2e` starts a daemon with the simulated phone and no session bus (so the Allow/Deny pop-up can't
show and asking counts as Deny), drives `tether mcp` over stdin/stdout, and checks the handshake, the tool
list and annotations, reading, a text refused by "Send texts", then by the pop-up, then sent with asking
off, that neither the activity file nor the log holds the text, and that an agent's socket connection
can't call `settings_set`. A second case runs `tether mcp` with no service. The real pop-up (Allow on a
notification server) is not automated; check it on a desktop.
