# Tether's own Flatpak repository

Store-style installs and updates without Flathub: a signed Flatpak repository on GitHub Pages at
https://mh-anwar.github.io/tether/. People open `tether.flatpakref` from there; GNOME Software or KDE
Discover installs Tether from it, adds a remote named `tether`, and updates it like any store app.
`flatpak update` does the same in a terminal.

## How it's built

- `.github/workflows/flatpak-repo.yml` runs after every Release run started by a tag push (the
  `workflow_run` trigger), and by hand (Actions, "Flatpak repository", "Run workflow", optional tag;
  empty means the latest release). It downloads the release's `Tether-*.flatpak` bundles, so it builds
  nothing itself.
- `packaging/flatpak/flatpak-repo.sh OUT BUNDLE...` imports the bundles into a fresh repository, signs the
  commits and the summary, makes static deltas and the appstream branch (what the stores show), and copies
  in `tether.flatpakref`, `tether.flatpakrepo`, the public key `tether-repo.asc`, the icon and
  `site/index.html`.
- The workflow then installs from the built site through the `.flatpakref`, checking the signature, into a
  throwaway installation, and publishes the site with `actions/deploy-pages`.
- Pull requests that touch these files run the same build and install, without publishing.
- Each run builds the repository afresh with only the newest commit. Flatpak clients only pull the commit
  a ref points at, so updates don't need older commits, and the site stays small.
- x86_64 and aarch64: the Release workflow builds a bundle for each; whatever bundles the release has go in.
  The aarch64 build has no adb or scrcpy, so phone apps there go through Tether Screen.

## The signing key

- RSA 4096, no expiry, user id "Tether Flatpak repository", fingerprint
  `5C3A3E8D0FB3A5AC084FF4E67BA89CFBD916A4A7`. Generated 2026-12-12, replacing the first key
  (`C150DF0D...38656701`, same day) so that an offline backup exists; nothing had been installed from the
  first key's repository beyond tests.
- The private key is the GitHub Actions secret `FLATPAK_REPO_GPG_PRIVATE_KEY` (ASCII-armored, no
  passphrase), plus one offline backup the maintainer keeps outside the repository. Never in the
  repository.
- The public key is `packaging/flatpak/tether-repo.asc`; `tether.flatpakref` and `tether.flatpakrepo`
  carry the same key base64-encoded in `GPGKey=`. `flatpak-repo.sh` refuses to build if the secret key or
  either file doesn't match `tether-repo.asc`.
- Losing the secret (deleting it, or GitHub losing it) means a new key: installs from the old one keep
  working but stop updating until people install the new `.flatpakref` again (flatpak doesn't accept a
  new key for an existing remote by itself). Replacing it: generate a key, put its armored private key in
  the secret, update `tether-repo.asc` and the `GPGKey=` lines, and say in the release notes that people
  should open the new `.flatpakref`.

## How the app tells

`flatpak.rs` `store_updates`: an install whose origin is `flathub` or `tether` (the `SuggestRemoteName` of
the `.flatpakref`) updates from its store, so the window says so and doesn't point at the releases page.
A `.flatpak` bundle's origin is `tether-origin`, which has no address to update from.

## Checked (2026-12-12)

In a Debian trixie container with flatpak 1.16 (not on the box itself): built the site from the v1.1.0
release bundle, installed through the `.flatpakref` into a throwaway `FLATPAK_USER_DIR` (`--no-deps`,
skipping the GNOME runtime), rebuilt the site from the v1.2.0 bundle, and `flatpak update` moved the
install to 1.2.0 with origin `tether`. A repository signed with another key was refused.

Not checked: GNOME Software and Discover opening the `.flatpakref` from a browser, and showing the update
(no desktop here).
