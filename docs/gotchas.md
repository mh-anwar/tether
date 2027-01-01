# Gotchas

Traps that already cost time. Add new ones here with the symptom first.

## Building
- **`The system library glib-2.0 required by crate glib-sys was not found` (NixOS)**: the GTK and WebKit
  headers aren't on the default `pkg-config` path there. Build inside the repo's `shell.nix`:
  `nix-shell --run 'box heavy -- cargo build -p tether -p tether-app'`. It also puts `WebKitWebDriver`,
  `Xvfb` and `xdotool` on `PATH` for `testing/ui/wd.sh` (2026-12-22, after the box moved to NixOS).
- **5-minute rebuild for no reason**: building `-p tether` and `-p tether-app` in separate commands changes
  dependency features, so everything recompiles. Always build them together.
- **Window tests start without a phone**. Include both target selectors in the build, e.g.
  `cargo build -p tether -p tether-app -p tether-core --bins --example fake_phone`. The example
  selector alone leaves the binaries stale. Use the same `CARGO_TARGET_DIR` for the build and test.
- **WebDriver clicks miss buttons farther down the window**. WebKitGTK under Xvfb can use 100 DPI
  while WebDriver coordinates assume 96. Set Xvfb to 96 DPI in both launchers. Changing individual
  click offsets masks the problem and breaks other displays.
- **Tests or binaries don't have your change (worktrees sharing one `target/`)**: `cargo test` says
  "Finished" in a fraction of a second and runs old tests. Another checkout built the same crate since,
  and cargo's fingerprint looks at that checkout's files. `touch` the files you changed (for the window,
  also `ui/*` and `crates/tether-app/src/main.rs`) before building, and copy the binaries away before a
  long window test so another thread's build can't replace them mid-run.
- **A test or check fails on code that is plainly there ("could not find `screen` in `tether_core`")**:
  another checkout rebuilt the shared crate from its own sources in the middle of yours. When two
  sessions work on different branches at once, give this worktree its own `CARGO_TARGET_DIR` (a full
  build is ~15 minutes with `-j 2`).
- **`target/` size**: ~3.3 GB with the window app. `cargo clean` past ~15 GB.

## Flatpak
- **No tray icon in the Flatpak**: the D-Bus proxy lets the app own only names under its own id, so
  `org.kde.StatusNotifierItem-<pid>-1` fails. Inside the sandbox the item uses
  `io.github.mh_anwar.Tether.StatusNotifierItem-<pid>-1` (`tray.rs`).
- **Sending notifications to the phone does nothing in the Flatpak**: `BecomeMonitor` and eavesdropping
  are refused by the D-Bus proxy, so the option is hidden there.
- **Autostart looks off inside the sandbox although it's on**: the portal writes the entry on the host,
  invisible to the app; `config/tether/autostart-portal` is the record.

- **Release build fails at "Updating org.gnome.Sdk" with `Invalid cross-device link`, then a segfault in
  `xvfb-run`**: Flathub published a newer SDK than the builder image holds, and ostree can't rename the
  image's lower overlay layer. The `flatpak` job's "Make the runtimes updatable" step copies
  `/var/lib/flatpak` into the writable layer first; keep it (2026-12-06).
- **Store screenshots taken here show strangers' devices**: the Devices page lists real KDE Connect devices
  on this box's network. Filter `state.devices` to the stand-in phone before saving, and hide the port
  warning banner (`state.me.discoveryListening`), which only shows because other peers run here.
- **`flatpak-builder-lint repo` says `appstream-missing-screenshots`** although the metainfo lists them: the
  URLs point at `main` and the pictures aren't there yet (a branch build). `appstream-external-screenshot-url`
  and `appstream-screenshots-not-mirrored-in-ostree` are expected outside Flathub's own build, which
  mirrors screenshots to dl.flathub.org.

## Testing
- **`run.sh start` says Xvfb runs but the window can't open the display**: `pgrep -f "Xvfb :57"` also
  matches your own shell when the command line you ran contains that text. Don't mention it in the same
  command.
- **A test that starts a stand-in with `uv run` hangs at the end**: killing the `uv` process leaves its
  Python child running with the test's pipes open, and asyncio's `wait()` waits for the pipes too.
  Close the stand-in's stdin so it exits by itself (fake_telephony.py stops at end of input), and only
  kill on a timeout.
- **A stand-in daemon from a script that was killed keeps its port**: the next run says `Address already
  in use`. Find it by its environment (`/proc/<pid>/environ` has the test's `XDG_DATA_HOME`) and kill
  that PID; never `pkill -f` a pattern your own shell's command line contains.
- **A test daemon's log lines turn up in your own `~/.local/state/tether/tether.log`**: the daemon logs
  to `$XDG_STATE_HOME/tether/tether.log` as well as stderr. Give every stand-in daemon its own
  `XDG_STATE_HOME` next to its other XDG folders (tests/support does).
- **A raw API client waits forever on a bad request**: it doesn't any more; a line that isn't a JSON
  object with a string `method` gets `{"id": <its id or null>, "error": ...}`. A client must still skip
  `{"event": ...}` lines and replies to other ids on the same connection.
- **A window check fails now and then with `StaleElementReference` or `ElementClickIntercepted`**: the window
  redraws a region on every event (notifications, battery, the phone reconnecting), so an element found a
  moment ago is gone, and a toast can sit over a button. `test_window.py`'s `wait` retries both; hold no
  element across steps. Read text and state in one `execute_script` call, and find-and-click inside one
  retried function (`click()`, `open_reply`).
- **A test run sees, or is joined by, a real KDE Connect device on the LAN** (an unpaired "Ix" showed up
  in window tests; Docker containers reached the host's test service over the bridge): test daemons
  listened on every interface and broadcast. Every test daemon now sets `TETHER_BIND=127.0.0.1`, which
  binds TCP, UDP and payload ports to that address and turns off broadcast and mDNS (see
  docs/testing.md, window tests, "Hermetic runs"). A new test script that starts a daemon must set it too.
- **Interop `share_files`: files sent to kdeconnectd never land in Downloads (not even the empty one)**: an
  empty file sent with a payload port (`payloadTransferInfo`) makes kdeconnect-kde connect and wait for bytes
  that never come; its share plugin queues files one at a time, so everything behind the empty file waits
  forever. Not a KIO problem in the image. Send no transfer info when the size is 0 (kdeconnect-android and
  kdeconnect-kde do the same; `hasPayload` is `payloadSize != 0`). The peer image also creates
  `~/Downloads` itself, since a container has no desktop to make it.
- **The window kept the letter badge although the icon was on disk**, or a text scheduled for "now" stayed in
  the thread as "Sends today": the window mixed a snapshot with the events that arrived while it was on its
  way. `loadDevice()` replaced the notification list with a snapshot older than an icon event (the window
  now re-applies notification changes that arrived during the load), the service emitted an icon update
  that overtook the notification's own update (events are now sent while the device lock is held), and the
  schedule dialog added its own copy of a text the service had already sent (it asks for the list now).
  Rule: when the UI applies a reply and events about the same thing, the service's current state wins.
- **`mdns_discovery_uses_tls_and_pairing` times out on this box**: another process holds UDP 5353 (an `adb`
  server started with mDNS, avahi, a second Tether) and answers or swallows the query. Every socket on 5353
  uses SO_REUSEPORT, so the kernel hands a unicast datagram to one of them by its source port: the same port
  always misses. The test and `Simulator::discover_mdns` now send each try from a fresh port and wait for
  this daemon's own answer; if it still fails here, `ss -ulpn | grep 5353` shows who holds the port.
- **`phone_cancels_mid_request_then_pairs` (and any test that re-pairs right after `paired()`) failed one run
  in eight**: the simulator's greeting (battery, player list, the track, the cover) was still arriving after
  the test asked to pair again, and a packet from a device that isn't paired cancels its pairing request
  (as upstream). `paired()` now waits until the whole greeting has been answered.
- **`announcement_from_a_connected_phone_redials` said "The phone isn't connected" one run in five under
  load**: on an announcement from a connected phone the daemon drops the old link before the new dial is
  registered, and a ping in that gap fails. Tests that ping right after a link change ping until one lands.

## This box
- **Phones/daemons don't find each other locally**: broadcast UDP doesn't loop back on this host. Use
  `tether connect 127.0.0.1`.
- **"path must be shorter than SUN_LEN"**: the Unix socket path is over ~100 characters; use a short
  `XDG_RUNTIME_DIR` (the scratchpad path is too long).
- **Docker peer can't send files to the host**: rootless Docker can't connect back to host ports. Test
  payloads container-to-container.
- **Two daemons running**: killing `dbus-run-session` leaves the `tether-app` child alive, and it restarts its
  own daemon. Kill the recorded app pid (`testing/ui/run.sh stop` does). The daemon lock now prevents a
  second daemon anyway.
- **Text in a typewriter font**: only Liberation fonts are installed and `system-ui` resolved to the mono face;
  the CSS lists named sans fonts before `system-ui`.

- **Binaries from this box fail on the laptop** ("GLIBC_2.4x not found"): build releases in CI on Ubuntu
  22.04 rather than shipping `target/` from here.
- **`ldconfig: not found` in scripts**: it's in /sbin, often not on a user's PATH.
- **Clipboard sync silent under systemd**: the user manager may lack `DISPLAY`; clipsync guesses `:0` and
  `wayland-0`. GNOME Wayland has no data-control protocol, so background clipboard reads can't work there.
- **X11 clipboard empty after a test tool exits**: no clipboard manager on Xvfb; the owner leaving clears it.
  `testing/ui/clip.py :N get|set` reads and sets it.

## Protocol (details in protocol.md)
- The phone speaks TLS 1.2 only; the side that opened TCP is the TLS **server**.
- `pair:true` to a phone that thinks it's paired makes it **unpair**; a re-request with a timestamp after a
  reset must be treated as a new request.
- **Device vanishes right after `tether connect` between two Tethers**: both sides dialed at once and each
  kept a different socket ("last link wins", same as upstream lanlinkprovider.cpp `addLink` and Android
  `addOrUpdateLink`, no id tie-break). Paired devices redial on the next tick; unpaired ones reappear at the
  next announcement. Run `connect` again.
- Telephony `isCancel` is the string `"true"`; there is no request packet for battery or signal.
- Sharing UDP 1716 with KDE Connect/Valent (SO_REUSEADDR) splits the phone's announcements; bind exclusively.
- **Phone shows connected for minutes after it left Wi-Fi**: TCP keepalive only probes an idle socket; once we
  sent something the phone never acknowledged, Linux retransmits for ~15 min. Link sockets set
  `TCP_USER_TIMEOUT` (30 s), as upstream does (60 s).
- **Contact names with accents or non-Latin letters show as `=E5=BC=A0`**: Android exports contacts as vCard 2.1
  with `ENCODING=QUOTED-PRINTABLE` and `=` soft line breaks; decode before reading FN (`plugins/contacts.rs`).
- **Laptop clipboard replaced by old phone text on every reconnect**: `kdeconnect.clipboard.connect` carries a
  timestamp; a connect packet older than our own last change (or 0) must be ignored, as both upstream sides do.
- **Phone notification echoed back to the phone**: mirrored pop-ups carry `x-kdeconnect-source-device`; any
  notification forwarder (ours, KDE Connect, GSConnect, Valent) must skip that hint.
- **Pop-up buttons do nothing on KDE Plasma**: Plasma sends ActionInvoked/NotificationReplied only to the D-Bus
  connection that created the notification, so pop-ups with buttons go over one long-lived connection.
- **After a service restart or update the phone reconnects at once but shows no battery or signal for
  minutes**: the new connection reached the phone within the 300 ms it keeps a dead link waiting for a
  replacement (or before it noticed the old one end), so it swapped the socket and kept its plugins running;
  battery and signal are only sent when a plugin starts or the value changes, and there's no request
  packet. Wait before the first announcement after start, and close the link once if no battery comes, so
  the phone lets go and starts over (protocol.md 8, "A replaced link"). On the emulator the phone's TLS
  handshake takes ~500 ms, longer than the window, so a plain restart there doesn't show it: freeze the old
  daemon instead (testing.md, "Stock KDE Connect on the emulator").
- **Phone reconnects only half a minute after its Wi-Fi came back**: we used to ignore UDP announcements from
  devices with a link, but that link is already dead on the phone's side. Upstream dials on every announcement.
- **An empty file from a KDE desktop never arrives**: KDE's `hasPayload` is `payloadSize != 0`, so an empty
  file is a share.request with a filename and no payload info at all. Save it as an empty file.
- **Sending files to a KDE desktop fails with "doesn't support this"**: KDE 26.08 doesn't list
  `kdeconnect.share.request.update` in its incoming capabilities; it's only a progress hint, so skip it.
- **A picture message "sends" but never arrives**: the phone sends attachment bytes exactly as given and
  fails silently over the carrier's MMS limit (300 KB by default, ~1 MB on big carriers). Shrink on the
  computer (`crates/tether/src/mms.rs`); nothing comes back to say it failed, only a missing echo.

## Window
- **Copied text vanishes on X11**: the clipboard owner must stay alive; keep one `arboard::Clipboard`.
- **Page stuck on "Starting Tether"**: the "connected" event can fire before the page listens; the page also
  polls `identity` every 1.5 s until connected.

## Window tests
- **A link preview never appears in a window test**: the service refuses loopback addresses. `wd.sh` sets
  `TETHER_PREVIEW_ALLOW_LOOPBACK=1` for its own service; a daemon started another way (run.sh) needs it too.
- **A new `const` in `ui/messages.js` breaks the whole window**: the page's scripts share one global scope, so
  a name declared in two of them is a SyntaxError and the later script never runs. Check with
  `grep -ohE "^(const|let|function) \w+" ui/*.js | sort | uniq -d`.
- **WebDriver package not found**: on Debian/Ubuntu it's `webkitgtk-webdriver`, not `webkit2gtk-driver`.
- **Apps page shows "Reconnecting" in a test**: an earlier run left `$XDG_DATA_HOME/tether/apps-paired`;
  `wd.sh` removes it, `run.sh` doesn't.
- **A window test says a new page's function doesn't exist ("Can't find variable")**: `tether-app` embeds
  `ui/` when it compiles, and with a target folder copied from another checkout cargo kept the old binary.
  `touch crates/tether-app/build.rs` before building.
- **One window check fails, then a run of later ones time out on `click("Settings")` with the view stuck on
  "messages"**: the first failure left a dialog open (the photo viewer, say) and its backdrop takes every
  later click. `check()` now closes dialogs, menus and the drawer after a failure; read the first failure.
- **A waiting message ("Take the photo on ...") is never seen**: the stand-in phone answers at once unless
  `FAKE_PHONE_DELAY=1`, so the text is replaced before WebDriver's next poll. Record it with a
  `MutationObserver` set up before the click, as `take_photo` does.

## Updates
- **Restart after an update starts nothing**: once a running binary's file is replaced, Linux reports its
  path as `<path> (deleted)`; strip that suffix before re-running it (`update::exe_path`, `relaunch`).
- **Restart starts the old version from an AppImage**: the window's own binary lives in the old AppImage's
  mount; re-run `$APPIMAGE`, the file that was replaced.
- **An update overwrites some other AppImage, or start-at-login runs it**: every program started from
  inside any AppImage (a terminal in an editor shipped as one) inherits `APPIMAGE`. Trust it only when
  our own binary sits inside `$APPDIR`, that AppImage's mount (`update::own_appimage`).
- **Restart after a failed update starts a new service next to an old window**: copying the two
  binaries one by one could fail between them (a full disk). Both are copied in first, then renamed.

## Window
- **Window freezes while texts arrive**: every phone update used to redraw whole lists at once. Updates now
  call `invalidate(part)` and are drawn once per frame; `swap` leaves nodes that are already in place;
  the conversation list reuses rows and draws 80 at a time. Calling `renderList()` straight from an event
  handler brings the freeze back. `nameFor` uses an index; don't search `state.contacts` per row.
- **A dialog ignores Escape, lets Tab out, or leaves focus on nothing when closed**: it was built by hand
  in `#palette-root`. Open every pop-up with `openModal(box)` and close it with `closeModal()`; they
  handle Escape, a click outside, Tab wrapping and giving focus back to the opener.
- **Something typed vanishes when a notification or the phone's connection changes**: the region was
  rebuilt with fresh nodes. Keep the typed text in state (`replies`, the composer draft in
  `renderThreadPane`) or give the field a `data-key` so `swap` carries it over.
- **Phone text shows the wrong way round or runs out of its card**: give elements holding names,
  texts or notifications from the phone `dir: 'auto'`, and wrap or ellipsize them in CSS.
- **The window scrolls sideways and the call card's right edge is cut off at about 1200 px wide**: the
  four columns' minimums (232 + 300 + 360 + 320 = 1212 px) were wider than the breakpoint where the
  notification panel starts floating (1180 px). The conversation column's minimum is now 320 px with the
  panel open (1172 px in all). Keep that sum under the breakpoint when a column's default grows; moving
  the breakpoint instead makes the panel float over the 1200 px test window and block its clicks.

## Tray
- **No tray icon on GNOME**: GNOME has no tray without the "AppIndicator and KStatusNotifierItem Support"
  extension. With it the icon appears within 10 s (the service looks for the watcher on that interval).
  Without it, Settings shows a note once and the unread count still goes on the dock icon (Dash to Dock,
  Ubuntu's dock).
- **Unread badge missing on KDE or GNOME panels**: a host that finds `IconName` ignores the pixmaps, and the
  badge only exists as pixels. Keep `IconName` empty while there are unread texts.
- **A symbolic tray icon turns into solid blocks on GNOME**: GTK fills every shape of a `-symbolic` icon, so
  outlines drawn with `stroke` fill in. Draw the symbolic SVG with filled paths only (even-odd holes).
- **"..." shows as a box in the i3bar/polybar menu**: the core X font "fixed" is often Latin-1 only. The
  XEmbed menu swaps the ellipsis for three dots when the font has no characters past 255.
- **Icon with a black square on a transparent bar**: a tray that draws with transparency must publish
  `_NET_SYSTEM_TRAY_VISUAL` (a 32-bit visual); without it the icon is mixed with the bar colour read
  from the screen, which a compositor can get wrong.
- **Tray icon shows in polybar but clicking it does nothing**: polybar selects only `ButtonPress` on its
  bar window, and a press goes to the deepest window that selects it. An icon that selects only
  `ButtonRelease` never gets the press, the bar takes the implicit pointer grab, and the release is
  lost. Select both on the icon window and act on a release that follows our own press
  (`xembed.rs`, `dock`). The stand-in tray (`trayhost.py`) does not show this; `testing/ui/tray_polybar.sh`
  runs the real polybar. Also: `xdotool search --class` matches the second WM_CLASS field ("Tether",
  also the menu), use `--classname`.

## Phone files
- **Copy/Save on a screenshot says the phone didn't share its files**: the phone's "Filesystem expose"
  plugin is off or lacks storage permission, so it never answers `kdeconnect.sftp.request` (no error
  packet). On the phone: KDE Connect, this computer, Plugin settings, Filesystem expose.
- **Photos previews are slow on the first visit**: the phone has no small versions to hand out, so each
  preview downloads the whole photo once (several MB). They are kept afterwards. HEIC photos and videos
  are not listed (no decoder).
- **No "Take a photo" in Ctrl+K or on the Photos page**: current KDE Connect Android releases dropped their
  photo plugin, so the phone doesn't list `kdeconnect.photo.request` and Tether hides the command. Older
  releases (and forks that kept it) show it.
- **Screenshot buttons only in English**: notifications are matched on the word "screenshot" in the app
  name, title or text; other languages miss them.
- **Photos page shows no previews at all after a picture was deleted on the phone**: sftp keeps going
  after a failed `get`, but any line on stderr failed the whole batch. `thumbs` now treats a
  "Phone files:" error as per-picture; a refused login is checked first (exit status, empty output), so
  it still gets the retry with a fresh password in `sftp`.

## Daemon
- **The service stalls after days: settings don't save, pop-ups stop, caches stop writing**: every
  pop-up with buttons waited with `wait_for_action` inside `spawn_blocking`, holding a thread until the
  pop-up closed. GNOME keeps expired pop-ups in its list without `NotificationClosed`, so they piled up
  toward tokio's 512 blocking threads. Use `notify::show_and_wait` (async, capped, can close the pop-up).
- **A `zbus::MessageStream` item is `Err`**: in zbus 6 that is a socket error; the connection is closed
  and the stream ends right after. Treating it as the end is correct; skipping it changes nothing.
- **A window stops reacting to the tray (Open, Quit) and to calls**: a broadcast receiver that sees
  `Lagged` is still usable. Loop on `recv()` and carry on after `Lagged` (`api::forward_broadcast`);
  `while let Ok(..) = rx.recv()` ends at the first burst.

## Phone apps (adb)
- **An SSH forward still works after the `ssh` that made it was stopped**: with `ControlMaster auto` the
  shared process owns the forward. The debug link passes `-S none -o ControlMaster=no`.
- **adb says "daemon started" and lists no phone when pointed at a dead `ADB_SERVER_SOCKET`**: for a local
  socket it starts an empty server on that path. `tether-adb` checks the link is up before running adb.
- **QR pairing never finds the phone**: adb (37, from the scrcpy bundle) finds phones over multicast DNS
  (Openscreen, on by default; `ADB_MDNS_OPENSCREEN=0` switches to the system's Bonjour). A firewall that
  drops UDP 5353 hides the phone. Tether now also asks the phone directly (unicast to its port 5353).
  First check: `tether apps doctor` (helper versions, `adb mdns check`, what adb heard, what the phone
  answered directly, the KDE Connect phone IP).
- **`adb pair` code in arguments**: visible to other users in /proc; we pass it on stdin (adb reads it
  when the argument is left out, `client/commandline.cpp`).

- **Phone stuck on "Pairing device" after scanning the phone-apps QR code**: the phone did scan and is waiting
  for the computer to connect to its pairing port; the computer never heard the phone's mDNS announcement
  (firewall dropping multicast, or the phone ignoring legacy-unicast questions). Tether now also asks from its
  own `<ip>:5353` with the unicast-reply bit and, failing that, tries the password on the phone's open ports.

- **QR pairing succeeds but Apps stays on “Reconnecting to your phone”**: pairing and app connections
  use separate random ports. The pairing fallback did not carry through to `finish_connect` or automatic
  reconnects; both still depended on mDNS. Both now share direct-port discovery, with a one-minute sweep
  cooldown and three-second adb connection attempts; verified online addresses are saved separately as
  `apps-connect-address` for reconnects when announcements are hidden. This addresses a code gap;
  the owner's Samsung still needs to confirm the fix.
- **The window shows old UI after editing `ui/` (a merge, a checkout)**: the files are embedded when
  `tether-app` compiles, Cargo only watched the `ui` folder's own mtime, and a rerun build script alone
  doesn't recompile the crate. `crates/tether-app/build.rs` now watches each file and passes a hash of
  their contents as `TETHER_UI_HASH`, which `main.rs` reads with `env!`, so any edit recompiles the window.
- **Phone app windows stay open after Tether quits**: `shutdown`/`quit` end in `process::exit`,
  which runs no destructors (`kill_on_drop` never fires), and a crash runs no code at all. scrcpy gets
  a parent-death signal (`PR_SET_PDEATHSIG`) instead; it is per spawning thread, fine on Tokio workers.

## Calls (Bluetooth hands-free)
- **Calls say "PipeWire 1.4 or newer" on a system that has it**: the telephony service only starts with
  PipeWire's native HFP backend (`bluez5.hfphsp-backend`, default native) and can be turned off with
  `bluez5.telephony-dbus-service = false` in WirePlumber's monitor.bluez.properties. With
  `bluez5.telephony.provide-ofono = true` it moves to the system bus under oFono's name, which Tether
  doesn't read. `busctl --user tree org.pipewire.Telephony` shows what's there.
- **Phone paired over Bluetooth but calls say "not connected for calls"**: Android only connects HFP when
  "Calls" (Samsung: Settings, Connections, Bluetooth, gear next to the computer) is on for that computer,
  and `bluez5.roles` must include `hfp_hf` (the default; distros that trim it to `hfp_ag` lose it).
- **A test fake service that takes its bus name before exporting objects can leave calls unanswered**: a
  method call that arrives in between is never replied to. Export first, then request the name (PipeWire
  does), and keep a method timeout on the client (calls.rs uses 5 s) so a stuck reply can't wedge the
  watcher.
- **zbus turns `org.freedesktop.DBus.Error.Failed` into `Error::FDO`, not `MethodError`**: read the
  message from both, or the phone's AT error is lost.
- **`wd.sh` window says "Tether's background service isn't running" and every check times out**: the
  daemon log says `path must be shorter than SUN_LEN`. `TETHER_UI_DIR` was a long path (an agent's
  scratch folder) and the socket under `run/` is over Linux's 108-byte limit. Use a short folder such as
  `/tmp/tw<n>`, and set `WD_DISPLAY`/`WD_PORT` to free values when another thread may be testing too.
- **Mute in a test mutes nothing, or the real microphone**: the daemon uses `wpctl` from PATH unless
  `TETHER_WPCTL` points at the stand-in `testing/calls/wpctl` (state in `FAKE_WPCTL_STATE`). `wd.sh` and
  `tray_e2e.sh` set both; set them for any other harness, or a developer's own microphone gets muted.
- **Switching to a held call fails on a real phone but passes the fakes**: PipeWire's `HoldAndAnswer`
  answers an error unless there is an active *and* a waiting call; switching to a held call is
  `SwapCalls`, and nothing holds a single call (spa/plugins/bluez5/backend-native.c). The fakes now
  refuse the same way, so keep them in step with PipeWire's checks.
- **Several keypad keys in one `SendTones` may do nothing on a real phone**: PipeWire sends the whole
  string as one `AT+VTS=...`, but HFP's AT+VTS takes a single key. `Watcher::tones` sends one key per
  call, in order.
- **Clicks on notification buttons arrive for every program's pop-ups**: `ActionInvoked` is broadcast.
  The calls pop-up acts only on ids it got back from its own `Notify` (calls/popup.rs).
- **A call action succeeds but the call still shows its old state for a moment**: PipeWire replies to
  Answer, Hangup, Dial and the rest when the phone sends `OK`, and the call changes only when the phone's
  `+CIEV`/`+CLCC` follow (rfcomm_cmd_done, backend-native.c). Wait for the change; never assert it right
  after the reply. Both fakes apply their changes 50 ms after replying.
- **A phone error reads "The current state does not allow this method call"**: PipeWire's errors are
  `org.pipewire.Telephony.Error.{Failed,NotSupported,InvalidFormat,InvalidState,InProgress,CME}` with
  developer descriptions; only CME's text is the phone's own reason. `calls::friendly` words each one.
- **`HangupAll` with no call hangs until the 5 s timeout**: PipeWire sends nothing to the phone and never
  replies. Tether checks for a call first; the fakes never reply either.
- **A new call has the path of one that just ended**: PipeWire numbers calls (and phones) one past the
  highest live id, so `ag1/call1` comes back once every call ends. Don't key anything long-lived on a
  call path.
- **The microphone stays muted after Tether crashed or was restarted mid-call**: fixed by a marker,
  `~/.local/state/tether/mic-muted-for-call`, written while Tether has it muted; the next Tether unmutes
  once no call is live. Delete the marker to make Tether forget.

## Tether Screen (the phone app)

- **The first screenshot can take longer than later ones.** Android can keep a projection
  ready across a brief disconnect. Check that a window is watching and that a frame arrived since
  it opened. Within that session a still screen may send no new frames, so reuse the latest one.
- **The accessibility service stops while testing on the emulator**: `adb shell uiautomator dump` (and any
  UiAutomation) turns every other accessibility service off while it runs, so Tether Screen's server goes
  away and connections drop. Take screenshots with `adb exec-out screencap -p` and tap known coordinates
  with `adb shell input tap` instead.
- **App crash "NetworkOnMainThreadException" when the service stops**: closing a TLS socket writes
  close_notify, which Android forbids on the main thread. `Session.close` and `Server.stop` close on a
  thread of their own.
- **Gradle says "Unsupported class file major version"**: Android's Gradle plugin needs JDK 17 or 21, not
  the box's Java 25. `JAVA_HOME=~/jdks/21`.
- **Self-deadlock in the stand-in phone**: `if s.lock().a && s.lock().b` holds the first guard while taking
  the second; a std `Mutex` isn't reentrant, and under `#[tokio::test]` the whole test hangs with no
  timeout firing. Take one guard and read both fields.
- **The Phone screen window says the app "isn't answering" right after `adb root`**: restarting adbd
  drops every `adb forward`. Set the forward again; the daemon reconnects by itself within a few seconds.
- **The window waits on "tap Start now" after the phone answered**: Android can discard the
  [result of a `noHistory` activity](https://developer.android.com/guide/topics/manifest/activity-element#nohist).
  Keep ConsentActivity alive for the answer. A covered or unseen request expires with its notification
  after two minutes. When the computer opens another app, only the replacement dialog can start sharing.
- **A click on "Share again" tapped the phone instead**: the picture's pointer handler captured clicks
  on the status card above an old picture. Input now goes to the phone only while the picture is live.
- **A Python test script "never becomes ready" or fails with `No module named ...`**: it was started with a
  Python that lacks its packages. The stand-in scripts list them in a `# /// script` header; run them with
  `uv run <script>`, or `python3 <script>`, which re-runs itself through `uv` when packages are missing.
- **Presenter moves jump to the screen edge in a test**: `kdeconnect.presenter` `dx`/`dy` are fractions of the
  screen width (Android sends gyroscope deltas times 0.03), clamped to ±1. Send fractions, not pixels.
- **WebDriver `.text` is empty for an element that exists**: it returns only text on screen. The received
  files list is in the Notifications side panel and Settings is split into tabs; open them first.
- **`flatpak install` in a container prints "bwrap: Creating new namespace failed"**: those are the
  post-install triggers (desktop database, icon cache), which need namespaces the container lacks. The
  install itself worked; check with `flatpak info`. Seen testing the Flatpak repository (docs/flatpak-repo.md).
- **The Flatpak repository workflow never deploys from a branch**: the `github-pages` environment only
  allows `main`. It runs from `main` anyway (`workflow_run` and `workflow_dispatch` use the default
  branch); a pull request only builds and test-installs.
- **The pairing link opens with `adb shell am start -d tetherscreen://...` but not from a web page**:
  on purpose. The filter isn't BROWSABLE, so only plain VIEW intents (KDE Connect's) reach it; a
  browser adds BROWSABLE. Test with `am start -a android.intent.action.VIEW -d '...'` (no `-c`).
- **The phone app's text is grey and the status bar icons are white on white**: a plain `TextView` in
  `Theme.DeviceDefault.DayNight` gets the secondary text colour, and edge-to-edge (target 35+) draws
  the bars over the app's light background. `Ui` sets `textColorPrimary`; the theme sets
  `windowLightStatusBar`/`windowLightNavigationBar` from `values(-night)/bools.xml`.
- **The emulator never shows "Restricted setting"**: `adb install` is a session install (package
  source "other"), so Android doesn't block the accessibility switch, and the app (which goes by the
  package source) doesn't show its restricted step. Install the APK the way a person does: push it to
  `/sdcard/Download`, open it in the Files app (`am start -a android.intent.action.VIEW -d
  content://com.android.externalstorage.documents/root/primary -t vnd.android.document/root`), allow
  Files to install apps (`appops set com.android.documentsui REQUEST_INSTALL_PACKAGES allow`), Install.
  `dumpsys package app.tether.screen | grep packageSource` then says 3 (local file).
- **Reading the ACCESS_RESTRICTED_SETTINGS app op throws SecurityException**: an app may not read that
  op about itself (needs GET_APP_OPS_STATS), so `Setup.restricted` goes by the package source instead.
  `adb shell appops set app.tether.screen ACCESS_RESTRICTED_SETTINGS deny` still greys out the switch
  in Settings (on Android 16 too), but the app can't see it.
- **The emulator stops by itself after 30 minutes**: a background command in the agent's shell has a 30
  minute limit unless started with a longer timeout, and `adb install`ed apps were gone after the
  restart (cold boot without saving). Start it with the longest timeout and reinstall after a restart.
- **`mdns_discovery_uses_tls_and_pairing` times out after Android work on the same machine**: the adb
  server (started by any `adb` command, for example for an emulator) listens on UDP 5353 for its own
  mDNS and takes the test's unicast queries. `adb kill-server`, then run the test again.
- **A phone answer's `type` field came back as `result`**: the phone's reply helper (`Server.kt`) sets
  `type` to `result` on every answer, overwriting a field of the same name. Two-factor answers carry the
  account kind as `kind`.
- **Android lint fails with ByteOrderMark on a Kotlin file**: a literal U+FEFF in source (for stripping a
  BOM from imported files) trips it. Write `"\uFEFF"`.
- **`org.json` calls return null or 0 in Android unit tests**: the android.jar stub has no bodies
  (`unitTests.isReturnDefaultValues`). Tests that parse JSON need the real `org.json` as a
  `testImplementation`.

## Idle cost and features
- **`pactl subscribe` prints nothing for minutes**: it writes a line only when something changes, so
  waiting for its first line to know it works hangs. `computer.rs` counts it as working once it is still
  running after a second.
- **`tether clip` says clipboard sync is turned off**: off means the phone was told we have no clipboard,
  so it would drop what we send; the CLI refuses instead. The e2e test support starts the daemon with
  `clipboard_sync` off, so tests that use the clipboard turn it on.
- **A wakeup count that doesn't move after removing a timer**: something else on the same thread still
  ticks. `testing/perf/measure.py` lists wakeups per thread name; the tokio workers carry everything async,
  and `zruntime` is zbus's own thread.
- **The log says "connected to <phone>" every 2 minutes with no "lost" between**: something broadcasts
  our announcement while the phone is connected. The phone dials back on every UDP announcement and the
  new link silently replaces the old one (our `link_lost` ignores the replaced link), so it looks like a
  reconnect without a loss. Before 1.3.1 our own 2-minute broadcast did this (`announce_interval`).
- **A click on a sidebar button does nothing while a popover is open**: closing the popover on
  `pointerdown` redraws the sidebar (`swap` rebuilds its buttons), and a button replaced between press and
  release never gets its `click`. Close on `click` in the capture phase instead (the notifications drawer
  does); the click still reaches the old button's handler.
- **A window test runs the UI of another checkout**: with one shared `target/`, `target/debug/tether-app`
  is whichever checkout built last, and cargo sometimes doesn't refresh it after building yours. Copy the
  binary cargo reports for your build (`--message-format=json`, the artifact's `executable`) to a folder of
  your own and point `CARGO_TARGET_DIR` at it for `wd.sh`. Give `wd.sh` its own `TETHER_UI_DIR`,
  `WD_DISPLAY` and ports too, and never run two at once with the same ones.
- **GPUI fails to build with "use of unstable library feature `drop_guard`"**: GPUI 0.3 needs Rust 1.100
  or later. `spikes/gpui-messages/rust-toolchain.toml` pins it there; the rest of the workspace is unaffected.
