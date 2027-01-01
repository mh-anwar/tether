# Decisions

- **New desktop side, not a fork.** KDE Connect's desktop app is tied to KDE Frameworks, Valent to GNOME; the
  goal is one app for every desktop. The phone keeps the stock KDE Connect app, so protocol compatibility is the
  contract. A fork of the Android app is reserved for features the protocol can't carry (call control).
- **Rust, rustls with `ring`.** No OpenSSL or CMake needed to build; `ring` avoids aws-lc's build tools.
- **Accept any certificate in the TLS handshake, pin afterwards.** KDE Connect has no CA; trust is the
  certificate pinned at pairing. Handshake signatures are still checked so the peer must own its key.
- **Daemon + local socket API.** The phone link must survive the window being closed; the UI and CLI are
  clients of `tether daemon` over a user-only Unix socket.
- **Active redial.** Paired phones that drop are redialed at their last address every 15 s, with a unicast
  announcement, instead of waiting for broadcasts. Broadcast doesn't cross VPNs and is flaky on some Wi-Fi.
- **Calls and screen mirroring are separate channels.** KDE Connect only reports calls; audio and answering
  go over Bluetooth hands-free (the way Phone Link does it). Screen and apps use Android's wireless
  debugging (scrcpy-style), which needs no root.
- **Calls through PipeWire's telephony D-Bus service, not oFono or our own HFP stack.** PipeWire 1.4
  (March 2025) speaks HFP as the hands-free unit itself and publishes `org.pipewire.Telephony` on the
  session bus, on by default (native backend, roles `hfp_hf` + `hfp_ag` by default). The sound already
  goes through the desktop's PipeWire, so there's nothing to route. oFono would need a system service,
  root setup and its own audio path; talking HFP ourselves would fight PipeWire for the RFCOMM profile.
  Cost: needs PipeWire 1.4+ (Ubuntu 25.04, Fedora 42, Debian 13, Arch); older systems get setup steps.
- **Call mute mutes this computer's default microphone (wpctl, else pactl), not the call.** HFP leaves
  muting to the headset and PipeWire's telephony API has none; muting the microphone is what a headset's
  button does. Shelling out to the tools every PipeWire desktop has avoids linking an audio library.
  Tether gives the microphone back after the call only if it muted it, so a microphone muted before the
  call stays muted. Mute is hidden where neither tool exists (some Flatpak runtimes). Ruled out: lowering
  the HFP microphone gain (AT+VGM is a hint the phone may ignore, and it isn't silence).
- **Window: Tauri with plain HTML/CSS/JS, no npm or bundler.** Uses the system WebKitGTK (small binary), and
  the UI builds with cargo alone. Phone text is only ever inserted as text, never as HTML.
- **The window is a client of the daemon** and starts it if needed; the daemon holds an exclusive lock
  (`daemon.lock`) so two copies can never share one identity.
- **Packages built on GitHub Actions, Ubuntu 22.04** (`.github/workflows/release.yml`): this box has glibc
  2.43, so binaries built here won't run on most laptops. Tauri's bundler makes .deb, .rpm and AppImage; a
  tarball with `packaging/install.sh` covers installs without admin rights.
- **Start at login by default**, like Phone Link: systemd user unit (i3 and other bare WMs don't run XDG
  autostart), falling back to XDG autostart. Not started on enable: the window's daemon may be running.
- **Clipboard sync lives in the daemon**, not the window, so it works with the window closed. The window
  only copies itself when the daemon reports it can't.
- **Wake/network detection by polling /proc**, not logind or NetworkManager D-Bus signals, so it behaves the
  same on every desktop.
- **Build the same package set every time** (`-p tether -p tether-app`): building them separately changes
  dependency features and recompiles everything (5 min instead of 1 s).
- **Phone apps through adb + scrcpy, not our own video pipeline.** scrcpy already starts an app on a
  virtual display (`--new-display --start-app`, scrcpy 3.0+, Android 10+) and opens a fast native window
  with sound; rewriting that buys nothing. Tether owns the parts scrcpy lacks: QR pairing, finding the phone,
  the app list, errors in plain words. Helpers come from `TETHER_ADB`/`TETHER_SCRCPY`, our download, next to
  the binary, then PATH.
- **Chosen (2026-12-06): phone apps without wireless debugging through the companion app "Tether Screen"**
  (design: companion-app.md). Pairing goes as a link over the KDE Connect connection rather than a QR
  code: it is already trusted, and the phone needs no camera scanner. Frames are JPEG rather than H.264
  so no desktop needs a video decoder. The proposal it came from:
- **Proposed (2026-11-19): phone apps without wireless debugging.** The owner finds
  Developer options and Wireless debugging too much to ask. Options weighed:
  - A small optional companion app, "Tether Screen" (recommended). MediaProjection streams the screen or
    a single app (Android 14+ can share one app), an AccessibilityService taps and types, and launching an
    app is an ordinary intent. It pairs through the existing KDE Connect trust (a QR from the Apps page), so
    there's no Developer options and no reconnect after a reboot or network change. Costs: a second app on
    the phone (KDE Connect stays as it is for everything else); Android 14+ asks "Start now" on the
    phone each time a sharing session starts (Phone Link skips this only because Samsung preinstalls it
    with system rights); and Play Store review of accessibility use, so F-Droid and a direct download first.
    Keep adb + scrcpy as an "Advanced" path for people who already use it.
  - Ruled out: Shizuku (needs wireless debugging or root to start), a USB cable once then `adb tcpip`
    (still Developer options, lost on reboot), Samsung DeX or Link to Windows (closed, Windows only),
    KDE Connect itself (its Android app has no screen sharing).
  - Cheap stopgap if the owner wants it first: after the first pairing, keep adb listening on a fixed port
    so Wireless debugging doesn't have to be switched on again until the phone reboots.
- **The Tether app becomes the default way to phone apps (2026-12-12)**, adb + scrcpy the advanced one.
  Evidence: the whole flow ran end to end on an Android 16 emulator against the real daemon and window
  (`testing/ui/test_screen_emulator.py`: pairing by link, app list, launch, picture, taps, typing,
  rotation, airplane mode on and off, the app's process killed, Stop sharing, a refused consent, a
  force stop). The adb path needs Developer options, a pairing code and Wireless debugging switched on
  again after every reboot; the Tether app needs four one-time screens and a "Start" per session. Not
  yet seen: a real phone (Samsung's battery manager, One UI's own wording), so the phone app guides
  through the Samsung settings and the switch stays one tap away. Rejected: keeping it experimental
  until a real-phone check, because nothing on the emulator failed and the adb path stays one click away.
  A phone already paired over wireless debugging keeps that until the Tether app is paired.
- **The phone app is called "Tether"** (package `app.tether.screen` and `tetherscreen://` kept: a new
  package id would make Android treat it as another app, and a new scheme breaks links sent by older
  computers). Desktop copy says "the Tether app on your phone"; the protocol and code keep "Tether Screen".
- **One version for the computer and the phone**, from the release tag (Cargo.toml in source builds);
  versionCode = major*10000 + minor*100 + patch. Separate versions would need their own tags and
  release notes for an app that only ever ships together with the desktop one.
- One window per app, and Android 9 still works. A second click on an open app doesn't start another
  virtual display (each costs the phone memory and its own encoder); it says the app is open. Phones
  without virtual displays (before Android 10) get the apps on the phone's own screen in one shared
  window rather than an error, and the Apps page says so.
- **One-click helper download, pinned and checksummed** (scrcpy 5.0.1 static build, includes adb), because
  Ubuntu 24.04 and Debian 12 ship scrcpy 1.25, too old for app windows. Flatpak will bundle them instead.
- **Ask the phone directly as well as adb's multicast DNS**: we already know its IP from KDE Connect, and a
  reply to our own unicast query passes stateful firewalls that drop multicast. Hand-written DNS (~150
  lines) rather than a DNS crate: only PTR and SRV are needed.
- **Updates verified by the release's SHA256SUMS over HTTPS, not signed**: the checksum catches a damaged
  download; trust rests on GitHub and TLS, the same as the manual download it replaces. Signing (minisign)
  is the next step if releases ever come from elsewhere. Updates use curl/wget rather than an HTTP crate,
  like the helper download, to keep the daemon small.
- **Self-update only where no password is needed** (AppImage, `install.sh` folder); packages get their
  installer opened, never a silent `sudo`.
- **Several adb devices and none at the phone's address: refuse**, never guess, so apps can't open on an
  emulator or another phone while the window names yours.
- **Look (2026-12)**: calm layered surfaces (cards on a soft canvas) with the logo's blue as the only
  accent; no web fonts, blur or gradients (they cost frames and downloads); soft initials avatars over loud
  solid colours; a sidebar rather than Phone Link's top tabs because Tether has eight pages, not two.
- **Call window opens by itself only when Tether isn't in front**, and not for ringing calls (they already
  pop up with Answer and Decline); otherwise the card's pop-out button opens it. Two call UIs on one
  screen read as a glitch.
- **Positioning**: Tether's reason to exist is what other KDE Connect desktops can't do (phone apps, calls),
  not a nicer copy of what they do. See positioning.md.
- **Features can be turned off, and off means stopped** (Settings > Features, 2026-12): the feature's
  packet types leave our capabilities (the phone unloads its plugin), the service drops them and refuses to
  send them, and its daemon task doesn't start. Hiding a page alone would leave the phone syncing texts and
  the cache growing. Contacts stay on whatever is off: calls, notifications and the Contacts page use names.
- **Messages stays on by default.** Phone Link and KDE Connect both lead with texts, and texts are what
  people find missing on Linux; once the phone is linked the cost is small (texts come when they change,
  not on a timer). Turning it off is one switch in Features for the people who don't use it.
- **Feature changes restart the service** instead of applying live: capabilities only reach the phone in
  the identity exchange when it connects, so a reconnect is needed anyway, and one start-up path is
  simpler than stopping and starting each subsystem.
- **Keep running in the background is on by default**: the tray, texts and notifications are why Tether
  runs at all. Off, the close button quits everything (service and tray), for people who only want the
  phone while the window is open.
- **Event-driven over polling, where the platform gives events** (2026-12; numbers in performance.md):
  XFixes for the X11 clipboard, `pactl subscribe` for volume, NameOwnerChanged for the tray watcher and
  calls services, narrow D-Bus match rules for desktop players. Kept on timers: Wayland's clipboard (no
  change signal for background apps through arboard), and the service's 5 s maintenance tick (pair
  timeouts, redials, sleep and network checks; replacing it needs netlink and logind together, see
  performance.md).
- **Two-factor secrets only on the phone** (authenticator.md): the computer asks for codes over the phone
  app's link and gets codes, never secrets, so a copied laptop disk or a desktop backup leaks nothing.
  Accounts added on the computer go straight to the phone. The computer can't delete or rename accounts.
- **One importer, on the phone**: export files live on the phone (Aegis, 2FAS), and two copies of every
  parser (Kotlin and Rust) would drift. The computer sends file bytes to the phone's importer. Rust keeps
  only `otpauth://` and migration parsing, for the test double and `tether code`.
- **Agents get authenticator codes without asking by default** (owner's decision, 2026-12-12; first built
  with the phone asking before every agent code). "Two-factor codes" in Settings > Agents is on by
  default (agents still need "Let agents use my phone", off by default); "Ask on my phone before an agent
  gets a code" (off) puts `confirm: true` on the request. The phone asks when `confirm` is set or its own
  "Confirm on this phone" is on; `from` stays in the protocol so the question says who asked. A phone app
  from before `confirm` still asks for every agent request.
- **Unknown callers count as agents**: `from` missing or unknown means `agent`, so a new caller gets
  whatever an agent gets, including the phone's question when it's asked for.
- **Codes run in a `connectedDevice` foreground service**, not the accessibility service: codes must work for
  people who never turn that on, and it is the type Android allows for a link to a paired device. It only runs
  while the accessibility service is off (2026-12-22): the owner disliked its permanent notification, and that
  service keeps the app reachable without one.
- **Aegis vault for backups**: the owner's current app, a documented format, and a way back at any time.

## Agents (`tether mcp`, 2026-12)
- **MCP over stdio, written with serde_json, not the official Rust SDK (rmcp).** The server is one
  request loop and four methods (~250 lines); rmcp would add a macro framework, schemars and its own
  transport layer to a daemon we keep small, and would pin us to its protocol versions. Both eras are
  served: `initialize` (2025-11-25 and older) and the handshake-free 2026-07-28 requests (`_meta`
  version, `server/discover`). Revisit if MCP grows features we want (elicitation, tasks).
- **The service decides, `tether mcp` only translates.** Each tool call is one `agent_call` on the
  local socket; permissions, the Allow/Deny pop-up and the activity list live in `agents/mod.rs` inside
  the service, so a changed or buggy MCP process can't skip them. A socket connection that has made an
  agent call may make nothing else (no `settings_set` from an agent). Honest limit: any program running
  as the user can open the same socket or run `tether sms`; the switches control what Tether's agent
  tools do, they are not a sandbox against an agent that already has a shell.
- **Off by default.** Phone status needs only the main switch. Ringing, media control and apps require
  separate opt-ins so an agent can control playback without also opening apps. Turning access off
  cancels pending work, including unanswered approval prompts. Re-enabling never resumes an old call.
  "Read messages and notifications" (texts, notifications, contacts),
  "Send texts" and "Files and clipboard" are separate because they leak or act very differently.
  Contacts sit with reading: a contact list is as personal as the messages.
- **Separate viewing from input.** An agent that describes a screen can work without permission
  to tap anything. All screen tools use the visible Phone screen session so Android can ask for sharing
  and the user can end it from the window. Waiting for consent returns immediately and never
  schedules an action against a future screen.
- **"Ask me before an agent sends a text", on by default.** A desktop pop-up (the notify code path,
  notify-rust) shows who wants to send what to whom, with Allow and Deny. Deny, closing it, no answer
  in 60 s, or no notification server at all means not sent; the agent is told which. The pop-up shows
  the text so the person can judge it; that is the screen, not a log.
- **Debugging hands over adb itself, not a set of tools** (2026-12-22). Agents already know adb; wrapping
  install, logcat, screenshots and shell would cover less and hide nothing, since shell alone is full
  control. So one tool, one switch, off, with copy that says it is full control.
- **A server reaches the phone through this computer's adb over SSH**, not by pairing with the phone itself.
  Pairing each server needs the phone in hand and a route to it, and its key stays trusted on the phone; the
  link ends with the switch. A Unix socket, not a port: any account on a shared server can open a loopback
  port. Never through SSH connection sharing: the forward outlives our process there.
- **Recipients by number or exact contact name only.** A name with several numbers, or no exact match,
  is refused with the choices, never guessed: a wrong recipient can't be unsent.
- **Activity list: when, which agent, which tool, allowed/denied/cancelled/didn't work.** Last 30 in
  `data/tether/agent-activity.json` (0600), shown live in Settings > Agents. Never message text or
  clipboard contents; the log line at info has the same fields. The phone's clipboard for
  `get_phone_clipboard` is kept in memory only.
- **The phone's clipboard is what it last shared.** KDE Connect has no "read the phone's clipboard"
  request, and Android 10+ only sends it on the person's tap, so the tool says that when it has nothing.
- **Sign-in codes in texts and notifications are readable by agents** (owner's decision, 2026-12-12;
  first built hidden). The owner doesn't treat one-time codes sent by text as sensitive, and agents
  signing in on the owner's behalf need them. "Read messages and notifications" covers them like any
  other text. The authenticator's codes still go through their own switch (`agents_codes`, on by
  default since the same day; the phone's yes only when asked for, see Two-factor codes above).

## Calls: what PipeWire's telephony service does (read from PipeWire master, `spa/plugins/bluez5/backend-native.c`, 2026-11)
Kept here because `calls.rs` and the fakes (`testing/ui/fake_telephony.py`, the unit-test fake) depend on it.
- Methods reply when the phone says OK and state changes follow as signals; errors are
  `org.pipewire.Telephony.Error.{Failed,NotSupported,InvalidFormat,InvalidState,InProgress,CME}`.
  Answer works only on "incoming", SendTones only with "active"; Dial takes `0-9 A-D # * + ,` up to 80
  characters; `HangupAll` with no call never replies; a Bluetooth drop removes calls without a
  "disconnected" state; call ids are reused.
- Keypad: PipeWire passes the string straight into one AT+VTS, which takes a single key, so `SendTones` goes one
  key at a time. Switching to a held call is `SwapCalls` (`HoldAndAnswer` needs a waiting call).
- `Call1.Hangup` works in every state (CHUP, CHLD=1 or CHLD=0 as fits). There is no Hold button for a single
  call: PipeWire only sends AT+CHLD=2 from `SwapCalls` with a held call or `HoldAndAnswer`. Revisit if PipeWire adds it.
- Real PipeWire may update its objects only after replying; calls are re-read after every action and once more
  after a poke, so the second round covers that. Check on a real phone.

## Our own Flatpak repository (2026-12-12)

- Store-style installs before (or instead of) Flathub: a signed repository on GitHub Pages, made from
  each release's `.flatpak` bundles (docs/flatpak-repo.md). Built afresh each time with only the newest
  commit: clients pull just the commit a ref points at, and the site stays small. Keeping history in a
  `gh-pages` branch would grow forever for no gain.
- Signing key without expiry, private half only in a GitHub secret: an expiry would break updates for
  everyone the day it passed unless rotated in time, and a copy on a machine is one more place to leak.
  Losing the secret means asking people to install the `.flatpakref` again.
- A Flatpak without adb and scrcpy (Flathub's build, aarch64) offers only Tether Screen and never
  downloads helpers: a sandboxed app that downloads and runs programs is what Flathub reviewers reject.
## Link previews: fetched by the computer, for every link (2026-12)
- **Who fetches**: the computer, when the text is on screen. KDE Connect carries only the text, so there is
  no sender-side preview to use (Signal's way). The window's page has no network (CSP), so the service
  fetches with curl, like updates, rather than linking an HTTP and TLS stack into the daemon (reqwest is in
  the tree only for Tauri, without TLS or root certificates; adding them was more than the feature needs).
- **Every link, one switch, on by default** (owner's decision, 2026-12-12, like Google Messages: one
  "Automatic previews" switch, on, the same for every sender). `link_previews` is a switch, "Show link
  previews" in Settings > General. First built as contacts / all / off with a "Show preview" button for
  unknown senders, because opening a link tells its server this computer's address and that the text was
  read; older configs keep working ("contacts" and "all" read as on, "off" as off). The fetch guards below
  are what keep a stranger's link harmless.
- **The card shows the link's own host, not the page's `og:site_name`**, so a page can't claim to be a bank.
- **Safety lives in the service** (`linkpreview.rs`): only public addresses, pinned against DNS rebinding,
  every redirect checked, size and time caps, pictures re-encoded. The window only decides which links to ask
  for; `open_url` refuses everything but http, https and mailto, so a text can't open a file or a handler.

## Installs are written for agents (owner's direction, 2026-12-12)

- **Most people will have an agent install Tether**, so `INSTALL.md` is written for agents: what to check,
  which install fits, a check after each step, and which steps are the user's (only the phone side). The
  README leads with pictures, a few highlights and one line to paste to an agent; the long feature list,
  the manual install (in a collapsed block) and the command line come after.
- **Every release ends with the same install block** (`packaging/release-notes-agents.md`, added by
  `release.yml` once per release), so an agent reading the release page knows what to do.
- **Agents don't grant themselves access**: INSTALL.md tells them to register `tether mcp` but leave
  Settings > Agents to the user and name the switch a task needs.

## A calmer window (owner's direction, 2026-12-13)

- **Three columns, not four**: notifications are a drawer over the right edge, opened from a bell with
  the count. The bell sits next to the phone's name in the sidebar, not in the Messages header as the
  first sketch had it, because the drawer has to open from every page and only the sidebar is on all of
  them. It starts closed in every window (no remembered state), as a drawer left open would cover the page.
- **Seven pages in the sidebar**: Devices and Keyboard became Settings tabs (`showView('devices')` and
  `showView('keyboard')` still work and open the tab), Contacts opens from a new message and from Calls,
  Ring and Ping moved to the "..." menu next to the phone's name, and the hints moved to tooltips.
- **The music row stays while a song is paused**, not only while it plays: hiding it on pause would take
  away the button that was just pressed.

## The window moves to GPUI (2026-12-13)

- **Why**: the owner's rule was "move only if it's faster", and the Messages test (docs/gpui-spike.md)
  was faster on every measure here: a third of the memory, first frame 5x sooner, one process instead of
  three, conversation updates 9-30x quicker. Supersedes "Window: Tauri with plain HTML/CSS/JS" above
  once the move is done.
- **Whole window, not screen by screen inside it**: GPUI can't host a WebKit page or be hosted in one, so
  the GPUI window is built beside the old one and replaces it in one release.
- **Not chosen**: GTK 4 + libadwaita (a native look, but a second rewrite of the design and weaker on
  i3 and other bare window managers); staying on WebKit (it costs most of what Tether uses while open).

## Spam: sorted on the computer, with rules (2026-12)
- **Why at all**: Google Messages keeps its spam verdict in its own database. Android's text store has no
  field for it, so KDE Connect sends spam like any other text.
- **Rules, not a model or an online list**: rules can be read and tested, and no text or number leaves the
  computer. They miss some spam; the Spam button covers those, per sender.
- **Hidden, never deleted**, and only for strangers the user never wrote to: a wrongly hidden text costs more
  than a spam text shown. A sign-in code without a link is never spam.
- **A pop-up isn't filtered by the rules**: the phone's texting app shows none for its own spam, so a
  pop-up means the phone thinks the text is fine.
- **Not chosen**: treating a text without a phone notification as spam. The phone also shows none while
  the conversation is open or notifications are off, so real texts would vanish.

## Chats: notifications first, then Telegram and Signal properly (2026-12)
- **In Messages, not a page of its own** (owner's decision, 2026-12-24): one list of people, with the app named on
  each row and a filter.
- **From notifications first**: all three apps at once, with no sign-in and nothing the apps could object to. The
  price is no history, no new chats, and nothing written on the phone.
- **WhatsApp stays that way**: it has no API for personal accounts, and people report bans for unofficial clients.
- **Next**: Telegram through its own API (needs our `api_id` from my.telegram.org), then Signal as a linked device
  (presage; AGPL, and old builds stop being accepted after about 90 days).

## Wireless debugging: turned back on by the phone app (2026-12)
- Android switches it off when Wi-Fi drops or changes and after a restart. The phone app may switch it on again
  once adb granted it `WRITE_SECURE_SETTINGS`; Tether grants it on the first connection.
- **Only while "Debug my phone" is on**, and only when the computer asks: an app that keeps debugging on for
  itself would be a trap for someone who set it up once and forgot. Developer options off is respected.
- **Not chosen**: `adb tcpip 5555`, which survives a Wi-Fi change but leaves a fixed port open on every network.

## Yggdrasil sign-in approval

The service that can release the code must ask each time. A second prompt in the
password manager would ask the same question twice. The agent API can return whole
messages and accepts partial authenticator labels. Instead a private socket checks
the running password manager's process against its desktop socket. The installed
Tether window alone reviews the request and chooses among matches. The service uses
Android's incoming message timestamp, so downloading an old conversation does not
make it new. The two devices need synchronized clocks. See [setup](agents.md#approve-a-yggdrasil-sign-in).
