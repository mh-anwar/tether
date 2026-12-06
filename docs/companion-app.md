# Tether Screen: phone apps without wireless debugging

Tether Screen is a small optional Android app. With it, phone apps show in a window on the computer and
answer the mouse and keyboard, without Developer options, Wireless debugging or a cable. KDE Connect stays
on the phone for everything else; Tether Screen only shares the screen and takes input. The adb + scrcpy
path stays as the advanced choice for people who already use it (see decisions.md).

Status: experimental, behind a switch in Settings, until it has been tried on a real phone.

## What Android makes the user do

Honest list, because these are the steps the onboarding screens walk through:

1. **Install the app.** From the release page (an APK) or, later, F-Droid. Not the Play Store at first:
   Google reviews accessibility use and expects a stated disability purpose.
2. **Pair it with the computer.** On the Apps page, "Send pairing link" sends a `tetherscreen://` link over
   the existing KDE Connect connection. The stock KDE Connect app opens links it receives; on Android 10+
   it can't open them from the background, so it posts a notification "Tap to open" (upstream
   `IntentHelper.startActivityFromBackgroundOrCreateNotification`, kdeconnect-android `2fcd15e`). The tap
   opens Tether Screen, which asks "Let <computer> show and control this phone's screen?".
3. **Turn on the accessibility service, once.** Settings > Accessibility > Installed apps > Tether Screen.
   It is what taps and types for the computer, and it keeps Tether Screen running after a reboot.
   **Android 13+ blocks this switch for apps installed from a browser or file manager** ("Restricted
   setting"). The user first opens App info > the three-dot menu > "Allow restricted settings". Samsung
   One UI 5+ has the same block. Apps installed by F-Droid (a session installer) are not blocked.
4. **Tap "Start now" when sharing starts.** Every screen-sharing session needs the phone's consent: a system
   dialog, no way around it for a normal app. Phone Link avoids it only because Samsung ships it with
   system rights. Before Android 14 one consent could be reused within the app's process; from Android 14
   each consent is good for one session. Tether Screen keeps a session alive while the computer's window is
   open and for two minutes after it closes, so opening several apps in a row asks once. Android 14+
   offers sharing "a single app"; Tether Screen asks for the whole screen
   (`MediaProjectionConfig.createConfigForDefaultDisplay`, API 34) so apps opened from the computer show.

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
window drops frames instead of building a delay.

## Input

Through the accessibility service, so no Developer options:

- Taps, touch-and-hold and drags: `dispatchGesture` (API 24) at the 0..1 coordinates times the real
  display size.
- Back, Home, Recents: `performGlobalAction`.
- Text: `ACTION_SET_TEXT` on the focused input field (the existing text plus the new characters); Enter is
  `ACTION_IME_ENTER` (API 30), Backspace removes one character.
- Opening an app: `getLaunchIntentForPackage` and `startActivity`. A bound accessibility service may start
  activities from the background (Android's listed exception for services "bound by the system").

The window maps the mouse: a click is a tap, holding is touch-and-hold, dragging is a swipe, the wheel
scrolls. Typed characters go as text, Enter and Backspace as keys, Escape is Back.

## App list and icons

`apps` returns the launchable apps (`<queries>` for the launcher intent, so no `QUERY_ALL_PACKAGES`). Icons
come one at a time as PNG and are saved where notification icons already go, which closes most of Q18 for
phones with Tether Screen.

## Choosing between Tether Screen and adb

When Tether Screen is switched on in Settings and the phone's Tether Screen answers, the Apps page uses
it: its app list, and apps open in the "Phone screen" window. Otherwise the Apps page works exactly as
before (adb + scrcpy, one window per app). Nothing changes for people who don't turn it on.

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
