#!/usr/bin/env bash
# Runs a WebDriver test against the real window: virtual screen, fake phone, tauri-driver (which starts
# the window through WebKitWebDriver). Same isolated Tether as run.sh (its config, pairing and data).
# Usage: testing/ui/wd.sh [test.py]   (default: testing/ui/test_window.py)
# Needs: tauri-driver (`cargo install tauri-driver --locked`), WebKitWebDriver (Debian/Ubuntu package
# webkitgtk-webdriver), a debug build, and the fake phone paired once (run.sh start + accept).
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${CARGO_TARGET_DIR:-$ROOT/target}/debug
if [ "${TETHER_SKIP_PHONE:-0}" != 1 ]; then
  "$ROOT/testing/ui/require_phone.sh" "$BIN"
fi
W=${TETHER_UI_DIR:-/tmp/tether-ui-$USER}
DISPLAY_NUM=${WD_DISPLAY:-:59}
PORT=${WD_PORT:-14444}
TEST=${1:-$ROOT/testing/ui/test_window.py}
# Wait for our own 96 DPI server. An existing socket can belong to a different test or desktop.
# Check this before touching the test data or starting the daemon.
exec {ready}< <(exec Xvfb "$DISPLAY_NUM" -displayfd 1 -dpi 96 -screen 0 1400x900x24 -nolisten tcp)
xvfb=$!
stop_display() {
  kill "$xvfb" 2>/dev/null || true
  wait "$xvfb" 2>/dev/null || true
}
trap stop_display EXIT
if ! read -r -t 10 -u "$ready" display || [ ":$display" != "$DISPLAY_NUM" ]; then
  echo "Could not start Xvfb on $DISPLAY_NUM. Check that Xvfb is installed and WD_DISPLAY is free." >&2
  exit 1
fi
exec {ready}<&-
export TOKIO_WORKER_THREADS=2 LP_NUM_THREADS=2 WEBKIT_DISABLE_COMPOSITING_MODE=1
# Hermetic: the daemon (and the window's own daemon) listen on loopback only and neither broadcast nor
# use mDNS, so a real KDE Connect device on the LAN can't join the run. The fake phone dials 127.0.0.1.
export TETHER_BIND=127.0.0.1
export XDG_CONFIG_HOME=$W/cfg XDG_DATA_HOME=$W/data XDG_STATE_HOME=$W/state XDG_RUNTIME_DIR=$W/run DISPLAY=$DISPLAY_NUM
mkdir -p "$W"/cfg/tether "$W"/data "$W"/run && chmod 700 "$W"/run
[ -f "$W/cfg/tether/config.json" ] || echo "{\"device_name\":\"Workstation\",\"mirror_notifications\":false,\"downloads_dir\":\"$W/dl\"}" > "$W/cfg/tether/config.json"

# Every run starts from the same phone-apps state: stand-in adb/scrcpy, never paired for apps.
export FAKE_APPS_DIR=$W/apps-wd TETHER_ADB=$ROOT/testing/apps/adb TETHER_SCRCPY=$ROOT/testing/apps/scrcpy TETHER_SSH=$ROOT/testing/apps/ssh
rm -rf "$FAKE_APPS_DIR" "$W/data/tether/apps-paired" "$W/data/tether/apps-connect-address" && mkdir -p "$FAKE_APPS_DIR"
# WD_FLATPAK=1: as inside a Flatpak built without adb and scrcpy (Flathub's build, aarch64).
if [ "${WD_FLATPAK:-0}" = 1 ]; then
  export FLATPAK_ID=io.github.mh_anwar.Tether TETHER_ADB=/nonexistent TETHER_SCRCPY=/nonexistent
fi
# The service keeps the phone's conversations between runs; a thread an earlier run's checks added (the
# fake phone doesn't know it) would be picked by later checks that send to the first thread. Start clean.
# Icons too: the service downloads one only when it isn't on disk, and CI always starts without them.
# Link previews likewise: test_messages.py counts the fetches.
rm -f "$W/data/tether/chats.json" "$W/data/tether/spam.json"
rm -rf "$W/data/tether/cache" "$W/data/tether/scheduled.json" "$W/data/tether/icons" "$W/data/tether/link-previews"
# Tether Screen: a stand-in app inside the fake phone, never paired at the start, switch off. Link
# previews at their default.
export FAKE_SCREEN_PORT=${FAKE_SCREEN_PORT:-17651} FAKE_SCREEN_LOG=$W/screen-input.jsonl
# test_screen_emulator.py points this at the real app on an emulator instead.
export FAKE_SCREEN_CONTROL=$W/screen-control TETHER_SCREEN_ADDR=${TETHER_SCREEN_ADDR:-127.0.0.1:$FAKE_SCREEN_PORT}
rm -f "$W/data/tether/screen.json" "$FAKE_SCREEN_LOG" "$FAKE_SCREEN_CONTROL"
python3 - "$W/cfg/tether/config.json" <<'PY'
import json, sys
p = sys.argv[1]; c = json.load(open(p)); c.pop("screen_companion", None); c.pop("link_previews", None); json.dump(c, open(p, "w"))
PY
# Link previews: test_messages.py serves the linked pages on 127.0.0.1. Only with this may the service
# fetch a preview from loopback; real use refuses every local and private address.
export TETHER_PREVIEW_ALLOW_LOOPBACK=1
# Speed up stand-in timers for automated window runs without changing production defaults.
export TETHER_TEST_SCRCPY_WAIT_MS=${TETHER_TEST_SCRCPY_WAIT_MS:-200}
export TETHER_TEST_SCREEN_POKE_MS=${TETHER_TEST_SCREEN_POKE_MS:-150}
export FAKE_PHONE_FAST=${FAKE_PHONE_FAST:-1}
# Call mute goes through a stand-in wpctl; the microphone starts unmuted.
export TETHER_WPCTL=$ROOT/testing/calls/wpctl FAKE_WPCTL_STATE=$W/mic-muted
rm -f "$FAKE_WPCTL_STATE" "$FAKE_WPCTL_STATE.log"

pids=()
cleanup() {
  for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done
  stop_display
  # The window starts its own daemon for this data folder; stop it too.
  for p in $(pgrep -u "$UID" -x tether || true); do
    if grep -Fzxq "XDG_DATA_HOME=$W/data" "/proc/$p/environ" 2>/dev/null; then
      kill "$p" 2>/dev/null || true
    fi
  done
}
trap cleanup EXIT
# A session bus of its own, as on GNOME without the AppIndicator extension (no tray), so the
# Settings note about the tray shows whatever desktop runs the test.
export XDG_CURRENT_DESKTOP=GNOME
dbus-daemon --session --nofork --print-address=3 3>"$W/bus" 2>/dev/null & pids+=($!)
for _ in $(seq 50); do [ -s "$W/bus" ] && break; sleep 0.1; done
DBUS_SESSION_BUS_ADDRESS=$(head -1 "$W/bus")
export DBUS_SESSION_BUS_ADDRESS
"$BIN/tether" daemon > "$W/daemon.log" 2>&1 & pids+=($!)
# Ready once its API socket is up (opened after every listener); a short margin for the tasks it
# starts alongside, so the hermetic check below sees all their sockets.
for _ in $(seq 100); do [ -S "$W/run/tether/tether.sock" ] && break; sleep 0.05; done
sleep 0.1
DAEMON_PORT=$(sed -n 's/.* on tcp \([0-9]*\).*/\1/p' "$W/daemon.log" | head -1)
# Proof that nothing outside this machine can reach it (fails the run if it could).
"$ROOT/testing/ui/assert_hermetic.sh" "${pids[1]}" "$DAEMON_PORT"
export FAKE_MOUSEPAD_LOG=$W/mousepad.jsonl
: > "$FAKE_MOUSEPAD_LOG"
# The test drops packets here for the fake phone to send (untrusted text, extra notifications).
export FAKE_PHONE_CONTROL=$W/phone-control
rm -rf "$FAKE_PHONE_CONTROL" && mkdir -p "$FAKE_PHONE_CONTROL"
# The phone's file server, once the service has created its key (after the first run).
if [ -f "$W/data/tether/key.der" ] && command -v sshd >/dev/null; then
  "$ROOT/testing/phone-files/serve.sh" "$W" "$W/data" "${FAKE_SFTP_PORT:-${SFTP_PORT:-2300}}" > "$W/sftp.out" & pids+=($!)
  for _ in $(seq 50); do [ -s "$W/sftp.out" ] && break; sleep 0.1; done
  FAKE_SFTP=$(head -1 "$W/sftp.out")
  export FAKE_SFTP
fi
if [ "${TETHER_SKIP_PHONE:-0}" != 1 ]; then
  "$BIN/examples/fake_phone" "${TETHER_PHONE_ADDRESS:-127.0.0.1:$DAEMON_PORT}" "$W/phone" > "$W/phone.log" 2>&1 & pids+=($!)
fi
"${TAURI_DRIVER:-$HOME/.cargo/bin/tauri-driver}" --port "$PORT" --native-port $((PORT + 1)) > "$W/wd.log" 2>&1 & pids+=($!)
for _ in $(seq 100); do (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null && break; sleep 0.1; done
# RUST_LOG changes uv's own logging; keep it out.
env -u RUST_LOG PYTHONUNBUFFERED=1 WD_URL="http://127.0.0.1:$PORT" TETHER_APP="$BIN/tether-app" \
  uv run -q --no-project --with selenium --with python-xlib python "$TEST"
