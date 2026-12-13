# Flatpak and Flathub

Flathub is the curated Flatpak store that GNOME Software, KDE Discover and most distros show. Status: Tether
builds as a Flatpak (`packaging/flatpak/io.github.mh_anwar.Tether.yml`), and every release attaches
`Tether-x86_64.flatpak` and `Tether-aarch64.flatpak` (the `flatpak` job in
`.github/workflows/release.yml`). Our own signed Flatpak repository on GitHub Pages gives store installs
and updates (`flatpak-repo.md`). It is not on Flathub, and an agent can't put it there: see "Flathub's
rules" below; the owner's checklist for submitting is `flathub-submission.md`.

## Building it

```sh
packaging/flatpak/cargo-sources.sh      # cargo-sources.json from Cargo.lock (needs curl and uv)
flatpak-builder --user --install --force-clean flatpak-build packaging/flatpak/io.github.mh_anwar.Tether.yml
flatpak run io.github.mh_anwar.Tether
```

Needs the GNOME 51 runtime and SDK and the `rust-stable` SDK extension from Flathub. Without a local
flatpak, the CI image works under (rootless) Docker:
`docker run --privileged -v "$PWD:/src" -w /src ghcr.io/flathub-infra/flatpak-github-actions:gnome-51 flatpak-builder ...`.

Never run `flatpak-builder` or other container builds on the shared dev box; let CI build it (run the
Release workflow by hand with workflow_dispatch) or use a machine of your own.

`cargo-sources.json` is generated, not committed: CI makes it from the tagged commit's `Cargo.lock`, so it
can't go stale. The Flathub repo will need a committed copy, regenerated with each release.

Linting without flatpak on the box: `appstreamcli validate --pedantic` and `desktop-file-validate` on the
files in `packaging/flatpak/`; for `flatpak-builder-lint manifest`, install it from its git repo into a venv
with system site packages (it needs PyGObject plus the `gir1.2-appstream-1.0` and `gir1.2-ostree-1.0`
typelibs) and put a stand-in `flatpak-builder` on `PATH` that answers `--show-manifest <file>` with the
manifest as JSON, string sources (`cargo-sources.json`) inlined. Its app-id check downloads and parses
Flathub's whole app list, which takes minutes on a loaded box.

## How the sandbox changes Tether

- Start at login goes through the Background portal (`RequestBackground` with `autostart`, command
  `tether daemon`); the portal writes the autostart entry on the host. The sandbox can't see that entry,
  so `~/.var/app/io.github.mh_anwar.Tether/config/tether/autostart-portal` records the answer
  (`crates/tether/src/flatpak.rs`, `autostart.rs`).
- The phone's media player is `org.mpris.MediaPlayer2.io.github.mh_anwar.Tether` instead of
  `org.mpris.MediaPlayer2.tether`: Flatpak lets every app own `org.mpris.MediaPlayer2.<app id>`, so the
  manifest needs no `--own-name` (`mprisd.rs` `bus_name`).
- The tray icon owns `io.github.mh_anwar.Tether.StatusNotifierItem-<pid>-1` instead of
  `org.kde.StatusNotifierItem-<pid>-1`: an app may own names under its own id without a wildcard
  permission, and tray hosts accept any name.
- Phone apps: adb and scrcpy are part of our x86_64 Flatpak (modules `adb` and `scrcpy` in the manifest;
  `TETHER_ADB`/`TETHER_SCRCPY` point at them), so nothing downloads on first use. A Flatpak without them
  (aarch64, and a Flathub build, which can't ship prebuilt files) offers only Tether Screen: the Apps page
  leads with its setup, Settings shows it as the way phone apps work, and "Use wireless debugging
  instead" is replaced by a line saying this copy doesn't include the helpers (`apps.rs`
  `adb_unavailable`, `screen::enabled`). Inside any Flatpak the scrcpy download is never offered:
  downloading programs into the sandbox is what Flathub reviewers object to, and the host's copies are
  out of reach. adb is Google's
  prebuilt platform-tools (x86_64 only, needs only libc); scrcpy's client is built against the runtime's
  SDL3 and FFmpeg, with upstream's prebuilt `scrcpy-server` (the half that runs on the phone; building it
  needs the Android SDK). H.264 decoding comes from the runtime's `codecs-extra` extension, which Flatpak
  installs with the runtime; not yet seen decoding on a real desktop. USB debugging would need
  `--device=all`, which the manifest doesn't ask for.
- Updates: a copy from Flathub or from our own repository (origin `flathub` or `tether`) is updated by
  the store; the `.flatpak` bundle has no remote, so it checks GitHub and points at the releases page
  (`update.rs`, `origin` in `/.flatpak-info`).
- Pinning phone apps to the app menu goes through the Dynamic Launcher portal (`flatpak.rs`
  `launcher_install`/`launcher_uninstall`, `apps.rs` `set_portal_menu_entry`): the desktop shows a dialog
  with the name and icon, then writes the entry on the host with Exec rewritten to
  `flatpak run --command=tether io.github.mh_anwar.Tether apps <package>`. Ids are
  `<app id>.phone_<package with _ for .>.desktop`. A copy in the sandbox's private applications folder
  records the pin for the Apps page. The window still hides the pin button in the Flatpak
  (`state.me.flatpak` in `ui/app.js`) until this has been tried on a real desktop.
- Hidden in the Flatpak, because the sandbox can't deliver them: sending this computer's notifications to
  the phone and the "install updates by themselves" switch. Notifications to the phone need
  `BecomeMonitor` on the session bus, which the D-Bus proxy refuses; only `--socket=session-bus` (the
  whole bus, no proxy) would allow it. Decided 2026-12-06: don't ask for it. It undoes most of the
  sandbox for one optional feature that is off by default, Flathub reviewers reject it without a strong
  reason, and the feature works in every other package (.deb, .rpm, AppImage, tarball). A future source
  that needs no bus monitoring (a desktop portal for notifications, if one appears) would bring it back.
- Commands the phone runs execute inside the sandbox, so host programs aren't there; the Settings text
  says so. Remote mouse and keyboard need `dotool`/`ydotool`/`wtype`, which the sandbox lacks, so the
  phone's remote input reports itself unavailable unless X11 is in use. Screen lock falls back to
  `org.freedesktop.ScreenSaver` when `loginctl` is missing. The release workflow's "Programs in the
  runtime" step lists what the runtime has. First build (GNOME 50, 2026-11-16): `pactl`, `paplay`, `pw-play`, `sftp` and
  `xdg-open` are there, so volume, ringing (through `paplay`) and the phone's files work;
  `canberra-gtk-play`, `loginctl` and `dotool` are missing, which the fallbacks above cover. Not yet
  checked: whether the runtime has the freedesktop sound files `paplay` plays, and whether the dock's unread
  count (`com.canonical.Unity.LauncherEntry` signal) gets through the D-Bus proxy.
- Files from the phone can only be saved inside Downloads (`--filesystem=xdg-download`).

## Flathub's rules (read 2026-12-06, read again 2026-12-12: unchanged)

Flathub's requirements (https://docs.flathub.org/docs/for-app-authors/requirements, "Generative AI
policy") and the `AGENTS.md` in `flathub/flathub` say:
- **Manifests must not contain AI-generated or AI-assisted content, even when disclosed.** The manifest in
  this repo and `flathub-manifest.sh` were written by agents, so neither can go to Flathub. The owner
  writes the Flathub manifest by hand (this repo's manifest and the notes here may be read as research).
- **AI agents must not open or automate the submission PR**, or write its description, commit messages,
  comments or replies to reviewers. The owner opens it and answers review personally.
- **AI-generated material in the app must be disclosed** in the submission (which parts, roughly how
  much). Most of Tether's code and docs were written with coding agents; say so. Reviewers may reject on
  that alone.
- **Development history**: a sustained public history, tagged releases and real use; apps that have
  existed only a short time are generally not accepted. The repo went public in December 2026.
- **Everything built from source**, runtime dependencies included; prebuilt files need a case-by-case
  exception for well-known vendors. The Flatpak bundles Google's prebuilt adb and scrcpy's prebuilt
  server, so a Flathub manifest would build adb from source (nmeum/android-tools: CMake, protobuf,
  BoringSSL) and ask for an exception for `scrcpy-server` (it needs the Android SDK and Gradle).

Also on the requirements and quality pages (2026-12-12): permissions must be minimal and a portal is
mandatory where a suitable one exists; English UI complete; stable releases only; screenshots ideally a
window of at most 1000x700 with its shadow (ours are 1280x800 full captures); summary ideally 10-25
characters, at most 35 (ours is 34).

Without Flathub, the releases page's `.flatpak` bundle installs with a double-click in GNOME Software or
Discover but doesn't update by itself. Our own Flatpak repository (`flatpak-repo.md`: built and signed
by CI, served from GitHub Pages, installed from a `.flatpakref`) gives store installs and updates.

## Blockers only the owner can clear
- **Flathub submission**: by the owner personally, per the rules above.
- ~~The GitHub repo must be public.~~ Public since December 2026.
- **App id** `io.github.mh_anwar.Tether`: Flathub verifies `io.github.<user>` ids against the GitHub
  account, so it must match the account that owns the repo (GitHub's `-` becomes `_`).
- **License**: `GPL-3.0-or-later` (Cargo.toml, LICENSE). Change before going public if a different one is wanted.

## Work left (ours)

Done (2026-12-03, without a build):
- `packaging/flatpak/flathub-manifest.sh <tag>` writes a copy of the manifest with a `type: git` source
  pinned to the tag and its commit (plus `x-checker-data`). Agent-written, so under Flathub's rules its
  output can't be submitted; it stays as a reference for the owner's own manifest.
- `cargo-sources.sh` checked: its pinned flatpak-cargo-generator is the newest version of that file
  upstream and the hash matches.
- `appstreamcli validate --pedantic` passes the metainfo (one pedantic note: the id has capitals, which
  Flathub allows). `desktop-file-validate` passes the desktop file.

Done (2026-12-06, built by the Release workflow on GitHub; shipped in
https://github.com/mh-anwar/tether/releases/tag/v1.2.0):
- GNOME 51 runtime (`runtime-version` in the manifest and the `gnome-51` builder image in `release.yml`).
- adb and scrcpy bundled (see "How the sandbox changes Tether"). The "Bundled helpers" step installs the
  bundle and runs `adb version` and `scrcpy --version` inside the sandbox.
- Store screenshots (`docs/screenshots/store/`, light theme, 1280x800, the stand-in phone only) in the
  metainfo, linked from `main`. Retake them with `STORE_SHOTS=<folder> testing/ui/wd.sh` (the
  `store_screenshots` step of `testing/ui/test_window.py`); hide other KDE Connect devices on the network
  before saving.
- The "Flathub lint" step runs `flatpak-builder-lint manifest` and `repo` from `org.flatpak.Builder` on
  every Release build (non-blocking; read its log). On `main` (2026-12-07) the manifest passes and
  the repo check reports only `appstream-external-screenshot-url` and
  `appstream-screenshots-not-mirrored-in-ostree`, which only Flathub's own build clears (it mirrors the
  screenshots). GNOME 51 sits on freedesktop 26.08: SDL
  3.4 and FFmpeg 62 there; still missing from the runtime: `canberra-gtk-play`, `loginctl`, `dotool`.
- Pinned phone apps: `apps_menu_set` already runs off the API's workers (`spawn_blocking`). The pin button
  stays hidden in the Flatpak until someone pins, opens and unpins an app in a Flatpak on GNOME or KDE
  (no desktop with portals here to try it on).
- Notifications to the phone: stays hidden (decision above).

Left:
1. On a real desktop: install the bundle, check start at login (the portal dialog), the tray icon,
   notifications, a phone app window (H.264 decoding through `codecs-extra`), and pinning.
2. aarch64: the Release workflow builds it (Arm runners) without adb and scrcpy, so phone apps there
   use Tether Screen. adb from source (android-tools) would bring wireless debugging too.
3. Flathub: the owner's own work under Flathub's rules above; `flathub-submission.md` is the checklist.
4. Notifications through the notification portal instead of `--talk-name=org.freedesktop.Notifications`,
   if the portal covers inline replies and in-place updates; Flathub prefers portals.
