#!/usr/bin/env bash
# The XEmbed tray under a real polybar (internal/tray): the icon docks into polybar's wrapper window,
# then real X clicks at the icon's position must work: left click opens the window (a stand-in
# tether-app records the start), middle click does nothing, right click opens Tether's own menu, a
# second click while the menu is open closes it, and Escape closes it. The stand-in trayhost.py has no
# wrapper window, which is why only this script found that polybar's wrapper swallowed the clicks.
# Usage: testing/ui/tray_polybar.sh
# Needs: polybar, xdotool, xwininfo, Xvfb; debug build of tether (see tray_e2e.sh). Skips (exit 0) when
# polybar isn't installed.
# Env: TETHER_UI_DIR (default /tmp/tether-ui-$USER), TETHER_PORT (default 14741), WD_DISPLAY (default :59),
#      WITH_I3=1 runs i3 as the window manager too.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${CARGO_TARGET_DIR:-$ROOT/target}/debug
W=${TETHER_UI_DIR:-/tmp/tether-ui-$USER}/tray-polybar
PORT=${TETHER_PORT:-14741}
DISPLAY_NUM=${WD_DISPLAY:-:59}
for tool in polybar xdotool xwininfo Xvfb; do
  command -v "$tool" >/dev/null || { echo "SKIP: $tool is not installed"; exit 0; }
done
rm -rf "$W" && mkdir -p "$W"/cfg/tether "$W"/data "$W"/run "$W"/bin && chmod 700 "$W"/run
echo '{"device_name":"Workstation","mirror_notifications":true,"clipboard_sync":false,"mdns":false}' > "$W/cfg/tether/config.json"
export XDG_CONFIG_HOME=$W/cfg XDG_DATA_HOME=$W/data XDG_STATE_HOME=$W/state XDG_RUNTIME_DIR=$W/run TETHER_PORT=$PORT
export XDG_CURRENT_DESKTOP=i3 XDG_SESSION_TYPE=x11 TOKIO_WORKER_THREADS=2 DISPLAY=$DISPLAY_NUM
unset WAYLAND_DISPLAY RUST_LOG
[ -z "${TRAY_LOG:-}" ] || export RUST_LOG=$TRAY_LOG  # for example TRAY_LOG=tether=debug

# The daemon starts "tether-app" next to itself when the window should open; the stand-in only records it.
cp "$BIN/tether" "$W/bin/tether"
printf '#!/bin/sh\necho start >> "%s/opened"\n' "$W" > "$W/bin/tether-app"
chmod +x "$W/bin/tether-app"

cat > "$W/polybar.ini" <<'EOF'
[bar/test]
width = 100%
height = 30
background = #222222
foreground = #dddddd
modules-right = tray
tray-position = none

[module/tray]
type = internal/tray
tray-spacing = 4px
tray-size = 60%
EOF

pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; }
trap cleanup EXIT
fail() { echo "FAIL $*"; exit 1; }

Xvfb "$DISPLAY_NUM" -screen 0 1400x900x24 -nolisten tcp >/dev/null 2>&1 & pids+=($!)
sleep 1
if [ "${WITH_I3:-}" = 1 ]; then
  mkdir -p "$W/cfg/i3" && echo 'font pango:monospace 8' > "$W/cfg/i3/config"  # no first-run dialog
  i3 > "$W/i3.log" 2>&1 & pids+=($!)
  sleep 1
fi
dbus-daemon --session --nofork --print-address=3 3>"$W/bus" & pids+=($!)
for _ in $(seq 50); do [ -s "$W/bus" ] && break; sleep 0.1; done
export DBUS_SESSION_BUS_ADDRESS=$(head -1 "$W/bus")
polybar -c "$W/polybar.ini" test > "$W/polybar.log" 2>&1 & pids+=($!)
sleep 2
"$W/bin/tether" daemon > "$W/daemon.log" 2>&1 & pids+=($!)

# The icon window: it has the WM_CLASS instance "tether" (the menu is "tether-menu").
icon=""
for _ in $(seq 100); do
  icon=$(xdotool search --classname "^tether$" 2>/dev/null | head -1 || true)
  [ -n "$icon" ] && break
  sleep 0.1
done
[ -n "$icon" ] || fail "the icon never docked (see $W/polybar.log)"
sleep 1
read -r X Y WIDTH HEIGHT < <(xwininfo -id "$icon" | awk '
  /Absolute upper-left X/ {x=$4} /Absolute upper-left Y/ {y=$4} /Width:/ {w=$2} /Height:/ {h=$2}
  END {print x, y, w, h}')
CX=$((X + WIDTH / 2)); CY=$((Y + HEIGHT / 2))
echo "docked: icon ${WIDTH}x${HEIGHT} at $X,$Y (click at $CX,$CY)"
shot() { uv run -q --no-project --with pillow python "$ROOT/testing/ui/shot.py" "$DISPLAY_NUM" "$1" >/dev/null; }
shot "$W/polybar-bar.png"
menu_open() { xdotool search --onlyvisible --classname "^tether-menu$" >/dev/null 2>&1; }
opened() { [ -f "$W/opened" ] && wc -l < "$W/opened" || echo 0; }

# Left click opens the window.
xdotool mousemove "$CX" "$CY" click 1
for _ in $(seq 50); do [ "$(opened)" -ge 1 ] && break; sleep 0.1; done
[ "$(opened)" -ge 1 ] || fail "left click didn't open the window"
echo "left click opened the window"

# Middle click does nothing.
before=$(opened)
xdotool mousemove "$CX" "$CY" click 2
sleep 1
menu_open && fail "middle click opened the menu"
[ "$(opened)" = "$before" ] || fail "middle click opened the window"
echo "middle click did nothing"

# Right click opens the menu; a click on the icon again closes it.
xdotool mousemove "$CX" "$CY" click 3
for _ in $(seq 30); do menu_open && break; sleep 0.1; done
menu_open || { shot "$W/polybar-fail.png"; xwininfo -root -tree > "$W/tree.txt"; fail "right click didn't open the menu"; }
shot "$W/polybar-menu.png"
echo "right click opened the menu"
xdotool mousemove "$CX" "$CY" click 3
sleep 0.7
menu_open && fail "a click on the icon didn't close the open menu"
echo "a click on the icon closed the menu"

# Open again and close it with Escape, then with a click elsewhere.
xdotool mousemove "$CX" "$CY" click 3
for _ in $(seq 30); do menu_open && break; sleep 0.1; done
menu_open || fail "the menu didn't open the second time"
xdotool key Escape
sleep 0.7
menu_open && fail "Escape didn't close the menu"
xdotool mousemove "$CX" "$CY" click 3
for _ in $(seq 30); do menu_open && break; sleep 0.1; done
xdotool mousemove 200 600 click 1
sleep 0.7
menu_open && fail "a click elsewhere didn't close the menu"
echo "Escape and a click elsewhere closed the menu"
echo "PASS (look at $W/polybar-bar.png and polybar-menu.png)"
