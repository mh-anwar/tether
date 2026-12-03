# Handoff: testing plan (live, 2026-12-03, branch `t3/ultra-dec3`)

Read first: `AGENTS.md`, `QUEUE.md`, `docs/README.md`. Branch `t3/ultra-dec3` sits on `work/2026-11-26`
(draft PR #15, calls). Nothing is pushed.

**The owner's orders for 2026-12-03:** all development first, with only `cargo check` and one targeted unit
test per change. **The next session is the testing session.** Everything below is untested unless a line
says otherwise. Work through this file top to bottom, fix what fails, then tick items off in QUEUE.

## How to run the test session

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

### Tracks still landing

Protocol core and reconnects, plugins against upstream, calls, CLI and API, window and tray, Flathub /
phone apps / updates, real KDE Connect interop script, send picture messages (own branch
`t3/ultra-dec3-mms`). Each gets an entry above when it reports.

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
