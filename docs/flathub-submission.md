# Submitting Tether to Flathub: the owner's checklist

Flathub's rules (checked again 2026-12-12, unchanged since 2026-12-06; see `flathub.md`, "Flathub's
rules") say the manifest, the submission pull request, its description, commit messages and replies to
reviewers must be your own work: no AI-written or AI-assisted text in any of them, even disclosed. So this
page gives facts and steps only. It never gives manifest text or PR text to copy. Write those yourself.

Sources: https://docs.flathub.org/docs/for-app-authors/requirements,
https://docs.flathub.org/docs/for-app-authors/submission,
https://docs.flathub.org/docs/for-app-authors/maintenance, and `AGENTS.md` in `flathub/flathub`.

## Before you start

- [ ] Your GitHub account has two-factor authentication on. Flathub requires it before you can
      accept the app's repository.
- [ ] A release tag exists that you want Flathub to build. Flathub builds a fixed tag and commit, never a
      branch.
- [ ] The app id `io.github.mh_anwar.Tether` matches the GitHub account that owns the repository
      (`mh-anwar`, with `-` written as `_`). Flathub checks this when you verify the app on its website.
- [ ] You have read the Generative AI policy on the requirements page.

## The steps, in order

1. On GitHub, fork `flathub/flathub`. Untick "Copy the master branch only": you need the
   `new-pr` branch.
2. Clone your fork's `new-pr` branch and make your own branch from it (Flathub's docs name it
   `my-app-submission`; any name works).
3. Add your manifest at the top level, named after the app id (`io.github.mh_anwar.Tether.yml` or
   `.json`), plus `cargo-sources.json` (see "Sources" below). Add nothing else: no source code, no built
   files, no binaries.
4. Commit and push to your fork.
5. Open a pull request against the **`new-pr`** base branch of `flathub/flathub`. Never `master`.
   Title: "Add io.github.mh_anwar.Tether". Keep the PR template and fill it in. PRs that delete the
   template may be closed without review.
6. Answer reviewers in the PR yourself. Don't close the PR to fix something, and don't merge `master`
   into your branch.
7. Once review comments are resolved, comment `bot, build` to start a test build. The test build's
   page links a bundle you can install to try. Screenshots don't show in test builds.
8. When accepted, Flathub creates `flathub/io.github.mh_anwar.Tether` and invites you. Accept within
   one week. After that, updates are PRs to that repository (Flathub's own bot opens them for new tags if
   your manifest has `x-checker-data`).
9. Verify the app on flathub.org (log in with GitHub, "Developer portal"), so the store shows it as
   made by its author.

## What your manifest has to cover

Write it yourself. You may read `packaging/flatpak/io.github.mh_anwar.Tether.yml` in this repo to learn
what the build needs, but it was written by an agent, so it can't be copied or adapted into the Flathub
manifest. The facts:

**Runtime**
- Runtime `org.gnome.Platform`, SDK `org.gnome.Sdk`, version `51` (the newest on Flathub on
  2026-12-12; Flathub wants the latest). The window is a Tauri app on WebKitGTK 4.1 and libsoup 3, which
  the GNOME runtime contains.
- SDK extension `org.freedesktop.Sdk.Extension.rust-stable` to build the Rust code. Its `bin` folder,
  `/usr/lib/sdk/rust-stable/bin`, has to be on the build's `PATH`.
- The program to start is `tether-app` (the window). It starts the background service, `tether daemon`,
  itself.

**Building Tether**
- The build has no network. Cargo must build offline and locked, with `CARGO_HOME` pointing at the folder
  where `cargo-sources.json` unpacks the crates (the generator's output sets that up as `cargo/` inside
  the module's build folder).
- Two binaries: `cargo build --release -p tether` (the service and command line) and
  `cargo build --release -p tether-app` with the feature `tauri/custom-protocol` (without it the window
  expects a development server). Install both into `/app/bin`.
- Install these files from the repo:
  - `crates/tether-app/icons/icon.svg` as the scalable icon, named after the app id
  - `crates/tether-app/icons/icon.png` (512x512) as the 512x512 icon
  - `crates/tether-app/icons/icon-symbolic.svg` as the symbolic icon (`<app id>-symbolic.svg`)
  - `packaging/flatpak/io.github.mh_anwar.Tether.desktop` into `share/applications`
  - `packaging/flatpak/io.github.mh_anwar.Tether.metainfo.xml` into `share/metainfo`
- The licence, `LICENSE` (GPL-3.0-or-later), must end up in `/app/share/licenses/io.github.mh_anwar.Tether`.
  flatpak-builder copies files named like `LICENSE` from each module's source by itself, and has a
  `license-files` option per module; check after a local build that the file is there.

**Sources**
- Tether's own source: a `git` source with the repository's `.git` address, a `tag` and the tag's full
  `commit` hash (Flathub wants both, so a moved tag fails the build). Optionally `x-checker-data` of type
  `git` with a tag pattern for `vX.Y.Z` tags, so Flathub's bot proposes updates.
- `cargo-sources.json`: every crate in `Cargo.lock` with its checksum, made by
  `flatpak-cargo-generator.py` from https://github.com/flatpak/flatpak-builder-tools (folder `cargo`).
  Generate it from the `Cargo.lock` of the exact tag you build: check out the tag, then run the
  generator with that `Cargo.lock` and `-o cargo-sources.json`. The script declares its Python
  dependencies, so `uv run flatpak-cargo-generator.py Cargo.lock -o cargo-sources.json` works.
  `packaging/flatpak/cargo-sources.sh` in this repo does the same with a pinned, checksummed copy of
  the generator. Regenerate it for every new tag.
- **No adb and no scrcpy.** Flathub builds everything from source; Google's prebuilt adb and scrcpy's
  prebuilt phone-side server would each need an exception. Tether doesn't need them: without them,
  phone apps go through Tether Screen, the companion app on the phone, and the Apps page leads with it
  (checked in this repo's code: `apps.rs` `adb_unavailable`). Leave both modules out. Then no
  `TETHER_ADB`/`TETHER_SCRCPY` variables are needed either, and the build works on both x86_64 and
  aarch64, so no `flathub.json` is needed.

**Permissions (finish-args) and why each is there**

Flathub reviews permissions separately (the `flathub/permissions` check) and asks the PR to explain
them. Each one Tether uses, with the reason, the code that needs it, and what's lost without it:

| Permission | Why | Without it |
| --- | --- | --- |
| `--share=network` | KDE Connect itself: UDP and TCP on port 1716 and up, mDNS discovery, TLS to the phone; Tether Screen's connection; update checks against GitHub. | Nothing works. |
| `--share=ipc` | Needed with X11 (shared memory); Flathub's linter rejects X11 without it. | X11 sessions break. |
| `--socket=wayland` | The window. | No window on Wayland. |
| `--socket=fallback-x11` | The window on X11 sessions (i3 and other window managers). | No window on X11. |
| `--device=dri` | GPU drawing for WebKitGTK and the Phone screen window. | Slow software drawing. |
| `--socket=pulseaudio` | Ringing this computer (find my computer from the phone) plays a sound; reading and setting the volume for the phone's volume control (`pactl`). | No ringing sound, no remote volume. |
| `--filesystem=xdg-download` | Files and photos the phone sends are saved straight into Downloads without a dialog each time; the default save folder. | Every received file would need a save dialog. |
| `--talk-name=org.freedesktop.Notifications` | Phone notifications on the desktop with their app icons, action buttons and inline replies, updated in place by id (`notify.rs`, notify-rust). | Phone notifications don't show on the desktop. |
| `--talk-name=org.kde.StatusNotifierWatcher` | The tray icon (StatusNotifierItem); its own bus name is under the app id, so no own-name is needed. No portal exists for tray icons. | No tray icon. |
| `--talk-name=org.mpris.MediaPlayer2.*` | The phone's media remote controls the computer's music and video players, which have any name under `org.mpris.MediaPlayer2.` (`desktopmedia.rs`). The phone's own player is published as `org.mpris.MediaPlayer2.io.github.mh_anwar.Tether`, which Flatpak allows without a permission. | The phone can't control desktop players. |
| `--talk-name=org.freedesktop.ScreenSaver` | "Lock the screen" from the phone, and showing the phone whether the computer is locked (`computer.rs`). | No remote lock. |
| `--talk-name=org.pipewire.Telephony` | Calls through the computer: answer, hang up, mute, keypad over Bluetooth hands-free (`calls.rs`). | No calls on the computer. |
| `--system-talk-name=org.bluez` | Tells whether the phone is paired over Bluetooth, for calls (`calls.rs`). | Calls can't tell whether they'll work. |

Portals Tether already uses instead of permissions: Background (start at login), Dynamic Launcher
(pinning phone apps to the app menu). Not asked for on purpose: `--socket=session-bus` (would bring back
sending this computer's notifications to the phone; decided against on 2026-12-06), `--filesystem=home`,
`--device=all`.

Reviewers may ask why notifications don't use the notification portal: Flathub's rule is that a portal
must be used where a suitable one exists. Checked 2026-12-13:

- Inline reply: the portal spec (v2) defines a button purpose `im.reply-with-text`, but neither backend
  implements it. GNOME Shell ignores button purposes (`js/ui/notificationDaemon.js`); KDE's portal backend
  (now in plasma-workspace, `libnotificationmanager/portalnotificationsmodel.cpp`) reports version 1, with
  v2 reply support still a TODO.
- The portal has no `app_name` and drops custom hints, so notifications would show as Tether rather than
  the phone app, and the `x-kdeconnect-source-device` hint that stops KDE Connect, GSConnect and Valent
  from sending mirrored notifications back to the phone would be lost.
- Updating in place, action buttons and icons do work through the portal (icons as a themed name or a
  sealed file descriptor, not a path).
- Other Flathub messaging apps still use `--talk-name=org.freedesktop.Notifications` (Telegram, Delta
  Chat, Dino, Slack); Fractal, Signal and Element use the portal. Flathub marks apps with this permission
  "potentially unsafe, uses non-portal services".

Sources: https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html,
https://invent.kde.org/plasma/plasma-workspace, https://gitlab.gnome.org/GNOME/gnome-shell,
https://docs.flathub.org/docs/for-app-authors/requirements. Moving to the portal makes sense once both
backends support reply.

## What the AI disclosure must say

Flathub requires you to disclose AI-generated material in the app and its packaging: which parts, and
roughly how much. Write it in your own words. It must cover, truthfully:

- Most of Tether's code (the Rust service and window, the web UI, the Android companion app Tether
  Screen) and nearly all of its documentation were written by AI coding agents working under your
  direction. Your git history shows it: most commits carry a `Co-Authored-By: Claude` line.
- What you did yourself: the direction, the decisions, testing on your own phone and computer, and the
  review of what went in. Say how much of the code you reviewed.
- The metainfo text, the screenshots and the desktop file in the repo were also written or made by agents.
- The manifest in your PR is your own work, written by hand, with no AI help (Flathub doesn't allow
  otherwise).

Flathub may reject an app on the disclosure alone. Disclosure isn't a presumption of acceptance, and
undisclosed AI material can lead to rejection or a ban.

## What reviewers commonly ask

- **Permissions**: each one above, especially the `org.mpris.MediaPlayer2.*` wildcard, `org.bluez` on
  the system bus and direct notifications instead of the portal.
- **Prebuilt files**: none should be in the manifest (see "No adb and no scrcpy").
- **App id and verification**: that the id matches the GitHub account; verify on the website.
- **Metainfo**: it must pass `flatpak run --command=flatpak-builder-lint org.flatpak.Builder appstream
  <file>`; release notes for every version (the repo's metainfo has them for every tag); screenshots
  hosted at a fixed address. Flathub's quality guidelines (not required, but they decide featuring) ask
  for window screenshots at most 1000x700 with the window's shadow; the current ones are full
  1280x800 captures.
- **Linter**: run `flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest <your manifest>`
  and, after a build, `... repo repo`. On this repo's own build the only repo findings are about
  screenshots not being mirrored, which only Flathub's build does.
- **Upstream**: whether you're the developer. You are; say so.
- **Release practice**: tagged versions with release notes, which the repo has.

## The public-history concern

Flathub says apps that have existed only a very short time are generally not accepted, and asks for a
sustained commit history and tagged releases. Tether's first commit is from 2026-11-11, its first release
(0.1.0) from the same day, and the repository went public in December 2026. Ten releases came out in
under a month. A reviewer may ask you to come back after a few months of public releases. Meanwhile
Tether's own Flatpak repository (`docs/flatpak-repo.md`) gives store-style installs and updates.
