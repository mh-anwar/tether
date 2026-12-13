
## Installing with an agent

Paste this to your agent (Claude Code, Codex, Cursor or any other):

```text
Install Tether on this computer by following https://github.com/mh-anwar/tether/blob/main/INSTALL.md
and pair it with my phone. Tell me what I need to do on the phone.
```

Agents: [INSTALL.md](https://github.com/mh-anwar/tether/blob/main/INSTALL.md) has the steps, with a check
after each. Already installed? `tether update`, or `flatpak update --user -y io.github.mh_anwar.Tether`
for the Flatpak. The desktop files here are listed with their SHA-256 in `SHA256SUMS`.

| File | For |
| --- | --- |
| `Tether_*_amd64.deb` | Ubuntu, Debian, Mint, Pop!_OS (x86_64) |
| `Tether-*.x86_64.rpm` | Fedora, openSUSE (x86_64) |
| `Tether_*_amd64.AppImage` | Any distribution, no install (x86_64) |
| `tether-linux-x86_64.tar.gz` | Install into `~/.local` without admin rights (x86_64) |
| `Tether-x86_64.flatpak`, `Tether-aarch64.flatpak` | Single-file Flatpak; the [repository](https://mh-anwar.github.io/tether/tether.flatpakref) is better, it updates |
| `tether-android.apk` | The optional Tether app for the phone: two-factor codes and phone apps in windows (Android 10+) |
