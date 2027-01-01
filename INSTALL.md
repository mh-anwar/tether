# Installing Tether for your user

This page is written for AI agents (Claude Code, Codex, Cursor and others) that install Tether on a
person's Linux computer. A person can follow it too. Work through it top to bottom; each step says how
to check it worked. Do the computer side yourself and give your user only the steps on their phone.

Tether is a desktop app and a background service (`tether-app` and `tether`, respectively). The phone runs the KDE
Connect app from Google Play or F-Droid; the Tether app for Android is optional and adds two-factor
codes and phone apps in windows.

## 1. Check the computer

First, is Tether already installed? Then update that install instead of adding a second one, and go
to [Updating](#updating-and-removing).

```sh
tether --version 2>/dev/null; ls ~/.local/bin/tether* 2>/dev/null     # ~/.local/bin: the .tar.gz install
flatpak list --user 2>/dev/null | grep -i tether                     # Flatpak
dpkg -l 2>/dev/null | grep -i tether; rpm -qa 2>/dev/null | grep -i tether   # .deb / .rpm
```

Then the computer itself:

```sh
uname -m                                   # x86_64 or aarch64
. /etc/os-release && echo "$ID $VERSION_ID"
command -v flatpak; command -v apt dnf zypper pacman
sudo -n true 2>/dev/null && echo "sudo without a password"
pgrep -a 'kdeconnectd|valent|gsconnect' || true
```

- Tether needs a graphical session (X11 or Wayland) for its window; the `tether` command works without one.
- KDE Connect, Valent and GSConnect use the same ports. If one runs, tell your user Tether replaces it
  and ask before you stop it and turn off its start at login (KDE Connect: its autostart entry in
  `/etc/xdg/autostart` or `~/.config/autostart`; GSConnect: `gnome-extensions disable
  gsconnect@andyholmes.github.io`).

## 2. Install

Pick the first that fits.

**A. Flatpak (best: updates itself through the software store, no admin rights, x86_64 and aarch64)**

```sh
flatpak install --user -y https://mh-anwar.github.io/tether/tether.flatpakref
```

The command is then `flatpak run --command=tether io.github.mh_anwar.Tether` instead of `tether`. Make
it easier for your user and yourself:

```sh
mkdir -p ~/.local/bin
export PATH="$HOME/.local/bin:$PATH"
test ! -e ~/.local/bin/tether && printf '#!/bin/sh\nexec flatpak run --command=tether io.github.mh_anwar.Tether "$@"\n' > ~/.local/bin/tether && chmod +x ~/.local/bin/tether
```

The release Flatpak bundles adb and scrcpy on x86_64 only. On either architecture you can use
the Tether app on Android for phone apps without Wireless debugging.

**B. A package, x86_64 only (needs sudo)**

```sh
(
  set -eu
  cd "$(mktemp -d)"
  base=https://github.com/mh-anwar/tether/releases
  tag=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$base/latest")
  version=${tag##*/v}
  package="Tether_${version}_amd64.deb"  # Fedora or openSUSE: "Tether-${version}-1.x86_64.rpm"
  curl -fsSLO "$base/download/v$version/$package"
  curl -fsSLO "$base/download/v$version/SHA256SUMS"
  sha256sum --ignore-missing -c SHA256SUMS
  sudo apt install -y "./$package"  # Fedora: sudo dnf install "./$package"   openSUSE: sudo zypper install "./$package"
)
```

**C. No admin rights and no Flatpak, x86_64 only (installs into ~/.local)**

```sh
(
  set -eu
  cd "$(mktemp -d)"
  base=https://github.com/mh-anwar/tether/releases/latest/download
  curl -fsSLO "$base/tether-linux-x86_64.tar.gz"
  curl -fsSLO "$base/SHA256SUMS"
  sha256sum --ignore-missing -c SHA256SUMS
  tar xzf tether-linux-x86_64.tar.gz
  cd tether-linux-x86_64
  ./install.sh
)
export PATH="$HOME/.local/bin:$PATH"
```

`install.sh` says if WebKitGTK 4.1 is missing (the window needs it; the command works without it). It
installs into `~/.local/bin`, which must also be on `PATH` in future sessions. Arch Linux: use A or C.

Check that `tether --version` prints the version you installed. For Flatpak you can also use
`flatpak run --command=tether io.github.mh_anwar.Tether --version`.

## 3. Start it

```sh
setsid -f tether-app >/dev/null 2>&1        # the window; it starts the service. Flatpak: setsid -f flatpak run io.github.mh_anwar.Tether
tether autostart on                         # start at every login (the window turns this on too)
tether devices                              # the service answers; nearby phones are listed
```

If `tether devices` says Tether isn't running, start it again and read `tether log`.

With a firewall, the phone can't find the computer until ports 1714 to 1764 are open (TCP and UDP). Ask
your user before you change it:

```sh
sudo ufw allow 1714:1764/tcp && sudo ufw allow 1714:1764/udp                       # ufw
sudo firewall-cmd --permanent --add-service=kdeconnect && sudo firewall-cmd --reload  # firewalld
```

## 4. Pair the phone (your user does the phone side)

Give your user these steps, then pair from the computer:

1. On the phone, install **KDE Connect** from Google Play or F-Droid and open it.
2. Make sure the phone is on the same Wi-Fi as this computer.

```sh
tether devices                              # wait until the phone shows up as available
tether pair                                 # the phone asks to accept
```

3. Compare the codes on both screens. Tap Accept on the phone only if they match.

Check: `tether status` says the phone is connected. Battery and signal show once the phone next
reports them, which can take a few minutes. If the phone never shows up (VPN, guest Wi-Fi), get the
phone's IP address from your user (the phone's Wi-Fi settings, the connected network's details) and run
`tether connect 192.168.x.y`.

Then the Devices page in the window lists which phone permissions are still off. Read them to your user
as phone steps (in KDE Connect on the phone: tap this computer's name, then the three dots, then
Plugin settings).

## 5. The Tether app on the phone (optional)

For two-factor codes on the computer and phone apps in windows. Android 10 or newer.

```sh
cd "$(mktemp -d)" && curl -fsSLO https://github.com/mh-anwar/tether/releases/latest/download/tether-android.apk
tether share tether-android.apk             # lands in the phone's Downloads
```

Then your user, on the phone: open the file from the notification, allow installing from this source,
install, open Tether, and follow its setup. The window's Apps and Codes pages say what's still missing.

## 6. Let yourself use the phone (optional)

Ask which agent your user wants to connect. In **Settings → Agents → Connect an agent**,
copy the Claude Code or Codex command for this installation. It handles Flatpak too. Run
only the selected command, then start a new client session. For a native install on PATH:

```sh
claude mcp add tether -- "$(command -v tether)" mcp      # Claude Code
codex mcp add tether -- "$(command -v tether)" mcp       # Codex
```

Leave the switches to your user. Before enabling **Let agents use my phone**, have them
review the saved permissions. **Two-factor codes** is selected by default. For a first
check, ask for the battery level. That needs only the main switch.

Screen viewing and control each start off and need the paired Android Tether app, Phone
apps enabled in Features and an active sharing session. Approve sharing on Android when
asked. Screenshots may expose codes to the agent. Screen input can make purchases or
send messages without the messaging tools’ confirmation. [Permission details](docs/agents.md)

## Updating and removing

When upgrading from 1.5.0, review **Settings → Agents**. Ring, media and app access now
need separate permission even for existing agents. Update the Android app by installing
the new direct APK over the old one. Uninstalling first can lose pairing and codes.
Open Tether on the phone after updating. To keep using phone control, review the new
question and tap **Agree** even if Accessibility is already on. **Not now** keeps codes available.

- Flatpak: `flatpak update --user -y io.github.mh_anwar.Tether`.
- Package or `install.sh`: `tether update`. It installs the new version and restarts the service; if
  the window is open, close it and open it again. (Also offered once a day in the window.) A `.deb` or
  `.rpm` install saves the new package and prints the install command, which needs sudo.
- Remove: `flatpak uninstall --user io.github.mh_anwar.Tether`, `sudo apt remove tether`, `sudo dnf remove Tether`, or `./install.sh
  --remove` from the unpacked folder. Pairing and messages stay in `~/.local/share/tether` until you
  delete that folder.

## When something doesn't work

`tether log` prints where the service's log is. The README's
[Troubleshooting](README.md#troubleshooting) covers phones that don't show up, features that do nothing
and Bluetooth calls. `tether apps doctor` explains what blocks phone apps.
