# Tether Screen: phone apps without wireless debugging

Tether Screen is the screen-sharing part of **Tether for Android**, Tether's own optional phone app
(display name "Tether"; package `app.tether.screen` and link scheme `tetherscreen://` kept from the
first release, because changing the package would make Android treat it as another app). With it,
phone apps show in a window on the computer and answer the mouse and keyboard, without Developer
options, Wireless debugging or a cable. KDE Connect stays on the phone for everything else.

Status: the default way to open phone apps when the phone has the app (Settings > Phone access > "Use
the Tether app on your phone", on unless turned off). The adb + scrcpy path is the advanced choice:
"Use wireless debugging instead (advanced)" on the Apps page, or the switch off. A phone already set up
for wireless debugging keeps using it until the Tether app is paired. Checked end to end on an Android
16 emulator (decisions.md); still to try on a real phone.

Desktop copy calls it "the Tether app on your phone" (short: "Tether on your phone"); the window is
"Phone screen". The code and protocol keep the name Tether Screen.

## What Android makes the user do

Honest list, because these are the steps the onboarding screens walk through. On the phone, the app
opens on the first step not done yet (`Setup.kt`), read fresh from the phone every time it comes to the
front, so a trip to Settings and back moves on by itself:

1. **Install the app.** From the release page (the Apps page sends a direct link to the newest
   `tether-android.apk`) or the internal testing track when available. See the checklist below for Play builds.
2. **Pair it with the computer.** On the Apps page, "Send pairing link" sends a `tetherscreen://` link over
   the existing KDE Connect connection. The stock KDE Connect app opens links it receives with a plain
   VIEW intent; on Android 10+ it can't open them from the background, so it posts a notification "Tap to
   open" (upstream `SharePlugin.receiveUrl` and `IntentHelper.startActivityFromBackgroundOrCreateNotification`,
   kdeconnect-android `8050a94`). The tap opens Tether, which asks "Pair with <computer>?". The phone's
   screen "Step 1 of 4" says what to do on the computer.
3. **Choose whether to allow control** ("Step 2 of 4"). The disclosure explains what Tether can read
   and do. "Not now" leaves two-factor codes available. Even after an upgrade with Accessibility already
   enabled, screen control waits for "Agree". The service taps and types for the paired computer. "Open Accessibility" opens Android's list with
   Tether's row highlighted where the Settings app supports it; the screen names the list: "Installed
   apps" on Samsung One UI, "Downloaded apps" on Pixel and most others.
   **Android 13+ blocks this switch for apps installed from a browser or file manager** ("Restricted
   setting"). On the Android 16 emulator the row reads "Controlled by Restricted Setting" and tapping it
   says "App was denied access". The app detects the case by its package source (installed from a local
   or downloaded file, which is what Android decides by; the app op itself can't be read by the app) and
   shows its own screen first: App info > the three dots at the top right > "Allow restricted settings",
   confirmed with the PIN or fingerprint. Samsung One UI 5+ has the same block and wording. On some
   versions the menu item only appears after trying the switch once, which the screen says. After the
   person went to App info from that screen, the normal accessibility step shows, with the same advice. Apps installed by F-Droid (a
   session installer) are not blocked. If the switch is on but the service isn't running (seen after
   an update), the screen says to turn it off and on.
4. **Notifications** ("Step 3 of 4", skippable). Android 13+ asks; without them the fallback "Tap to
   share" notification can't show. After two refusals Android stops asking, so the button opens the
   app's notification settings instead.
5. **Background use** ("Step 4 of 4", skippable). Without it, Doze cuts the app off from Wi-Fi while the
   phone is idle, and the computer can't connect. On Android 12 and later, Open settings leads to App info,
   then Battery > Unrestricted. Older phones use the battery optimization list. On Samsung also check Battery >
   Background usage limits, where "Sleeping apps" and "Deep sleeping apps" must not list Tether.
6. **Allow sharing when it starts.** Every screen-sharing session needs the phone's consent: a system
   dialog, no way around it for a normal app. Its button says "Start now" up to Android 13, "Start" on
   Android 14 and "Share screen" from Android 15 ("Share your screen with Tether?", seen on the Android
   16 emulator); the phone and the computer's window use the word that phone shows. Phone Link avoids
   it only because Samsung ships it with system rights. Before Android 14 one consent could be reused
   within the app's process; from Android 14 each consent is good for one session. Tether keeps a session
   alive while the computer's window is open and for two minutes after it closes, so opening several apps
   in a row asks once. Android 14+ offers sharing "a single app"; Tether asks for the whole screen
   (`MediaProjectionConfig.createConfigForDefaultDisplay`, API 34) so apps opened from the computer show.
   Turned down: the phone's main screen and the window both say how to share again.

Then the phone shows its main screen (HubScreen.kt): a header with "Connected to <computer>" or "Not
connected" (a dot and words), then cards in the desktop app's colours, light and dark: screen sharing
(its state in words, with Stop sharing), two-factor codes (how many accounts, and a line when the
computer may not ask) with every paired computer under it (connected or not, Remove), and "On this
phone": accessibility, background use and notifications, each with a check when fine and a warning sign
plus Fix when not, and the Samsung battery advice on Samsung phones. Every step screen also opens
two-factor codes, and the accessibility step can be skipped by someone who only wants codes
(authenticator.md); the main screen then says sharing is off and opens Accessibility.

What the user never does: Developer options, Wireless debugging, pairing codes, cables, or anything again
after a reboot or a network change.

## Limits that follow from Android

- **One screen, not one window per app.** scrcpy starts each app on its own virtual display, which needs
  the shell user. A normal app can only capture the phone's own display, so every app opened from the
  computer shows in one "Phone screen" window and on the phone's screen at the same time (the same model as
  Android 9 phones on the adb path).
- **Locked phone.** When the phone locks, the screen shows the lock screen (the accessibility service can't
  enter a PIN), and some Android versions end the sharing session; the window then offers to share again,
  which needs "Start now" on the phone.
- **Secure windows** (banking apps, password fields, DRM video) show black, as with any screen capture.
- **No sound** in the first version (see Audio).

## Pieces

```
 Phone                                         Computer
 KDE Connect app  <== KDE Connect (TLS) ==>   tether daemon
   (delivers the pairing link)                  screen module: pairing, connection, app list
 Tether Screen app                              local HTTP on 127.0.0.1 (token): frames, input, state
   accessibility service: TLS server :1765 <==>   |
   MediaProjection -> JPEG frames                tether-app --phone-screen (a window, one process)
   gestures, text, app launch                    ui/screen.html: <img> of the frame stream, input
```

## Wire protocol

Code: `crates/tether-core/src/screen.rs` (desktop side and the test double),
`android/tether-screen/app/src/main/java/app/tether/screen/Protocol.kt` (phone side). Version 1.

**Transport.** The phone listens on TCP **1765** (next to KDE Connect's 1714-1764; the computer connects
out, so desktop firewall rules don't matter). The computer connects to the IP the KDE Connect link already
uses. mDNS advertising is not needed for that and is left out of version 1; if the port is taken on the
phone, the app says so.

**TLS, both sides pinned.** TLS 1.2/1.3. The computer presents its KDE Connect certificate as the client
certificate; the phone presents its own self-signed certificate (an EC P-256 key in the Android Keystore,
generated on first run). Both sides accept any certificate in the handshake (signatures still checked, as
in `tls.rs`) and decide trust right after, by SHA-256 fingerprint of the DER certificate.

**Pairing link.** Sent by the computer as a KDE Connect `kdeconnect.share.request` with `url`:

```
tetherscreen://pair?v=1&id=<desktop device id>&name=<desktop name>&fp=<desktop cert SHA-256 hex>&s=<secret>
```

`s` is 32 random bytes in hex, made fresh for each link. The link travels inside the KDE Connect TLS
connection, so it is as trusted as the KDE Connect pairing. When the user accepts it, the phone stores
`{fp, name, secret}` for that computer. The computer stores the secret with the KDE Connect id of the phone
it sent the link to.

**Handshake.** Messages are frames (below). After TLS:

1. Computer sends `{"type":"hello","version":1,"name":...,"proof":P1}` with
   `P1 = HMAC-SHA256(secret, "tether-screen-v1|desktop|" + phone_fp + "|" + desktop_fp)` (hex).
2. Phone checks that `desktop_fp` belongs to a paired computer and that `P1` matches its secret.
   Otherwise it sends `{"type":"error","code":"not-paired"}` and closes.
3. Phone sends `{"type":"hello","version":1,"name","model","sdk","width","height","proof":P2}` with
   `P2 = HMAC-SHA256(secret, "tether-screen-v1|phone|" + phone_fp + "|" + desktop_fp)`.
4. Computer checks `P2`. On the first connection it then pins `phone_fp`; later connections must present
   the same certificate.

Why this is enough: a machine in the middle can't present the computer's client certificate (no key), so
the phone refuses it; it can't produce `P2` without the secret, so the computer refuses it; and `P1` is
bound to the certificates it saw, so replaying it elsewhere fails.

**Framing.** `kind: u8 | length: u32 big-endian | payload`. Kind 1: one JSON object (UTF-8). Kind 2: one
video frame (a JPEG). Frames over 16 MiB close the connection.

**Messages, computer to phone.**

| Message | Meaning |
| --- | --- |
| `{"type":"apps","id":N}` | List launchable apps |
| `{"type":"icon","id":N,"package":P}` | One app's icon as PNG |
| `{"type":"launch","id":N,"package":P}` | Start an app (its launcher intent) |
| `{"type":"stream","on":true,"maxSize":1600}` | Start sending frames (asks for consent if needed); `on:false` stops |
| `{"type":"tap","x":0.5,"y":0.5}` | Tap; coordinates are 0..1 of the screen |
| `{"type":"longpress","x","y"}` | Touch and hold |
| `{"type":"swipe","x1","y1","x2","y2","ms"}` | Drag or scroll, 20 to 3000 ms |
| `{"type":"key","key":K}` | `back`, `home`, `recents`, `enter`, `backspace` |
| `{"type":"text","text":T}` | Type into the focused field (up to 4096 characters) |
| `{"type":"ping","id":N}` | Keep-alive |

**Messages, phone to computer.**

| Message | Meaning |
| --- | --- |
| `{"type":"result","id":N,"ok":true,...}` | Answer to a request: `apps:[{package,name}]`, `png` (base64), or `error` |
| `{"type":"state","state":S}` | Sharing state: `off`, `asking` (waiting for "Start now"), `on`, `denied`, `stopped` |
| `{"type":"error","code":C,"message":M}` | Something failed outside a request |
| kind 2 frames | The screen, while sharing is on |

Two-factor codes (`codes`, `code`, `codes-import`) use the same link and are in authenticator.md. The
phone advertises `screen` when the service runs with consent. `codes` and `debugging` indicate protocol
support. Permission is checked on the phone. A missing list means `["screen"]`.

## Video

**JPEG frames, not H.264.** The phone captures with MediaProjection into an `ImageReader`, scales so the
long side is at most 1600 px, and compresses each new image to JPEG (quality 70). Android only produces a
new image when the screen changes, so a still screen sends nothing. On the computer the window shows the
stream as an ordinary image (`multipart/x-mixed-replace` from the daemon's local server), which WebKitGTK
decodes itself.

Why: H.264 would need a decoder on every Linux desktop. WebKitGTK's WebCodecs and MSE both go through
GStreamer, and Ubuntu doesn't install an H.264 decoder for GStreamer by default (gst-libav comes with the
optional "third-party software"); an ffmpeg binary is common but not guaranteed; a Rust or bundled
decoder (openh264) adds a C++ build and still needs a fast path to the page. JPEG needs nothing new on
either side. The cost is bandwidth (about 2 to 4 MB/s while the screen moves, fine on home Wi-Fi) and phone
CPU for compression. ScreenStream (F-Droid) streams the same way. H.264 can be added later as a second
frame kind without changing the rest.

**Frame flow on the computer.** The daemon keeps only the newest frame (a `watch` channel), so a slow
window drops frames instead of building a delay. The screen window follows the orientation of the
incoming picture on rotation. Only that window has permission to resize itself.

Agents with screen access use this same window and latest frame. The daemon checks each request
against Settings > Agents, and the companion still decides whether sharing is active. No extra
stream, Android permission or protocol message is needed. See [Agents](agents.md#phone-screen).

## Input

Through the accessibility service, so no Developer options:

- Taps, touch-and-hold and drags: `dispatchGesture` (API 24) at the 0..1 coordinates times the real
  display size.
- Back, Home, Recents: `performGlobalAction`.
- Android 14+ uses the accessibility input method for text and Backspace. With no input connection,
  Tether edits the selection in the focused field via `ACTION_SET_TEXT`. Android masks passwords, so
  the fallback can only continue text entered from the computer in that field. It clears this temporary
  copy on window or session changes. Enter uses `ACTION_IME_ENTER` (API 30+).
- Opening an app: `getLaunchIntentForPackage` and `startActivity`. A bound accessibility service may start
  activities from the background (Android's listed exception for services "bound by the system").

The window maps the mouse: a click is a tap, holding is touch-and-hold, dragging is a swipe, the wheel
scrolls. Typed characters go as text, Enter and Backspace as keys, Escape is Back.

## App list and icons

`debugging` turns Android's Wireless debugging back on (`ok`, or `error` with the reason); it needs
`WRITE_SECURE_SETTINGS`, granted over adb. The app lists it in `features`.

`apps` returns the launchable apps (`<queries>` for the launcher intent, so no `QUERY_ALL_PACKAGES`). Icons
come one at a time as PNG and are saved where notification icons already go, which closes most of Q18 for
phones with Tether Screen.

## Choosing between Tether Screen and adb

The switch (`screen_companion`) is on by default. When the phone's Tether app answers, the Apps page
uses it: its app list, and apps open in the "Phone screen" window. When it is paired but not answering
and adb works, the page falls back to adb. A computer with nothing set up shows the Tether app's setup
first, with "Use wireless debugging instead (advanced)" under it; a computer already paired over
wireless debugging (`apps-paired` marker) keeps the adb page until the Tether app is paired. Switch off:
adb only, as before.

## Lifecycle: what happens when

| Event | Phone | Computer |
| --- | --- | --- |
| Network change, phone or computer | The server listens on every address, so it is reachable on the new one; a newer connection from the same computer replaces the old, so a dead one never counts as watching; sharing goes on for two minutes | Pings every 5 s; 15 s of silence (or a reset) ends the link and the window says it is connecting; the Apps page says "Reconnecting to the Tether app on your phone" (the full setup guide only before the app first answered, or behind "Show the setup steps"). The Apps page and the window reconnect to the phone's KDE Connect address within seconds of the network coming back, and the picture returns without asking again |
| Android ends the app's process (memory, Samsung's battery manager) | Android restarts the accessibility service, which starts the server again; sharing ends with the process | The window shows "Asking your phone to share" and the phone shows the consent question again |
| App force-stopped (Settings > Force stop) | Android turns the accessibility service off | "The Tether app on your phone isn't answering. Open it on the phone: it shows what to turn on." The app's step 2 shows again |
| Port 1765 busy | The app says so and retries every 5 s | "isn't answering" until it gets the port |
| "Stop sharing" on the phone, or the status bar's stop | State `stopped` | "Your phone stopped sharing..." with Share again |
| Consent turned down, or the question covered by another app | State `denied` (the computer opening an app asks again by itself) | "Sharing was turned down..." with Share again |
| Turned down or stopped, then the network drops and returns | The reconnected window asks to watch again; the app remembers that this computer's window was open when the person said no and only repeats the state | Still "turned down" or "stopped" with Share again; the question doesn't pop up by itself |
| Phone locked | The picture shows the lock screen; on some versions Android ends sharing (`stopped`) | Share again after unlocking |
| Rotation | Same session, new size (DisplayListener, and `onCapturedContentResize` on 14+) | The picture changes shape; taps map to the new size |
| Last window closed | Sharing stays two minutes, then ends quietly (state `off`) | Nothing to show |
| More than four connections in the handshake at once | Extra ones are closed at once | Not affected (it is one connection) |

## Security notes

- The pairing link only opens from apps that send a plain VIEW intent (KDE Connect does); the filter
  isn't BROWSABLE, so a web page can't bring up the pairing question.
- The Allow button ignores taps while another app draws over it (`filterTouchesWhenObscured`).
- KDE Connect shows the link, secret included, as the notification's title. The secret is only good
  together with the computer's private key (the phone pins the computer's certificate), so a person
  reading it off the lock screen can't pair.
- Only a connected computer watching the active share can send gestures, keys or text. The phone
  checks again when an input gets its turn, including whether it still belongs to the same projection.
  Closing the window stops input even while Android keeps the projection ready for a reconnect.
  App launch can precede the sharing prompt. Two-factor requests have their own controls.

## Internal testing on Google Play

The direct APK is signed with an EC key. [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756)
requires RSA keys of at least 2048 bits for uploads and for custom app signing keys. An AAB signed
with the direct APK key does not meet those requirements. Google signs the APKs it distributes with
the **app signing key**. Signing an upload with an RSA key does not change the signature of an
installed app.

Before the first upload, decide how existing users will move to Play. A different signing certificate
normally prevents an in-place update of `app.tether.screen`. Test migration on a spare device with
synthetic data. Uninstalling to change stores risks losing local codes and pairings. This build keeps
the package name and the direct APK signing key unchanged.

1. Configure the Android workflow's **separate upload key**. Store the base64-encoded JKS as the
   `TETHER_PLAY_KEYSTORE_B64` secret and its credentials as `TETHER_PLAY_KEYSTORE_PASSWORD`,
   `TETHER_PLAY_KEY_ALIAS` and `TETHER_PLAY_KEY_PASSWORD` secrets. Set the repository variable
   `TETHER_PLAY_CERT_SHA256` to the public upload certificate's SHA-256 fingerprint, with or without
   colons. Verify that fingerprint against Play Console when enrolling or replacing the upload key.
2. Run the Android workflow manually with **Build a separately signed Play bundle** selected.
   The Play job runs after the APK checks. Only a verified AAB goes into the separate
   `tether-play-<version>` artifact. The APK job keeps using its existing `TETHER_SCREEN_*` credentials.
   For a local build, run `bash play-bundle.sh` in `android/tether-screen` with the same credential and
   fingerprint variables and `TETHER_PLAY_KEYSTORE` pointing to a keystore outside the checkout.
   The script verifies `app/build/outputs/bundle/release/app-release.aab` before reporting success.
3. Check that the package is correct and the version code is higher than any previous upload.
   Create an [internal test](https://support.google.com/googleplay/android-developer/answer/9845334),
   upload the bundle, select testers, then share the opt-in link with them. The build never publishes
   to Play automatically. Check both a fresh install and a Play-to-Play upgrade with an existing pairing.
4. Try skipping control, granting it later, rotating the phone, locking it mid-session and reconnecting.
   With a test account, decline and approve a code request, then disable requests during a live session.
   Verify that texts to new recipients can be found and cancelled before delivery on the desktop.

[Consent screen](screenshots/internal-testing/consent.png) · [Rotation](screenshots/internal-testing/rotation.png) · [Scheduled text](screenshots/internal-testing/scheduled.png)

## Release and F-Droid

- One version for the computer and the phone: `versionName` is the release tag (`TETHER_VERSION`, set by
  android.yml on tags) or, without it, the workspace `Cargo.toml`, which carries the same number at every
  tag. `versionCode` = major * 10000 + minor * 100 + patch (1.3.0 is 10300). android.yml fails a tag
  that disagrees with Cargo.toml.
- android.yml signs the release APK with the project key (secrets `TETHER_SCREEN_*`), checks it with
  `apksigner`, and attaches it to the tag's release as `tether-android.apk`, so
  `/releases/latest/download/tether-android.apk` is always the newest. Only that last job may write.
- Gradle is pinned with a checksum. The release omits VCS and dependency metadata. The app uses
  Kotlin and ZXing Android Embedded (including ZXing Core) for QR scanning. Each release still needs
  a clean F-Droid rebuild checked against the signed APK.
- `versionCode` is written out in `app/build.gradle.kts` because F-Droid's update check reads files and
  never runs Gradle. Raise it with Cargo.toml's version at each release; a build where they differ stops.
- The listing is in [fastlane/metadata/android/en-US/](../fastlane/metadata/android/en-US/).
  Follow the [F-Droid submission checklist](fdroid/README.md) for eligibility, release pinning,
  signature verification and review. The direct APK and Play bundle use separate signing paths.

## Audio

Deferred. Android 10+ can capture other apps' sound with `AudioPlaybackCapture` from the same
MediaProjection, but only for apps that allow it, and the computer would need an audio path (an Opus or
PCM stream played through PipeWire/PulseAudio). Worth doing after the picture works on a real phone.

## Test double

`tether_core::sim::screen::FakeScreen` plays the phone side: its own certificate, pairing links, the
handshake, an app list, consent (granted, denied or slow), test frames, and a log of input. The fake KDE
Connect phone (`examples/fake_phone`) runs one when `FAKE_SCREEN_PORT` is set and "taps" any
`tetherscreen://` link it receives, like the real notification. Unit tests in the daemon and the
WebDriver window test use it.
