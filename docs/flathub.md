# Flatpak and Flathub

Flathub is the curated Flatpak store that GNOME Software, KDE Discover and most distros show. Status: Tether
builds as a Flatpak (`packaging/flatpak/io.github.mh_anwar.Tether.yml`), and every release attaches
`Tether-x86_64.flatpak` (the `flatpak` job in `.github/workflows/release.yml`). It is not on Flathub yet.

## Building it

```sh
packaging/flatpak/cargo-sources.sh      # cargo-sources.json from Cargo.lock (needs curl and uv)
flatpak-builder --user --install --force-clean flatpak-build packaging/flatpak/io.github.mh_anwar.Tether.yml
flatpak run io.github.mh_anwar.Tether
```

Needs the GNOME 50 runtime and SDK and the `rust-stable` SDK extension from Flathub. Without a local
flatpak, the CI image works under (rootless) Docker:
`docker run --privileged -v "$PWD:/src" -w /src ghcr.io/flathub-infra/flatpak-github-actions:gnome-50 flatpak-builder ...`.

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
- The tray icon owns `io.github.mh_anwar.Tether.StatusNotifierItem-<pid>-1` instead of
  `org.kde.StatusNotifierItem-<pid>-1`: an app may own names under its own id without a wildcard
  permission, and tray hosts accept any name.
- Phone apps: scrcpy and adb still download into the app's data folder
  (`~/.var/app/io.github.mh_anwar.Tether/data/tether/helpers`) over wireless debugging. USB debugging
  would need `--device=all`, which the manifest doesn't ask for.
- Updates: a copy from Flathub is updated by the store; the `.flatpak` bundle has no remote, so it checks
  GitHub and points at the releases page (`update.rs`, `origin` in `/.flatpak-info`).
- Pinning phone apps to the app menu goes through the Dynamic Launcher portal (`flatpak.rs`
  `launcher_install`/`launcher_uninstall`, `apps.rs` `set_portal_menu_entry`): the desktop shows a dialog
  with the name and icon, then writes the entry on the host with Exec rewritten to
  `flatpak run --command=tether io.github.mh_anwar.Tether apps <package>`. Ids are
  `<app id>.phone_<package with _ for .>.desktop`. A copy in the sandbox's private applications folder
  records the pin for the Apps page. The window still hides the pin button in the Flatpak
  (`state.me.flatpak` in `ui/app.js`) until this has been tried on a real desktop.
- Hidden in the Flatpak, because the sandbox can't deliver them: sending this computer's notifications to
  the phone (needs `BecomeMonitor` on the session bus, which the D-Bus proxy refuses) and the "install
  updates by themselves" switch.
- Commands the phone runs execute inside the sandbox, so host programs aren't there; the Settings text
  says so. Remote mouse and keyboard need `dotool`/`ydotool`/`wtype`, which the sandbox lacks, so the
  phone's remote input reports itself unavailable unless X11 is in use. Screen lock falls back to
  `org.freedesktop.ScreenSaver` when `loginctl` is missing. The release workflow's "Programs in the
  runtime" step lists what GNOME 50 has. First build (2026-11-16): `pactl`, `paplay`, `pw-play`, `sftp` and
  `xdg-open` are there, so volume, ringing (through `paplay`) and the phone's files work;
  `canberra-gtk-play`, `loginctl` and `dotool` are missing, which the fallbacks above cover. Not yet
  checked: whether the runtime has the freedesktop sound files `paplay` plays, and whether the dock's unread
  count (`com.canonical.Unity.LauncherEntry` signal) gets through the D-Bus proxy.
- Files from the phone can only be saved inside Downloads (`--filesystem=xdg-download`).

## Blockers only the owner can clear
- **The GitHub repo must be public.** Flathub builds from public sources and links to them.
- **App id** `io.github.mh_anwar.Tether`: Flathub verifies `io.github.<user>` ids against the GitHub
  account, so it must match the account that owns the repo (GitHub's `-` becomes `_`).
- **License**: `GPL-3.0-or-later` (Cargo.toml, LICENSE). Change before going public if a different one is wanted.

## Work left (ours)
The Flatpak has not been built yet (no flatpak-builder run outside CI). First: dispatch the Release
workflow, install the bundle on a real desktop, and check start at login (the portal dialog), the tray
icon, notifications and the runtime-programs list above.

Done (2026-12-03, without a build):
- `packaging/flatpak/flathub-manifest.sh <tag>` writes the Flathub copy of the manifest: the same build with
  a `type: git` source pinned to the tag and its commit (plus `x-checker-data`, so Flathub's checker opens
  a PR for each new `vX.Y.Z` tag). The checkout manifest keeps `type: dir` for CI and hand builds. Run it
  from the Flathub repo checkout and commit the result next to `cargo-sources.json` made from the same tag.
- `cargo-sources.sh` checked: its pinned flatpak-cargo-generator is the newest version of that file
  upstream and the hash matches.
- Lint: `appstreamcli validate --pedantic` passes the metainfo (one pedantic note: the id has capitals,
  which Flathub allows and changing the id is not worth it). `desktop-file-validate` passes the desktop
  file after dropping the second main category (`Network;Utility;` listed Tether twice in some menus).
  `flatpak-builder-lint manifest` on both manifests reports only "GNOME 51 runtime available".
  Without flatpak on the dev box the linter ran from source with a stand-in for
  `flatpak-builder --show-manifest`; `flatpak-builder-lint repo` needs a built repo and has not run.
- Release notes in the metainfo cover every tag (0.1.0 to 1.1.0).

Left:
1. Move to the GNOME 51 runtime (the linter's one warning): `runtime-version: '51'` in the manifest and the
   `gnome-51` builder image in `release.yml` together, then a dispatched Release build to prove it.
2. Bundle `adb` (android-tools) and `scrcpy` (meson; SDL3 + FFmpeg) as modules and set `TETHER_ADB` /
   `TETHER_SCRCPY`, so phone apps need no download (Flathub prefers no runtime downloads).
3. Pinned phone apps: the service side is written (see above) but untried. Try it in a Flatpak on GNOME
   or KDE, then show the pin button in the Flatpak (`ui/app.js`, the two `state.me?.flatpak` checks on
   the Apps page) and run `apps_menu_set` off the API's worker threads (`spawn_blocking`, as
   `settings_set` does), since it waits for the portal's dialog.
4. Sending this computer's notifications: needs `--socket=session-bus` (Flathub asks for a reason) or a
   different source of notifications; until then it stays hidden.
5. Screenshots in the metainfo, hosted in the public repo (Flathub's `metainfo-missing-screenshots` is an
   error at submission). Take them after the window redesign settles; the one in `docs/screenshots/`
   predates it.
6. Run `flatpak-builder-lint repo` on a real build and fix what it reports.
7. Submit: fork `flathub/flathub`, add the manifest on a `new-pr` branch, open the PR, answer review.
