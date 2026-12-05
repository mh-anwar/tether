# Handoff: testing plan (branch `t3/ultra-dec3`, test session 2026-12-05)

Read first: `AGENTS.md`, `QUEUE.md`, `docs/README.md`. Branch `t3/ultra-dec3` sits on `work/2026-11-26`
(draft PR #15, calls). Nothing is pushed. Both side branches are merged (mms merged, core-wip merged and
checked); the side branches can be deleted.

**2026-12-03** was the development day (only `cargo check` and one unit test per change). **2026-12-05**
was the test session; its results are directly below. Items further down still say "not run" where they
were written on 12-03; the results section overrides them.

## Test session results (2026-12-05)

Ran on the final build of this branch:
- `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: 191 passed, 0 failed (all 14 `edge_e2e` simulator tests included, plus a new
  `empty_file_without_a_payload_is_saved`).
- Window (`testing/ui/wd.sh`): 34 of 35 on the last run. `test_calls.py`: all passed.
- Interop against kdeconnectd 26.08.2 (`testing/kdeconnect-peer/interop.py`, full run): every scenario
  passes or reports INFO except `share_files` (see below). Network drop noticed after ~30 s, reconnect
  after either side restarts: confirmed against real KDE Connect.

Fixed in the session:
- API: a request without `device` said "No phone with that id" (an arm's `?` skipped the check).
- Simulator: pairs like Android (a pair:false ends the other side's request; a paired phone asking again
  is Requested, not Paired). `phone_cancels_mid_request_then_pairs` failed on this.
- Core: an empty file from KDE (share.request with a filename and no payload) was dropped; now saved.
- Core: sending files to a KDE desktop failed outright, because KDE doesn't list
  `kdeconnect.share.request.update` and the 12-03 capability check refused it; the batch hint is now
  skipped there.
- Test scripts: interop clipboard used `text` instead of `content`; the notification echo check counted
  the original; the command list is a QByteArray and needed decoding. Window tests: the rename check now
  opens Settings itself (the new draft test left Messages open); the HTML check reads `textContent`
  (the one-line preview is cut with an ellipsis); a failed check saves `fail-N.png` and the window state.

Still open:
- Interop `share_files`, Tether to KDE: the bytes arrive (Tether reports the full download) but kdeconnectd
  in the container never writes the file to Downloads, not even an empty one. Suspect KIO in the image
  (no kioworker ever runs). KDE to Tether works, empty file included.
- Window check "notifications show app icons" failed 2 of 4 runs: the icons were on disk but the window
  kept the letter badges. Not investigated further.
- Window test runs see an unpaired KDE Connect device named "Ix" connect to the test service (it listens
  on the LAN). It did not break any check, but test runs aren't isolated from the network.
- Run the window tests and the interop run one after the other, never together: the interop containers
  reach the host's test service over the Docker bridge. Use a short `TETHER_UI_DIR` such as
  `/tmp/tw-ui`; a long path breaks the service socket (`SUN_LEN`).

## How to run the test session

0. Merge `t3/ultra-dec3-mms`, finish and merge `t3/ultra-dec3-core-wip` (see below).
1. Build once: `export CARGO_TARGET_DIR=<main checkout>/target; box heavy -- cargo build -p tether -p tether-app
   && box heavy -- cargo build -p tether-core --example fake_phone` (in the background).
2. Fast gates: `cargo fmt --check`, `box heavy -- cargo clippy --workspace --all-targets -- -D warnings`,
   `box heavy -- cargo test --workspace`.
3. Then each track's own plan below (simulator tests, stand-ins, window tests).
4. Last, the owner's real-phone pass: `docs/real-phone-checklist.md`.

## Changes and how to test each

### Docs

- `35364e1` docs: `docs/real-phone-checklist.md`, the owner's test script (5-minute smoke test, 24
  sections, a results table, capture commands A-E). Check: read it against the window once it is built (the
  button names must match the UI after this session's UI changes). The `## Calls` section comes from the
  calls track.
- `04e19f7` docs: README no longer says you can send picture messages. If the MMS branch below merges,
  change the README back to say sending works.

### Protocol core, pairing, reconnects

Commits `a32e122`, `b8c9fff`, `c987b68`, `ac8baf7`, `b8c6570`, `3ba4d99` (simulator + `edge_e2e.rs`),
`137c013` (docs/protocol.md section 8, upstream behaviour checked against kdeconnect-kde `840e58c4` and
kdeconnect-android `bd357fe9`). Ran: `cargo check` of core, examples and the e2e tests; 10 named
tether-core unit tests passed. Not run: the 14 new simulator e2e tests, clippy.

Fixes, each to test:
1. Pair pressed while the phone has already asked now accepts. Before, both sides fell out of step and
   the phone was unpaired after 30 s. `edge_e2e::pair_while_phone_asked_accepts`.
2. A non-pair packet from an unpaired phone cancels its pending request.
   `edge_e2e::packet_from_unpaired_phone_cancels_its_request`.
3. A second link with the same id and another certificate is refused. Before, anyone on the network could
   knock a phone off. `edge_e2e::second_link_with_another_certificate_is_refused`.
4. Dead phones are dropped in about 30 s (`TCP_USER_TIMEOUT`; it was up to about 15 min).
   `link::tests::link_sockets_bound_unacknowledged_writes` (passed).
5. Every UDP announcement dials, even from a "connected" phone, so a network change reconnects at once.
   `edge_e2e::announcement_from_a_connected_phone_redials` (new `Simulator::announce_again`).
6. KDE desktops 26.12 and newer need `targetDeviceId`/`targetProtocolVersion` in the plain identity; we
   send them and refuse connections aimed at another id. `link::tests::connection_for_another_device_is_refused`.
7. `Service::send` refuses packet types missing from the phone's incoming capabilities (`Error::Unsupported`,
   "The phone's KDE Connect app doesn't support this"); a peer listing nothing gets everything.
   `service::tests::only_types_the_peer_receives_are_sent`, `edge_e2e::packets_the_phone_does_not_take_are_refused`.
   Risk: a phone that omits a type it handles (none found on current Android).
8. A line over 16 MiB is skipped instead of dropping the link (and looping on resend).
9. The identity inside TLS is capped at 64 KiB.
10. The payload port waits up to 60 s past strangers (port scans) for the paired certificate.
11. Odd identity fields (`protocolVersion` as a string, a non-string capability, `tcpPort` above 65535)
    no longer lose the device.
12. Received file names are cut at 200 bytes on a character boundary (CJK or emoji names failed).
13. One unreadable mDNS TXT entry no longer drops the whole answer.

Run next session: `box heavy -- cargo test -p tether-core`, then
`box heavy -- cargo test -p tether --test edge_e2e --test protocol_e2e` (also covers stale or missing pair
timestamps, both sides asking at once, the phone cancelling mid-request, same-certificate replacement,
garbage/arrays/invalid UTF-8/split and joined packets, short and unsized payloads, our own announcement,
protocol 7 refused). Real phone: Wi-Fi off and send a ping, disconnected within 30-40 s; Wi-Fi on,
reconnects in seconds; start pairing on the phone then press Pair (not Accept) on the computer, both
end paired; receive a file named with about 100 Chinese characters; Ring on a phone with Find My Phone
off fails at once with the new message; a Plasma 26.12+ desktop connects.
Risks: a reset unpaired phone with a new certificate waits out its old half-dead link (up to 30 s, as
upstream); a phone that broadcasts while connected gets a fresh link and connect-time requests again.
Asked of the core track after its report (entry to follow): per-IP announcement rate limit, drop
announcements from public addresses, dials that can't starve handshake slots, redial matching on more
than the IP, blank names refused, contacts cache saved after uid-list removals.

### Plugins and daemon handlers, against upstream

Commits `0e2b111` (contacts), `3fc4fad` (clipboard, battery clamp, at most 8 SIMs), `5cba39d`
(notifications), `c681c77` (sms), `a64ed08` (telephony), `8c14072` (mpris), `acd2edf` (mousepad,
presenter), `039da6e` (sftp), `89ce7e9` (docs). Ran: `cargo test -p tether-core --lib plugins` (29 passed),
`cargo test -p tether --bin tether -- notify:: desktopmedia:: remoteinput:: sendnotifications::` (14
passed). Not run: clippy, simulator e2e, window tests.

Fixes, each to test:
1. Clipboard: `clipboard.connect` older than our last change (or timestamp 0) is dropped, and we send our
   own on connect. Before, every reconnect overwrote the laptop's clipboard with older phone text.
   `clipboard_connect_carries_timestamp_and_older_loses`. No simulator scenario yet; add one to
   `sim/scenario.rs`. Risk: Wayland compositors that hide the clipboard from background apps never record
   a change time.
2. Contacts: Android's vCard 2.1 quoted-printable, folded lines, `item1.` groups, Latin-1, `tel:`, and a
   name from `N` when `FN` is missing (accents showed as `=E5=BC=A0`). Sync by uid and timestamp as
   kdeconnect-kde does: only changed cards are fetched, deleted ones forgotten.
3. Phone scroll on X11 was upside down. `phone_scroll_up_is_wheel_up`.
4. The presenter moves the pointer (fractions were applied as pixels). Wayland assumes 1920 wide.
5. Security: sftp's `ip` and `user` must be a plain IP and user name; a value like `-oProxyCommand=…`
   would have let a paired phone run a command here. `parses_login_and_errors`.
6. SMS: lenient fields (number as a string, null body, one bad attachment no longer drops a message),
   capped lists.
7. Telephony: a number in `contactName` (no contacts permission) is not used as the name.
8. Desktop media to the phone: lengths as u64 or double, single-string artists; unknown length is -1.
9. Bounds: 500 phone notifications, 8 actions each, 32 media players.
10. New: phone pop-ups show up to three of the phone's action buttons, Reply (inline on Plasma, opens the
    window elsewhere) and Open Tether, over one long-lived D-Bus connection; a pop-up refreshes in place
    when its icon arrives; silent updates never pop up; forwarding skips notifications mirrored by KDE
    Connect, GSConnect or Valent; "AT&T" no longer shows as "AT&amp;T" in quiet-mode summaries.
    `popup_buttons_send_actions_and_replies_to_the_phone`.

Run next session: `box heavy -- cargo test -p tether-core --lib plugins` and
`box heavy -- cargo test -p tether --bin tether notify::`. Real phone: laptop keeps its clipboard after the
phone reconnects (copy A on phone, B on laptop, toggle phone Wi-Fi, paste gives B); accented or Chinese
contact names show right; delete a contact and reconnect, the number loses its name; Plasma shows
WhatsApp's buttons and an inline Reply that sends; GNOME's Reply opens the window; touchpad two-finger
swipe up scrolls as on Plasma; tilting the presenter moves the pointer; Files and Photos still open; with
Contacts permission revoked, an incoming call shows the name from Tether's contacts.
Open: text shared from the phone is sent back to it once through the clipboard (upstream does the same).

### CLI, local API, config, service log

Commits `bd43795` (API errors), `d31c286` (damaged config), `5b7d58e` (log file, SIGTERM; builds only
together with the next one), `328d87f` (CLI). Ran: `cargo check -p tether --tests` and six unit tests
(`bad_requests_get_a_reason_and_their_id`, `a_bad_config_keeps_defaults_and_good_keys`,
`config_writes_are_private_and_whole`, `the_log_rotates_and_stays_private`,
`phones_are_picked_by_id_name_or_prefix_never_by_guess`, `request_lines_are_bounded`).

What changed, each to test:
- API: a malformed request (bad JSON, non-string method, non-object params) gets `{id, error}` instead of
  silence, which hung clients; unknown methods say "Unknown method"; wrong types say what is expected; core
  errors become plain sentences (the window's toasts show them too). Risk: anything matching old error
  strings (none found in the window).
- Config: each key checked on its own; a bad value keeps its default, unknown keys are logged; saving over
  unparsable JSON keeps `config.json.broken`; saves are serialised, written 0600 with fsync and rename;
  autostart changes only after the rest of the request is valid.
- Service log: `$XDG_STATE_HOME/tether/tether.log`, 0600, 2 MiB cap plus `tether.log.1`, info level,
  `RUST_LOG` honoured, no message text at info. `tether log` prints the path. SIGTERM removes the socket;
  the socket file is 0600. Inside the Flatpak the path is the app's own state folder. **Every test script
  that starts a service must set `XDG_STATE_HOME`**: I asked each track to add it; check
  `testing/calls/*.py`, `testing/ui/*.sh`, `crates/tether/tests/support/mod.rs` before running anything.
- CLI: `--device` matches exact id, exact name, then a unique prefix, and refuses ambiguity;
  `pair/accept/reject/unpair` pick a phone in the right state ("Already paired with X"); one-line errors,
  exit 1 (clap usage errors exit 2); `--json` on `devices`, `status`, `threads`, `thread`; `thread` polls
  instead of sleeping 2 s and shows saved messages when the phone is away; `watch` banner on stderr; empty
  `sms`/`type`/`call keys` refused; `share` refuses folders; a 30 s request limit (none for share, update,
  apps); help text rewritten; README Command line updated.

Run next session: `box heavy -- cargo test -p tether --test cli_e2e` (five tests: no service and a stale
socket, the main commands with one phone, two phones, bad API requests with 16 clients and permissions, a
damaged config). Then by hand: `kill -TERM <service pid>` removes the socket; fill the log past 2 MiB and
look for `tether.log.1`. Unverified: the test's timings with the simulator; whether a pairing code prints
right after `tether pair`. Known gap: two services with different data folders but one runtime folder
still fight over the socket.
Real phone: `tether status`, then phone Wi-Fi off, `tether status` says away and `tether ping` prints "The
phone isn't connected…" with exit 1; `tether log` file has start lines and no message text;
`tether -d <first letters of the phone's name> ring`.

### Window and tray polish (nothing visible checked yet)

Commits `224c70e` (one dialog helper), `1c9a0d1` (copy and accessibility), `02dad45` (RTL, long names,
files panel heading, new WebDriver checks), `47d10df` (states that never ended, screen readers, service
restart), `f26d0e0` (draft survives reconnect), `4b20ebb` (long toasts), `831bb93` (gotchas), `a6e54ea`
(straight apostrophes), `eb1e794` (tray names, window call timeouts). Ran: `node --check ui/app.js`,
`py_compile test_window.py`, `bash -n wd.sh`, `cargo check -p tether-app`, unit test
`labels_are_one_short_plain_line`.

What changed, each to test:
- Every dialog uses `openModal`/`closeModal`: Escape, click outside, Tab stays inside, focus returns to
  the opener. Connect by address is a real form. Escape in a dialog no longer closes the notifications
  column; window shortcuts are ignored while a file dialog is open. Check `dialog_keyboard`.
- Forget phone has its own wording and a "Forget this phone" button (was the file-delete dialog). Check
  `forget_phone_words`.
- The files panel heading says Sent to / Received from / Files to and from your phone. Check
  `files_panel_heading`.
- Sending files and "Look for phones" show progress toasts, not success.
- The notification reply box and the composer draft survive redraws and reconnects. Checks
  `reply_box_survives_redraw`, `draft_survives_reconnect`.
- No WebDriver checks yet for: "Loading conversations" giving up after 20 s with "Ask again"; Settings,
  Calls showing an error with Try again when `call_status` fails; "reconnecting" while the service restarts
  (fails only after 15 s).
- Accessibility: nav buttons always named (unread counts in the name); only new incoming texts announced;
  error toasts are alerts; photo tabs work with arrows, Home and End.
- Phone text gets `dir="auto"`; long names wrap; toasts have a maximum width. Check
  `hostile_text_stays_text` (also proves HTML in a text or notification is never parsed). Audit: no
  `innerHTML` with phone data anywhere.
- Tray `label()`: strips newlines and bidi overrides, cuts at 40 characters, falls back to Phone / Unknown
  caller. `sniwatcher.py` now expects "out of reach" in the tooltip.
- The window crate frees a timed-out call's slot; its errors say what happened.

Run next session: `TETHER_UI_DIR=/tmp/tw-ui WD_DISPLAY=:71 WD_PORT=14871 testing/ui/wd.sh`, then
`testing/ui/wd.sh testing/ui/test_calls.py` (dialogs changed under it), `tray_e2e.sh`, `tray_xembed.sh`.
Screenshots, light and dark, actually looked at: the Send text or link and Connect by address dialogs,
bubbles and dialogs at 8-10 px corners, focus rings, a pinned app, the 720 px icon-only nav, a long toast,
and the "No texts have come" state (phone texts off, wait 20 s).
Real phone: an Arabic or Hebrew text sits right to left; type a draft, phone Wi-Fi off 10 s, the draft
is still there; drop a file and see a progress toast then "Sent to your phone"; a very long phone name in
a Plasma or Waybar tray is one line ending in "…"; Orca reads only new texts.
Open: the Contacts page has no loading or error state of its own; in narrow windows the unread count is
only in the nav button's spoken name.

### Flathub, phone apps, updates, drag-and-drop

Commits `2c91bf1`, `3ef5f4f` (packaging), `f7391e3`, `1d63286` (docs/flathub.md), `28a0cd6` (Q13 drop
test), `6e9ec00`, `4ea1062` (Dynamic Launcher portal), `afb0b53`, `47be546` (apps/update fixes; they also
carry portal wiring), `5bdd8e0` (scrcpy log). Ran: `appstreamcli validate --pedantic` (only the capitals
in the app id, allowed), `desktop-file-validate`, `flatpak-builder-lint` on both manifests (only "GNOME 51
runtime available"), shellcheck, `cargo check -p tether`, unit tests `app_windows_die_with_the_service`,
`only_our_own_appimage_counts`, `a_failed_copy_leaves_both_binaries_old`, `package_names_follow_android`,
`portal_menu_entry_runs_the_sandbox_command`, `launcher_entry_takes_the_chosen_name`.
Installed on this box: `sudo apt-get install desktop-file-utils gir1.2-appstream-1.0 gir1.2-ostree-1.0`.

Fixes and features, each to test:
1. Phone app windows (scrcpy) die with the service (parent-death signal); before, quitting or a crash
   left them open. e2e `app_windows_close_when_the_service_stops` (never run). By hand: open two phone
   apps, quit from the tray, `pgrep scrcpy` is empty; again with `kill -9` on the service.
2. `APPIMAGE` counts only when our binary is inside `$APPDIR`; before, a Tether started from another
   AppImage (an editor) could update, autostart or pin that AppImage. Risk: an AppImage runtime without
   `APPDIR`. Check on a real release AppImage that update and start at login still point at it.
3. A folder update copies both binaries before renaming either (no half-updated install).
4. A check finishing during an install no longer lets a second install start (no test).
5. Hardening: Android package-name rule, download names with `/`, `\`, NUL or leading `.` refused, no
   partial file after a failed download, the scrcpy log never follows an existing file.
6. Desktop files: `Network;Telephony;` (two main categories showed Tether twice); install.sh's entry gets
   `StartupWMClass=tether-app` (check the dock groups the window under the Tether icon).
7. `packaging/flatpak/flathub-manifest.sh <tag> <out>` writes the Flathub manifest from a tag. Test:
   `flathub-manifest.sh v1.1.0 /tmp/out.yml`, diff against the local manifest.
8. Flatpak menu pins through the Dynamic Launcher portal (`apps_menu_set`). Not wired into the window
   yet: the pin button stays hidden in the Flatpak. Test inside a Flatpak on GNOME and KDE: pin, the portal
   dialog, the entry opens the app, unpin removes it; cancel, rename, an icon over 512 px. Risks: the
   GBytesIcon format and the "already gone" error name are untested.
9. Q13: `FAKE_COMPUTER_DIR=/tmp/tether-ui-$USER/computer testing/ui/wd.sh testing/ui/test_drop.py` drops
   a file (name with a space and "é") through a real XDND source (`testing/ui/xdnd_drop.py`) and checks
   the toast and that the fake phone gets the bytes. Never run; if it passes, fix docs/testing.md's "there
   is no drag-and-drop".

Run next session: `box heavy -- cargo test -p tether --test apps_e2e`; with `testing/update/fake-release.sh`:
a damaged SHA256SUMS, the server stopped mid-download, an asset named `../x.tar.gz`, Install clicked during
a check. Q37 data: 36 of 40 window CI runs passed, 1 failure (fixed the same day), 3 cancelled; every
finished run since 2026-11-16 passed. Recommendation: drop `continue-on-error` from the `window` job (left
for the owner; see QUEUE).
Open: `apps::close(package)` ignores which phone a window belongs to; a stale apps-paired marker retries
every 10 s forever (harmless); no rollback if a new version fails to start. Flathub still needs the GNOME
51 runtime bump, bundled adb and scrcpy, new screenshots, `flatpak-builder-lint repo` on a real build,
and a public repo (Q17a).

### Send picture messages (branch `t3/ultra-dec3-mms`, not merged yet)

Commits `87aae4a` (core packet builder `plugins/mms.rs`), `8309f06` (API `sms_send {attachments}`,
`sms_attachment_check`, CLI `tether sms --to N --attach FILE [text]`), `9eb61b3` (fake phone echoes it),
`8cd3a37` (paperclip, preview chips, drop pictures onto a thread, WebDriver check `picture_message`),
`c7e649e` (docs, checklist section 5, README). Ran: `cargo check` of core, examples and tether;
`mms_packet_matches_upstream` passed.
Packet as upstream: `version: 2`, `addresses: [{address}]`, `messageBody`, `attachments: [{fileName,
mimeType, base64EncodedFile}]`. Limits: 1 MB total, 10 files; JPEG/PNG over about 280 KB are rotated
upright and re-encoded smaller; the type comes from the file's first bytes; the bubble says "Sending" until
the phone echoes it back, then "hasn't confirmed this yet" after 2 min, never a false sent. Send later is
refused with pictures attached.
Test: `testing/ui/wd.sh` (check `picture_message`, look at `mms-attached.png`, `mms-sent.png`);
`tether sms --to +15555550101 --attach testing/fake-art/photo-dog.jpg "hi"` against the fake phone; a JPEG
over 1 MB arrives smaller; a 2 MB mp4 is refused. Real phone: checklist section 5 steps 6-10 (photo with
text to a friend from the window and the CLI, arrives upright as one MMS; group thread; HEIC; mobile data
off gives "hasn't confirmed").
Risks: if the Android app doesn't report the MMS once it leaves the outbox, the bubble says "hasn't
confirmed" although it went; carriers under 1 MB fail silently on the phone for files Tether can't
shrink (HEIC, video).
Merge note: expect small conflicts in `api.rs`, `client.rs`, `main.rs` and `ui/app.js`.

### Interop against real KDE Connect 26.08.2 (never run)

- `c2f1803`, `28ca2dd`, `738924d`: `testing/kdeconnect-peer/interop.py` runs Tether and kdeconnectd in two
  containers on a private network (`tether-interop`, 172.29.71.0/24) and drives both through their APIs.
  22 scenarios: discovery, connect, pairing (accept, reject from each side, 30 s timeouts, re-pair, same
  code on both sides), unpair from each side, ping, text/URL/files both ways (empty, non-ASCII name,
  5 MiB, checksums), clipboard, ring, run command, media, notifications both ways without echo, sftp
  refusal, reconnect after either side restarts and after a 20 s network drop, robustness.
- Run: `box heavy -- cargo build -p tether -p tether-app`, then `testing/kdeconnect-peer/interop.py --build`
  once (the old image lacks the helpers), then `interop.py` (about 5 min) or `--quick`, `--only a,b --keep`,
  `--list`. Logs, `results.json` and `findings.json` in `/tmp/tether-interop/<time>/`.
- Expect to fix a few selectors first (peer pop-up titles, the peer player's name, URL encoding of shared
  file names). If a `tether-interop` network already exists with another subnet, the network-drop scenario
  fails; remove it.
- Two bugs it found by reading went to the plugins and core tracks (clipboard.connect overwriting the
  computer's clipboard on reconnect; `Service::send` not checking the peer's capabilities). See their
  entries.

### Calls: fakes match real PipeWire

Commits `3a02d00` (calls.rs), `aaeda5b` (Python fake and e2e scripts), `a054923` (window strings),
`10e3e16` (checklist `## Calls`, C1-C11). Ran: `cargo test -p tether --bin tether calls::tests::` (10 of
10), a hand run of `fake_telephony.py` on a private bus. Not run: `cli_e2e.py`, `missed_e2e.py`,
`test_calls.py`, `tray_e2e.sh`.
PipeWire as read from master: methods reply on the phone's OK and state changes follow as signals;
errors `org.pipewire.Telephony.Error.{Failed,NotSupported,InvalidFormat,InvalidState,InProgress,CME}`;
Answer only on "incoming", SendTones only with "active"; Dial takes `0-9 A-D # * + ,` up to 80; HangupAll
with no call never replies; a Bluetooth drop removes calls without "disconnected"; ids are reused.
Fixes, each to test:
1. One re-read of the calls at a time; an older read can't land last and bring back a ringing pop-up.
   `stale_or_failed_reads_never_win` (fails without the fix).
2. A slow or failed read keeps the last state instead of ending the call (which unmuted mid-call).
3. The microphone is given back after a crash mid-call: marker `$XDG_STATE_HOME/tether/mic-muted-for-call`.
   `mute_from_before_a_restart_is_given_back`. Risk: a failed unmute still deletes the marker.
4. Hang up with no call says so at once (HangupAll would wait 5 s).
5. Calls from every Bluetooth phone show; each action goes to its own phone.
   `calls_from_every_phone_go_to_their_own_gateway`.
6. PipeWire errors read as plain sentences. `bus_errors_read_plainly`.
7. Dial limit 80, not 30. 8. The wpctl stand-in is a symlink (fixed "Text file busy" flakes).
Fakes: replies 50 ms before changes, reused ids, link drop (`drop_link`), one slow or failed read,
HangupAll that never replies. The 50 ms delay may expose window-test steps that assumed instant changes.
Run next session: `box heavy -- cargo test -p tether --bin tether calls::tests::`, `python3
testing/calls/cli_e2e.py`, `python3 testing/calls/missed_e2e.py`, `testing/ui/wd.sh testing/ui/test_calls.py`
(look at the decline-with-text toast). Real phone: checklist C1-C11, especially C9 (`tether call hangup`
with no call), C11.4 (quit Tether mid-call while muted, the microphone comes back), C11.5 (two phones).
Open: `calls::rings_here()` hides KDE Connect's ringing pop-up whenever any phone is ready for calls, even
if it isn't the KDE Connect phone (needs a matched-phone flag and a `notify.rs` change); a pop-up left over
from before a restart has dead buttons; with calls on two phones, "Use this computer" moves the sound of the
first call listed.

### Last fixes (coordinator)

- `49915c4` app: the tray's open-window, the launcher badge and the window's restart use the same APPDIR
  check as `update::own_appimage` (they trusted `APPIMAGE`, which any program started from another
  AppImage inherits); `apps_menu_set` runs on a blocking thread (the portal dialog blocked an API worker);
  the CLI says "Calls through this computer". **Its `cargo check` was cancelled at the stop: check it
  first** (`box heavy -- cargo check -p tether -p tether-app`). Test: run the tray's "Open Tether" from
  an AppImage and from a plain install.
- `04e19f7` docs: README no longer claims sending pictures (change it back if the MMS branch merges).

### Side branches (merged 2026-12-05)

- `t3/ultra-dec3-mms` and `t3/ultra-dec3-core-wip` are merged into `t3/ultra-dec3`. Core-wip compiled
  clean on first try and its tests pass (rate limit, local-address filter, dial slots, blank names).
  The mms worktree in the main checkout (`.claude/worktrees/agent-adc5fc8ecada60025`) can be removed.

### Left for development (small)

- Contacts page: no loading or error state of its own. Narrow windows show the unread count only in the
  nav button's spoken name.
- Flatpak: the window's pin button stays hidden until the portal pin works on a real desktop
  (`state.me?.flatpak` checks on the Apps page).
- `apps::close(package)` ignores which phone a window belongs to; no rollback after a failed update.
- Simulator: add a `clipboard.connect` scenario; a paired simulator doesn't unpair on pair:true with a
  timestamp as Android does.
- QUEUE Q37: data says make the window CI job blocking (36 of 40 passed, the one failure fixed the same
  day); owner to approve.

## Still unverified on any real device

Everything in QUEUE "Needs a real phone" and everything in this file. Bluetooth calls have never run
against real PipeWire or a real phone.

---

# Earlier handoff (2026-11-26, branch `work/2026-11-26`)

Read first: `AGENTS.md` (house rules), `QUEUE.md` (work queue), `docs/README.md` (knowledge base index).
`main` = v1.1.0 plus #13/#14. This branch adds call features on top; draft PR #15 is open from it and
describes everything below. Work goes through PRs (branch, PR, green CI, squash-merge).

## Done on this branch (all checked with fakes, none on a real phone)

- Mute during calls: `calls/mic.rs` mutes the default microphone via `wpctl` (else `pactl`), reads it
  back each round, unmutes after the call only if Tether muted it. Window: Mute/Unmute button
  (aria-pressed, "Microphone off" text), Ctrl+K entry. API `call_mute {muted}`; status `can_mute`, `muted`.
- Keypad during an active call: AudioGateway1 `SendTones` one key per call (PipeWire passes the string
  straight into one AT+VTS, which takes a single key), `call_tones {tones}`, `clean_tones`. Window:
  Keypad button opens a 12-key grid, typing digits works, Escape closes.
- Desktop pop-up for a ringing Bluetooth call with Answer / Decline / Text / Open Tether (`calls/popup.rs`,
  over the watcher's own session connection, closed when the call stops ringing). KDE Connect's plain
  "Incoming call" pop-up is skipped while Bluetooth calling is ready (`calls::rings_here`).
- Switch between two calls: a waiting call's Answer holds the first (HoldAndAnswer); a held call's card
  has "Switch to this call" (`call_swap` = SwapCalls, also in Ctrl+K). Mute shows only on the call being talked on.
- Decline with a text: Text button on a ringing card, three quick replies or your own, `sms_send`.
- Missed-call pop-up (KDE Connect telephony): "Send a text" (window event `compose`) and, when Bluetooth
  calling is ready, "Call back" (`calls::dial`).
- Tray: while a call is live, "Answer <caller>" / "Decline" or "Hang up on <caller>" and a "Mute the
  microphone" check row after Open Tether, and a first tooltip line (`TrayState.call`).
- Settings, Calls: "Calls through this computer" (Ready / Not set up yet + Show the steps, Call a number).
- `tether call [answer|decline|hangup|pickup|mute|here|keys N|<number>]`; README lists calls.
- Q23: command palette is an ARIA combobox.
- Test fixes: `tray_e2e.sh` expected a menu without "Quiet mode" (failed on main); the Commands editor
  window check could lose its Remove click during a re-render.

## How it's checked (all pass on the final build, 2026-11-26)

- `cargo test -p tether calls` (fake PipeWire + fake notification server + stand-in wpctl on a private
  bus), tray unit tests, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- `testing/ui/wd.sh testing/ui/test_calls.py` and `testing/ui/wd.sh` (full window suite).
- `testing/ui/tray_e2e.sh` (answers, mutes, hangs up from the tray), `testing/ui/tray_xembed.sh`.
- `python3 testing/calls/cli_e2e.py` (`tether call`), `python3 testing/calls/missed_e2e.py` (missed-call
  pop-up buttons through `testing/calls/fake_notifications.py`).

## Audited against PipeWire's source (master, 2026-11-26, spa/plugins/bluez5/backend-native.c)

- Fixed: switching to a held call now uses SwapCalls (HoldAndAnswer needs a waiting call); keypad keys
  go one per SendTones (PipeWire passes the string into one AT+VTS).
- Fine as is: Call1.Hangup works for every state (CHUP, CHLD=1 or CHLD=0 as fits), HoldAndAnswer for a
  waiting call, HangupAll, Dial, Transport Activate.

## In progress

- Nothing half-done.

## Up next

- Real-phone checks: everything in QUEUE "Needs a real phone", plus the new call features (keypad tones
  reach phone menus, Mute silences the far end, pop-up buttons on GNOME/KDE, Switch on a held call).
- Call actions now re-read the calls before replying (`Watcher::after_action`) and once more after a
  poke. On real PipeWire, check that the window and `tether call` show the new state at once; if
  PipeWire updates its objects only after replying, the second round (and its signals) cover it.
- No Hold button for a single call: PipeWire (backend-native.c, master 2026-11) only sends AT+CHLD=2
  from SwapCalls with a held call or HoldAndAnswer with active + waiting, and has nothing to hold one
  call. Revisit if PipeWire adds it. Both fakes now refuse the same way PipeWire does.

Delete this file once the real-phone checks in QUEUE are done.
