# Work queue

The single list of what to do next, in priority order. Read it at the start of a session; update it before
finishing (move items, add what you found, note what's waiting on the owner). Detail lives in `docs/`.

Item format: `- [ ] Q<n> **Title**: what and why. Done when: the check that proves it.`
Status marks: `[ ]` open, `[~]` in progress (say who/which branch), `[x]` done (move to Done with the date).

## Waiting on the owner

- Q20 **Launch plan** (docs/positioning.md, "Going viral"): order agreed: public repo (done), Flathub,
  demo video, then posts. 2026-12-12: our own Flatpak repository is live (Q47), so people can install and
  get updates without Flathub; 1.3.0 and 1.3.1 are out. Next for the owner: the demo video.
- Q17 **Flathub submission, by the owner** (docs/flathub.md, "Flathub's rules"; the owner's checklist is
  docs/flathub-submission.md): Flathub forbids agent-written manifests and agent-opened or agent-answered
  submission PRs, wants AI-generated parts disclosed, everything built from source, and a longer public
  history. 2026-12-12: the app side is ready (a build without adb and scrcpy works through the Tether app
  on the phone; metainfo complete). 2026-12-13: Flathub's requirements page says apps that "have only
  existed for a very short period of time will generally not be accepted", and reviewers may reject on
  the extent of AI-generated code; the manifest must be the owner's own (no AI sample to edit). Advice
  given: wait a few months of releases and users, or ask Flathub first about an exception.
- Q49 **Owner's decisions, 2026-12-12**: agents get authenticator codes without asking by default (a switch,
  plus "ask on my phone first", off); the phone can unlock this computer (a switch, on); link previews
  for every link with one switch, as Google Messages does; the Flatpak repository key was replaced so an
  offline backup exists. Kept as built: a phone lock request only locks when the unlock switch is off;
  agents read sign-in codes in texts; agents may text by exact contact name; Messages on by default;
  Clipboard sync off also blocks `tether clip`; a feature switch restarts the service; Codes shows before
  the phone app is set up.
- Q62 **Agent codes on the emulator**: ask the Tether app for a code as an agent with "Ask on my phone
  before an agent gets a code" off (no prompt) and on (prompt; no means no code). Built in #39 and covered
  by unit tests and the stand-in phone only.
- [~] Q63 **Phone slow or blank after the service restarts**: battery and signal now return on every new
  connection (#44, 1.3.2), and the phone reconnects within seconds because its address is saved when it
  dials us and Tether dials it back with quick retries (#49, 1.3.3; protocol.md trap 15). 2026-12-13 on the
  owner's laptop with 1.3.3: 6 restarts, each connected with battery, signal and notifications in 1-2.6 s
  (before: 2 of 6 took 17 s, one 37 s). Left: the same with the phone's screen locked (needs wireless
  debugging on for adb). Done when: 2 locked-screen restarts also come back within ~5 s.
- Q61 **Google Play** (owner wants it soon; plan in the 2026-12-12 chat): a personal Play developer account
  made after Nov 2023 needs a closed test with 12 testers for 14 days before production; an organisation
  account (D-U-N-S number) skips that. The app uses the accessibility service for remote control, which
  Play allows only with a declaration, an in-app disclosure and consent, and review can refuse it; a Play
  build with codes only (no accessibility) is the low-risk first listing. Internal testing gets the
  owner's own phone on Play within minutes. Also needed: privacy policy URL, data safety form, foreground
  service declarations. KDE Connect from the Play Store stays the base for everything else, so Tether
  works fully without our app being on Play. Waits on the owner: create the developer account.
- [~] Q39 **Phone apps without wireless debugging**: the phone app is now called "Tether"
  (android/tether-screen, docs/companion-app.md) and is the default for phone apps; adb is the Advanced
  path (#34). Verified end to end on an Android 16 emulator, the release build included. Waits on the
  owner: install the APK (on the 1.3.1 release page), follow the app's four steps and open an app from the
  computer. Also check on the Samsung: Restricted settings unlock, Battery > Background usage limits
  wording, sharing stopping when the phone locks. F-Droid: see Q69.
- Q69 **F-Droid** (2026-12-24): recipe, store text and screenshots are ready (docs/fdroid/, docs/companion-app.md
  "Release and F-Droid"). 1.5.0 carries the new store text. Waits for
  2027-05-11 (F-Droid's six months in public) or proof of users; the owner approves the text before it goes in.
- Q40 **Logo**: the owner keeps "Links" (2026-12-12) and may switch to "Orbit" later; both are in
  docs/logo/ (sheet.png, gen.py regenerates).

## Needs a real phone

Everything below is built and passes the simulator, the WebDriver window tests and CI. Each needs one
check on a real Android phone with the stock KDE Connect app (the owner's Samsung).

- [~] Q35 **1.0 features on a real phone** (2026-11-16): phone as touchpad/keyboard (X11 XTest; Wayland
  through ydotool/wtype/dotool), presentation remote, run commands (list shows on the phone, `commandList`
  is a JSON string as upstream), lock, volume, ring this computer, the computer's battery on the phone,
  desktop players controlled from the phone (art included), pause/mute on calls, this computer's
  notifications on the phone, multi-file shares from the phone, the Files page (sftp), Contacts, typing on
  the phone (Remote keyboard), the readiness checklist, mDNS discovery on a network without broadcast.
  Done when: each works from the owner's phone, or its issue is filed here.
- [~] Q25/Q26b/Q34 **Phone-apps pairing on the real phone** (QR, 6-digit code, reconnect without mDNS):
  released in 0.3.1-0.3.2, checked with stand-ins. Done when: an app from the owner's Samsung opens in a
  window on the laptop.
- [~] Q38 **App windows on a real phone** (2026-11-16): one window per app (a second click says it's open),
  Close on the Apps page, an Android 9 phone sharing the "Phone screen" window, the package command shown
  on Arch/Fedora/openSUSE when scrcpy is missing. Checked with the stand-ins (`apps_e2e`, WebDriver).
  Done when: two apps from the owner's Samsung are open side by side and close from the Apps page.
- [~] Q31 **New window replaces an outdated service** (0.3.1). Done when: installing over a running older
  version shows the new behaviour without a reboot.
- [~] Q32/Q33 **Screenshot Copy/Save, Photos page**: checked with a stand-in sftp server. Done when: they
  work with "Filesystem expose" on the Samsung.
- [~] Q10 **Tray icon** on the owner's i3 and on KDE/GNOME (checked with stand-in trays). Done when: the
  menu, tooltip and badge look right on a real KDE panel, GNOME with the AppIndicator extension, and i3bar.
  2026-12-06: the icon is docked and visible in the owner's polybar (confirmed on the laptop); clicks did
  nothing (the icon didn't select button presses). Fixed and checked against a real polybar 3.7 under Xvfb
  (`testing/ui/tray_polybar.sh`: left, middle, right click, second click and Escape close the menu). Still
  to check by the owner: a click on the real polybar after updating.
- [~] Q2 **Scheduled texts and quiet mode** (2026-11-19, merged into the 2026-11-19 window PR): Send
  later in the composer (service sends at the time, waits for the phone if it's away), quiet mode summary
  pop-ups. Checked with unit tests and the fake phone in the WebDriver test. Done when: a text scheduled
  for a few minutes ahead arrives from the owner's Samsung with the window closed, and a quiet-mode
  summary shows on the owner's desktop and opens the notifications.
- [~] Q29 **Auto-update**: the repo is public, so installed copies can see new releases. Done
  when: a copy of 1.1.0 or 1.2.0 on the owner's laptop offers the next release.
- [ ] Q50 **Codes on the real phone** (2026-12-12): Aegis encrypted import shared from Aegis, the
  codes on the computer matching the phone, Samsung's battery limits with codes only, the fingerprint
  lock, camera scanning, "Scan a QR code on this screen" on GNOME Wayland (portal). docs/authenticator.md.
- [ ] Q51 **Agents on a real desktop**: add Tether to Claude Code and Codex from Settings > Agents, ask one
  to read a conversation and send a text, try Allow and Deny on the pop-up (docs/agents.md).
- [ ] Q52 **Messages links on the real phone**: a link from a contact shows a preview, a sign-in code's
  desktop pop-up offers Copy, texts read on the phone lose the unread dot when the window comes forward.
- [ ] Q53 **Calls page and call window for real**: call history from the phone's call events, contact
  pictures from the phone's vCards, the always-on-top call window on GNOME, KDE and i3.
- [ ] Q54 **Feature switches on the real phone**: the KDE Connect app stops a plugin when Tether stops
  advertising it; window memory and start-up on the laptop (`testing/perf/window.py`). The phone only
  applies new capabilities on a fresh link, not on a replaced one (protocol.md 8, "A replaced link"); since
  the restart fix (Q63) a restarted service gets a fresh link.

- [ ] Q67 **Debug my phone** (2026-12-22, docs/agents.md, "Debugging the phone"): checked with stand-ins, and
  with real SSH and real adb without a phone. Done when: an agent on a server installs an app on the real
  phone with `tether-adb`, and it works again after Wireless debugging was off and on.
- [ ] Q70 **Spam filter on real texts** (2026-12-24, spam.rs): the rules were written from known scams, not from
  a real inbox. Done when: a week of real use shows no real text in Spam, and misses are added to the rules.
- [~] Q68 **Turn Wireless debugging back on by itself** (2026-12-24): built, checked on an emulator. Done when: it
  comes back on the real phone after Wi-Fi was off and on.
- [ ] Q71 **Chats on the real phone** (2026-12-24, chats.rs): WhatsApp, Signal and Telegram each show a one-to-one
  chat and a group, a reply arrives, and nothing shows twice. Written from KDE Connect's source and a stand-in.

## Next

- [ ] Q72 **Telegram in full**: history, new chats, files, through Telegram's API (grammers). Needs an `api_id`.
- [ ] Q73 **Signal in full**: as a linked device (presage). After Q72.

- [ ] Q64 **Move the window to GPUI** (docs/gpui-spike.md): the Messages test beat the WebKit window on
  every measure here (first frame 1.07 s -> 0.20 s, memory a third, opening a 600-text conversation
  48 ms -> 3.4 ms). The owner's rule (2026-12-13): move fully if it's faster. Plan: a new `tether-gpui`
  crate grows screen by screen in the calmer layout (#53) while the WebKit window keeps shipping; each
  screen gets a screenshot to the owner before the next; window tests move to GPUI's in-process tests;
  switch over in one release once every screen is there. First: confirm the numbers on the laptop with a
  CI-built test window. Done when: the release ships the GPUI window and `tether-app` is deleted.
- [~] Q41 **Window redesign**: 2026-11-19 tabbed Settings and layout; 2026-12-12 new look (#31: tokens,
  light and dark, Calls page with history and dialer, call window, contact pictures). Next: a bolder second
  pass on the window and a design pass on the phone app's screens (they are plain), aiming clearly past
  Phone Link. 2026-12-13: the phone app's main screen redone in the desktop look (cards, light and dark);
  the setup steps wait on the owner's verdict on it. 2026-12-13: the owner liked the phone main screen (#47) and
  approved a calmer window. Built and approved: the shell and Messages screen (three columns, notifications as a
  drawer from a bell next to the phone's name, Ring/Ping in a menu, a one-line music row, Devices and Keyboard as
  Settings tabs, Contacts from Messages and Calls). Next: the other pages, the phone app's setup steps, and new
  store/Flathub screenshots (at most 1000x700, with the window shadow). Done when: the owner is happy with it on
  their laptop and phone.
- [~] Q4 **Calls on the PC**: Bluetooth hands-free (BlueZ + PipeWire HFP, the computer as the headset) for
  audio, answer, decline, hang up and dial; call banner in the window. KDE Connect only reports calls, so
  this is a separate channel (see docs/decisions.md). Done when: a call to the phone is answered and heard
  on the laptop. Status 2026-11-19: built on PipeWire 1.4's `org.pipewire.Telephony` (calls.rs, call
  banner, Call buttons, Ctrl+K "Call a number", setup steps); passes a fake telephony service in unit
  and window tests (`testing/ui/test_calls.py`). Waits on the owner: pair the phone with the laptop over
  Bluetooth and try a real call (sound both ways, answer, decline, dial). 2026-11-26 (branch
  `work/2026-11-26`): Mute (this computer's microphone through wpctl/pactl, given back after the call),
  a keypad during calls (`SendTones`), Answer/Decline on the ringing call's desktop pop-up, and
  `tether call` for shortcuts (`pickup`, `mute`, `keys`, a number), switching between two calls
  (SwapCalls), call rows and a tooltip line in the tray, Call back / Send a text on missed-call
  pop-ups, decline with a text, and a "Calls through this computer" status in Settings, Calls. Checked against fakes only; on the real phone also
  check that the keypad reaches phone menus, Mute silences the far end, and Switch works.
- [~] Q47 **Our own Flatpak repository** (#27): built and signed by CI after each release, served at
  https://mh-anwar.github.io/tether/ (install link `tether.flatpakref`), published for v1.2.0. Tested in a
  container (install, then update 1.1.0 to 1.2.0). Done when: a fresh desktop installs from the link and
  gets the next release as an update.
- [~] Q55 **Codes** (#32, in progress 2026-12-12): authenticator in the phone app, Codes page, `tether
  code`, imports from Aegis and other apps, and an agents tool behind its own switch.
- [~] Q56 **Lighter still** (docs/performance.md): 2026-12-22 the 5 s maintenance tick runs only while
  something is pending and once a minute otherwise; network changes (route netlink) and resume (a
  cancel-on-set timerfd) wake it at once, without D-Bus. Left: Wayland clipboard without the 1 s check
  (data-control protocol where offered); hide Flatpak portal shortcuts while Phone apps is off. Check on
  the laptop: suspend and resume, and switching Wi-Fi, still reconnect within seconds.
- [ ] Q66 **Window tests on NixOS**: since the box moved to NixOS (2026-12-21), `testing/ui/wd.sh` inside
  `nix-shell` runs, but 22 of 42 checks fail the same way with the old and the new window code (clicks
  that open the Apps setup, Files (no `/usr/sbin/sshd` for the stand-in sftp server), the drawer's close
  button over Settings, column drags). WebKitGTK here is 2.54; CI on Ubuntu stays the reference and
  passes. Done when: the suite passes here, or each remaining failure is explained in docs/gotchas.md.
- [ ] Q65 **Left from the 2026-12-22 review**: the phone's music row is rebuilt on each media event, which
  breaks a drag of the seek slider; unpaired links that never ask to pair stay open (now capped at 42, as
  upstream). Done when: a drag survives a media update, and idle unpaired links close after a while.
- [ ] Q57 **Flaky tests**: the mDNS test is fixed (#38). `edge_e2e::announcement_from_a_connected_phone_redials`
  is half-fixed: it now pings until the new link is up, but 2 of 40 heavily loaded runs still timed out
  after 8 s; next step is keeping the service's log from a failing run. `phone_cancels_mid_request_then_pairs`
  didn't fail in 104 loaded runs. Done when: each passes 20 runs in a row under load or its race is fixed.

## Later

- [ ] Q13 **Drag-and-drop send** verified for real (needs a session with a window manager or the owner).
- [ ] Q18 **Real app icons for every app**: icons come from notifications, and from Tether Screen when it's
  in use (every launcher app). Left: the adb path still shows letters for the rest; pull icons over adb.
- [ ] Q24 **Phone-app workspaces** (idea): "Work" opens several pinned phone apps at once; dropping a file
  on a pinned app opens it in that app on the phone.
- [ ] Q16 **Forked Android app** only if a feature can't go through KDE Connect (for example call control
  without Bluetooth).
- [ ] Q58 **Phone screen window shape**: when the phone rotates, the picture turns but the window keeps
  its portrait shape, so a landscape picture is small.
- [ ] Q59 **Flathub polish**: phone notifications through the notification portal instead of
  `--talk-name=org.freedesktop.Notifications` (if it handles inline replies and in-place updates); store
  screenshots as windows at most 1000x700; adb from source (android-tools) for wireless debugging on
  aarch64.

## Later (small leftovers, from the Dec 3 batch)

- [ ] Q45 **Small leftovers**: Contacts page has no loading or error state of its own, and narrow windows
  show the unread count only in the nav button's spoken name. `apps::close(package)` ignores which phone a
  window belongs to, and there is no rollback after a failed app update. Simulator: a `clipboard.connect`
  scenario, and a paired simulator doesn't unpair on `pair:true` with a timestamp as Android does.
  Calls: `calls::rings_here()` hides KDE Connect's ringing pop-up whenever any phone is ready for calls
  (needs a matched-phone flag and a `notify.rs` change), a pop-up left over from before a restart has dead
  buttons, and with calls on two phones "Use this computer" moves the sound of the first call listed.
  Flatpak: the window's pin button stays hidden until the portal pin works on a real desktop.
  Done when: each is fixed or dropped with a reason.
- [ ] Q60 **Leftovers from the 2026-12-12 bug hunt** (#28): Settings > Agents, Recent activity: an entry from an earlier day reads "Yesterday 6:56 PM" and wraps onto two lines in the narrow time column; scheduled texts to a phone without the SMS
  plugin retry every 5 s (needs a "blocked" state); scheduled texts to a new recipient can't be seen or
  cancelled in the window; clipboard sync doesn't reconnect after the display goes away; X11 remote input
  types nothing for newlines and is slow for non-Latin text; desktop players muted for a call stay muted
  if Tether restarts mid-call; clear the link-preview cache on unpair; arrow keys between pictures in the
  viewer.

## Done

- 2026-12-13: builds and tests sped up across CI, Cargo, Rust tests, WebDriver window suites and Android
  Gradle (`t3/speed-up-builds-and-tests`): path filters and concurrency cancellation in CI, `rust` job
  without GTK + `cargo nextest` + `lld`, parallel 4-worker window/stand-in runner (`testing/ui/ci_window.sh`),
  no duplicate compiles in Release or Flatpak, unoptimized dev deps + trimmed crates/features, test-only
  timeout overrides with unit-tested production defaults, and Gradle build/configuration caching.
- 2026-12-13: after a service restart the phone reconnected but kept its battery and signal to itself
  for minutes: it took the new connection as a replacement for the old one and didn't restart its
  plugins. Tether now waits 1.5 s after start before reaching out, and reconnects once if no battery comes
  (Q63 checks it on the real phone).
- 2026-12-13: 1.3.0 released (#40), then 1.3.1 (#42) after the first real agent install on the
  owner's laptop: the 2-minute broadcast made a connected phone reconnect every 2 minutes; `tether
  update` now restarts the service; `tether-app --version`; INSTALL.md checks for an existing install.
  README rebuilt around pictures and a paste-to-your-agent install (INSTALL.md); every release gets the
  agent install block. Android unit tests run in CI. Test prune (#38), new repository key (#37).
- 2026-12-12 (nine parallel agents, one PR each): Q46 stand-in scripts fixed and five of them in CI
  (#26); bug hunt, 19 fixes including a phone being able to unlock the computer, idle polling, caches that
  only grew and a window that stopped hearing service events (#28); Flathub readiness, our own signed
  Flatpak repository and an aarch64 Flatpak (#27); AI agents through `tether mcp` with Settings > Agents
  (#29); Messages: clickable links, link previews, search across texts, faster long threads (#30); new
  look, Calls page, call window, contact pictures (#31); the Tether phone app release-ready and the
  default for phone apps (#34); feature switches, real Quit, 12 to 18 times fewer idle wakeups (#33).
- 2026-12-06 Q17a: the repo is public. Flatpak (Q17, our side): GNOME 51 runtime, adb and scrcpy bundled
  (no download for phone apps), store screenshots in the metainfo, Flathub's linter in the release build,
  notifications-to-phone stays hidden in the Flatpak (decision in docs/flathub.md). v1.2.0 released
  (https://github.com/mh-anwar/tether/releases/tag/v1.2.0), with #19 and #20.
- 2026-12-06 Q42/Q43/Q44 and test hygiene (#19): the Dec 3 batch merged in #15. Window flakes fixed at
  their cause: an app icon arriving while the window loads (or right after its notification) no longer
  leaves the letter badge, and a text scheduled for "now" no longer sticks in the thread; five other
  checks no longer fail when the window redraws mid-step. The interop `share_files` scenario passes:
  Tether sent empty files with a payload port, which hangs kdeconnect-kde's queue (nothing behind the
  empty file was saved). Test daemons listen on loopback only (`TETHER_BIND`), checked by
  `testing/ui/assert_hermetic.sh`. CI: the window job's flaky checks; pr-record skips dependency bots.
- 2026-12-05 Q37: the window CI job is required (no `continue-on-error`).
- 2026-11-26 Q23: the command palette is an ARIA combobox (active option announced, match count in a
  live region, Tab stays in the dialog); checked in `test_window.py` (branch `work/2026-11-26`).

- 2026-11-16 v1.1.0: phone apps open once each in their own window and close from the Apps page, Android 9
  phones share one "Phone screen" window (#8). Tray polish: right-click menu (Open Tether, Ring my phone,
  Send files, Pause notification pop-ups, Quit Tether) over dbusmenu and as our own menu on XEmbed bars;
  tooltip with phone, battery and unread count; NeedsAttention with unread; one-colour icon on GNOME/KDE
  panels; no X11 on Wayland; unread count on the dock icon; Settings note when GNOME has no tray (#9,
  `testing/ui/tray_e2e.sh`, `tray_xembed.sh`). Q36 take a photo with the phone's camera
  (`kdeconnect.photo.request`, shown only for phones that still offer it; saved to Downloads and shown) and
  Q14 notification app icons with a letter when the icon is missing (#10, stand-in phone only). Flatpak:
  manifest `packaging/flatpak/io.github.mh_anwar.Tether.yml`, a `flatpak` release job that attaches
  `Tether-x86_64.flatpak` (in SHA256SUMS), start at login through the Background portal, tray name under the
  app id, the bundle points at the releases page for updates, and options the sandbox can't deliver are
  hidden (#11, docs/flathub.md).
- 2026-11-16 v1.0.0: every KDE Connect feature people expect, both directions. Phone controls the computer
  (run commands, touchpad and keyboard, presenter, lock, volume, ring this computer, battery to the phone,
  #2); desktop players on the phone, pause on calls, this computer's notifications on the phone, complete
  sharing from the phone (#3); Files, Contacts, Keyboard and Devices pages, several phones, narrow layouts
  Q12 (#4); mDNS discovery Q7 and untrusted-input limits Q22 (#5); phone readiness checklist Q21 (#6).
  KDE Connect phone simulator (`tether_core::sim`) with an end-to-end suite against the real service, and
  CI on every PR (fmt, clippy, tests, WebDriver window tests) (#1, Q30).
- 2026-11-12 v0.3.4: Settings screen (Q11), tray icon (Q10).
- 2026-11-12 v0.3.3: text cache (Q28), screenshot Copy/Save (Q32), window speed (Q27), Photos page (Q33).
- 2026-11-12 Q27: window speed with 500 conversations and 1500 contacts (`testing/ui/perf_window.py`): one
  incoming text 540 ms -> 34 ms.
- 2026-11-12 v0.3.2: paired phone apps reconnect without mDNS (Q34).
- 2026-11-12 v0.3.1: phone found past firewalls, 6-digit-only code pairing, "Show details", new window
  replaces an outdated service.
- 2026-11-12 v0.3.0: auto-update, phone-apps pairing fixes.
- 2026-11-12 v0.2.0 released; owner installed it, paired the Samsung, texts and notifications work.
- 2026-11-11 Phone apps (Apps page, QR pairing, helper download, pin to the desktop's app menu),
  positioning, Flathub store listing.
- 2026-11-11 Packages (CI), start at login, warning + takeover when KDE Connect holds the port.
- 2026-11-11 Clipboard sync in the daemon; reconnect after sleep and network changes.
- 2026-11-11 Media: player card, `tether media`, phone's player on desktop media keys (MPRIS).
- 2026-11-11 Picture messages: thumbnails in threads, full picture or video on click, save to Downloads.
- 2026-11-11 Protocol core: discovery, TLS, pairing, payloads, plugins; verified against KDE Connect 26.08.2.
- 2026-11-11 Daemon with local API, CLI, desktop notification mirroring, auto-redial.
- 2026-11-11 Messages window with notifications column, codes, Ctrl+K, drop to send, dark theme.
