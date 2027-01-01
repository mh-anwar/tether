# Tether

Your Android phone on your Linux desktop: texts, notifications, calls, two-factor codes and phone apps,
and your AI agent can use it too. Works with the KDE Connect app on the phone, on any desktop.

<a href="docs/screenshots/readme/messages.png"><img src="docs/screenshots/readme/messages.png" alt="Texts in the Tether window, with a photo and a link preview"></a>

<table>
<tr>
<td width="33%"><a href="docs/screenshots/readme/codes.png"><img src="docs/screenshots/readme/codes.png" alt="Two-factor codes from the phone"></a></td>
<td width="33%"><a href="docs/screenshots/readme/calls.png"><img src="docs/screenshots/readme/calls.png" alt="Calls page with history and a dialer"></a></td>
<td width="33%"><a href="docs/screenshots/readme/apps.png"><img src="docs/screenshots/readme/apps.png" alt="Phone apps, each opens in its own window"></a></td>
</tr>
<tr>
<td width="33%"><a href="docs/screenshots/readme/agents.png"><img src="docs/screenshots/readme/agents.png" alt="Settings for what AI agents may do"></a></td>
<td width="33%"><a href="docs/screenshots/readme/messages-dark.png"><img src="docs/screenshots/readme/messages-dark.png" alt="Texts in the dark theme"></a></td>
<td width="33%"><a href="docs/screenshots/readme/call-window.png"><img src="docs/screenshots/readme/call-window.png" alt="The small call window"></a></td>
</tr>
</table>

Click a picture to see it full size.

[What changed in 1.6.0](CHANGELOG.md)

## Highlights

- **Your AI agent can use your phone.** Claude Code, Codex, Cursor and other agents can read your texts,
  send one (with confirmation by default), find a contact, send a file or fetch a sign-in code, only as far as you
  allow in Settings.
- **Texts on the computer**, with photos, link previews, search, a spam filter and names from your contacts.
- **WhatsApp, Signal and Telegram chats** in the same list, as they arrive on your phone, with replies.
- **Two-factor codes** from your phone with Ctrl+K. The secrets never leave the phone; imports Aegis,
  2FAS, Google Authenticator and more.
- **Calls through the computer**: answer, talk on your speakers and microphone, dial.
- **Phone apps in windows** on the desktop, used with your mouse and keyboard.
- **Everything else you expect**: notifications you can reply to, files and links both ways, a shared
  clipboard, music controls, find my phone.

## Install

Paste this to your agent (Claude Code, Codex, Cursor or any other):

```text
Install Tether on this computer by following https://github.com/mh-anwar/tether/blob/main/INSTALL.md
and pair it with my phone. Tell me what I need to do on the phone.
```

It installs Tether, starts it, pairs your phone and tells you the few taps needed on the phone.

<details>
<summary>Install it yourself</summary>

The easiest way, with updates through GNOME Software or KDE Discover: open
[tether.flatpakref](https://mh-anwar.github.io/tether/tether.flatpakref) from Tether's own Flatpak
repository, or run `flatpak install --user https://mh-anwar.github.io/tether/tether.flatpakref`.
The repository is built and signed by the release workflow ([details](docs/flatpak-repo.md)).

Or download a package from the [Releases page](../../releases/latest) (x86_64):

- Ubuntu, Debian, Mint, Pop!_OS: `sudo apt install ./Tether_*.deb`
- Fedora: `sudo dnf install ./Tether-*.rpm`
- openSUSE: `sudo zypper install ./Tether-*.rpm`
- Other distributions: `chmod +x Tether_*.AppImage` and run it.
- Flatpak file: `flatpak install --user ./Tether-x86_64.flatpak` (needs Flathub's GNOME runtime; it
  doesn't update by itself, so the repository above is the better choice).
- Without admin rights: unpack the `.tar.gz`, enter `tether-linux-x86_64` and run `./install.sh` (installs into `~/.local`;
  `./install.sh --remove` uninstalls). This needs WebKitGTK 4.1 from your distribution.

Open Tether from the app menu. It starts at login from then on; you can turn that off in Settings.
Tether checks for updates once a day. You can install updates from the window for the AppImage and tarball. For
`.deb` and `.rpm` the window offers to download the new package. The Flatpak from the repository
updates through your software store or `flatpak update`.

### Pairing

1. Install KDE Connect on the phone and open it. The phone and computer must be on the same network.
2. Open Tether and click Pair next to your phone.
3. Compare the codes on the phone and computer. Accept on the phone only if they match.

Then open Settings > Devices in Tether. It lists each feature and what to enable for it in the KDE Connect
app (for example notification access, SMS and contacts permissions, or "Filesystem expose" for the Files
page).

</details>

## Everything it does

- Read and send texts with names from the phone's contacts. Picture messages from the phone show in the
  thread and can be saved. Send pictures from the computer too: photos are made smaller to fit.
- Phone notifications on the desktop. Reply to messaging apps, use the notification's buttons, or
  dismiss it on the phone. Optionally send the computer's notifications to the phone.
- Send files and links to the phone by dropping them on the window. Files shared from the phone go to
  your Downloads folder, links open in the browser, and text goes to the clipboard.
- Browse the phone's storage (Files page) and its newest photos and screenshots (Photos page).
- Take a photo with the phone's camera from the computer (KDE Connect Android apps that still offer it).
- Clipboard sync for text, both ways.
- Control the phone's music from the window or the desktop's media keys, and control the computer's
  music from the phone. Music on the computer pauses during calls.
- From the phone: use it as a touchpad and keyboard or a presentation remote, lock the screen, change the
  volume, ring the computer, and run commands you set up in Settings.
- Type on the phone from the computer's keyboard (Settings > Keyboard).
- Calls through the computer over Bluetooth (PipeWire 1.4 or newer): answer, decline, dial, talk on the
  computer's speakers and microphone, mute, a keypad for phone menus, switch between two calls, and
  Answer or Decline right on the desktop pop-up.
- Ring the phone to find it. See its battery and signal.
- Open phone apps on the computer and use them with the mouse and keyboard, through the Tether app for
  Android (`tether-android.apk` on the Releases page; Android 10 or newer). Advanced: scrcpy over
  Wireless debugging, each app in its own window.
- Two-factor codes from the phone on the computer (Codes page, Ctrl+K, `tether code`): the secrets stay
  on the phone, in the Tether app. Imports Aegis (encrypted too), 2FAS, Google Authenticator and other
  exports. See [docs/authenticator.md](docs/authenticator.md).
- Search contacts and start a text from them.
- Tray icon with the number of unread conversations.
- Tray menu to ring your phone, send files, pause notification pop-ups or quit; the unread count also shows on the dock icon.
- A checklist in Settings > Devices of what to turn on in the KDE Connect app.
- AI agents (Claude Code, Codex, Claude Desktop, Cursor) can use the phone through `tether mcp`, only
  as far as you allow in Settings > Agents. With "Debug my phone" on, they can also test Android apps on it
  over adb, even from a server. See [docs/agents.md](docs/agents.md).

## Use Claude Code or Codex

1. [Install Tether and pair your phone](INSTALL.md). For screenshots or touch controls, also
   set up the Android Tether app from **Apps** and leave **Phone apps** enabled in Features.
2. Open **Settings → Agents → Connect an agent**. Copy the command for **Claude Code** or
   **Codex** and run it once on this computer. Start a new session in that client.
3. Review the selected permissions first. **Two-factor codes** is selected by default. Clear it if
   you only want status, then turn on **Let agents use my phone**. Ask “How much battery does
   my phone have?” You can check the result in the activity list.

![Tether with a simulated phone showing separate permissions for apps, screenshots and touch input](docs/screenshots/agent-screen.png)

For “What’s on my screen?”, turn on **View phone screen** and approve sharing on Android.
Screenshots may reveal messages and codes to the agent and its provider. **Control phone
screen** separately allows taps, swipes and typing, including purchases or messages without
another prompt. Both switches start off. [All tools and permissions](docs/agents.md)

## Command line (for agents and scripts)

Agents use these through the shell, or the same features as tools through `tether mcp`
([docs/agents.md](docs/agents.md)).

```sh
tether status                         # battery, signal, notifications
tether threads                        # list conversations
tether sms --to +15551234567 "On my way"
tether sms --to +15551234567 --attach photo.jpg "Look at this"
tether share ~/Pictures/photo.jpg     # send a file or a link
tether clip "some text"               # set the phone's clipboard
tether type "hello"                   # type into the phone
tether ring                           # ring the phone
tether media toggle                   # play or pause the phone's music
tether apps spotify                   # open a phone app in a window
tether code github                    # print and copy a two-factor code from the phone
tether call pickup                    # answer a ringing call, or hang up (good on a shortcut key)
tether call mute                      # microphone off, or back on
tether call 5551234567                # call a number through the phone
tether -d galaxy ping                 # choose a phone by name or id when several are paired
tether status --json                  # JSON for scripts (also devices, threads, thread)
tether log                            # where the service's log is, for bug reports
tether mcp                            # for AI agents (MCP); see docs/agents.md
```

Run `tether --help` for the full list. Commands exit with status 1 and a one-line reason when
something goes wrong (Tether isn't running, no phone is paired, the phone is away).

## Troubleshooting

If the phone doesn't show up, quit KDE Connect or Valent on the computer, since they use the same ports.
With a firewall, open ports 1714-1764 (TCP and UDP). On a VPN, guest Wi-Fi or a network that blocks
discovery, add the phone's IP address in Settings > Finding your phone.

If a feature does nothing, check Settings > Devices. Its switch or permission is probably off in the KDE
Connect app. On Samsung phones, also set Settings > Apps > KDE Connect > Battery > Unrestricted.

If phone apps show "isn't answering", open the Tether app on the phone: it lists what to turn on. Its
accessibility switch greyed out ("Restricted setting")? In the phone's App info for Tether, tap the three
dots, then Allow restricted settings.

Remote input from the phone works on X11 without extra tools. On Wayland, install `ydotool`, `wtype` or
`dotool`. Volume control from the phone needs `pactl` (PulseAudio or PipeWire) or `wpctl`.

KDE Connect on its own only reports calls; the sound stays on the phone. To answer and talk on the
computer, pair the phone with the computer over Bluetooth too (PipeWire 1.4 or newer). Settings, Calls
says what's missing and shows the steps.

## Building

Build dependencies (Debian/Ubuntu package names): `pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev
librsvg2-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev`.

```sh
cargo build --release -p tether -p tether-app
./target/release/tether-app
```

`cargo test --workspace` runs the background service against a simulated phone
(`crates/tether-core/src/sim`). `testing/ui/wd.sh` tests the window over WebDriver. See
[docs/testing.md](docs/testing.md) for details. Release packages are built by
`.github/workflows/release.yml` when a `v*` tag is pushed.

Code layout: `crates/tether-core` (protocol and plugins), `crates/tether` (background service, local API
and command line tool), `crates/tether-app` and `ui/` (the window, Tauri with the system WebKitGTK),
`docs/` (protocol notes and design decisions).

## License

GPL-3.0-or-later.
