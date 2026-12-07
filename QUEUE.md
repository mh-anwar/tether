# Work queue

The single list of what to do next, in priority order. Read it at the start of a session; update it before
finishing (move items, add what you found, note what's waiting on the owner). Detail lives in `docs/`.

Item format: `- [ ] Q<n> **Title**: what and why. Done when: the check that proves it.`
Status marks: `[ ]` open, `[~]` in progress (say who/which branch), `[x]` done (move to Done with the date).

## Waiting on the owner

- Q20 **Launch plan** (docs/positioning.md, "Going viral"): order agreed: public repo (done), Flathub,
  demo video, then posts. 2026-12-06: Flathub is the owner's own step (Q17); v1.2.0 is the release to
  launch with. Next for the owner: Flathub by hand or our own Flatpak repo (Q47), then the demo video.
- Q17 **Flathub submission, by the owner** (docs/flathub.md, "Flathub's rules"): Flathub forbids
  agent-written manifests and agent-opened or agent-answered submission PRs, wants AI-generated parts of
  the app disclosed, everything built from source, and a longer public history. Owner decides: submit
  personally now (expect questions on history and AI use), wait a few months of public releases, or ship
  our own Flatpak repo first (Q47).
- [~] Q39 **Phone apps without wireless debugging** (2026-12-06): the companion app "Tether Screen"
  (android/tether-screen, docs/companion-app.md) and the desktop side are built, behind Settings > Phone
  access > "Use Tether Screen (experimental)". Verified on an Android 14 emulator against the real daemon
  and window: pairing, app list with icons, launch, live picture, taps, typing, back/home, scrolling,
  rotation, turning sharing down, reconnecting. adb stays as the Advanced path. Waits on the owner: a
  release (or pre-release) so the APK gets attached (android.yml does it), then install it on the phone
  and try the steps; then decide whether the switch stops being experimental. The release signing key is
  backed up outside the repo and stored as GitHub secrets (TETHER_SCREEN_*).
- Q40 **Logo**: "Links" is applied; "Orbit" and "Leash" are in docs/logo/ (sheet.png). Owner to confirm.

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

## Next

- [~] Q41 **Window redesign** (2026-11-19): tabbed Settings, Devices page that leads with what needs
  fixing, Notifications panel closed until opened, draggable column widths, Quit in Settings and Ctrl+K,
  tray tooltip names the right-click menu. Checked by the WebDriver tests and screenshots under Xvfb.
  Done when: the owner is happy with it on their laptop.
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
- [ ] Q47 **Our own Flatpak repository** (idea, 2026-12-06): CI builds and signs a Flatpak repo, served
  from GitHub Pages, installed from a `.flatpakref` link; GNOME Software and Discover then update Tether
  like a store app. Gives store-style installs without Flathub. Done when: a fresh desktop installs from
  the link and gets the next release as an update.

## Later

- [ ] Q13 **Drag-and-drop send** verified for real (needs a session with a window manager or the owner).
- [ ] Q18 **Real app icons for every app**: icons come from notifications, and from Tether Screen when it's
  in use (every launcher app). Left: the adb path still shows letters for the rest; pull icons over adb.
- [ ] Q24 **Phone-app workspaces** (idea): "Work" opens several pinned phone apps at once; dropping a file
  on a pinned app opens it in that app on the phone.
- [ ] Q16 **Forked Android app** only if a feature can't go through KDE Connect (for example call control
  without Bluetooth).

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
- [ ] Q46 **Two stand-in test scripts fail on this box before any change** (2026-12-06):
  `testing/media/e2e.py` (the desktop stand-in never becomes ready) and `testing/computer/test_computer.py`
  (times out waiting for its first step, needs `python-xlib`). Both fail the same way on `main`.
  Done when: each passes here or is removed from docs/testing.md.

## Done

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
