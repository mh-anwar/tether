#!/usr/bin/env bash
# Runs the daemon stand-in scripts and all WebDriver window suites in parallel with isolated
# displays, ports and XDG folders. Used by CI's `window` job and runnable locally under Xvfb.
# Needs: `cargo build -p tether -p tether-app -p tether-core --bins --example fake_phone`,
# tauri-driver, WebKitWebDriver, xvfb, openssh-server, xdotool, uv.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${CARGO_TARGET_DIR:-$ROOT/target}/debug
"$ROOT/testing/ui/require_phone.sh" "$BIN"
BASE=${TETHER_UI_DIR:-/tmp/tether-wd}
export WD_SHOTS=${WD_SHOTS:-0}

rm -rf "$BASE" "$BASE"-1 "$BASE"-2 "$BASE"-3 /tmp/tether-standin
mkdir -p "$BASE"/{cfg/tether,data,run,state} /tmp/tether-standin
chmod 700 "$BASE/run"

# 1. Pair the stand-in phone once into $BASE; each WebDriver worker copies this paired seed.
pair_seed() {
  local t0=$SECONDS
  export XDG_CONFIG_HOME=$BASE/cfg XDG_DATA_HOME=$BASE/data XDG_STATE_HOME=$BASE/state XDG_RUNTIME_DIR=$BASE/run
  export TETHER_BIND=127.0.0.1 TETHER_PORT=14800 TOKIO_WORKER_THREADS=2
  echo "{\"mirror_notifications\":false,\"clipboard_sync\":false,\"downloads_dir\":\"$BASE/dl\"}" > "$XDG_CONFIG_HOME/tether/config.json"
  "$BIN/tether" daemon > "$BASE/pair-daemon.log" 2>&1 & local daemon=$!
  for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/tether/tether.sock" ] && break; sleep 0.05; done
  "$BIN/examples/fake_phone" 127.0.0.1:14800 "$BASE/phone" > "$BASE/pair-phone.log" 2>&1 & local phone=$!
  trap 'kill "$daemon" "$phone" 2>/dev/null || true' RETURN
  for _ in $(seq 100); do
    if "$BIN/tether" accept >/dev/null 2>&1; then break; fi
    sleep 0.1
  done
  for _ in $(seq 50); do [ -f "$BASE/phone/paired" ] && break; sleep 0.1; done
  [ -f "$BASE/phone/paired" ] || { echo "FAIL: fake phone did not finish pairing"; cat "$BASE/pair-daemon.log" "$BASE/pair-phone.log"; exit 1; }
  kill "$daemon" "$phone" 2>/dev/null || true
  wait "$daemon" "$phone" 2>/dev/null || true
  trap - RETURN
  echo "Paired stand-in phone in $((SECONDS - t0))s"
}

pair_seed

# Pre-warm uv's Python environments once so parallel workers don't contend on package setup.
env -u RUST_LOG uv run -q --no-project --with selenium --with python-xlib python -c ""
env -u RUST_LOG uv run -q --no-project --with dbus-fast --with dbus-next --with python-xlib python -c ""

for i in 1 2 3; do
  cp -a "$BASE" "$BASE-$i"
  sed -i "s|$BASE/dl|$BASE-$i/dl|g" "$BASE-$i/cfg/tether/config.json"
done

worker_main() {
  local t0=$SECONDS
  TETHER_UI_DIR="$BASE-1" WD_DISPLAY=:74 WD_PORT=14444 TETHER_PORT=14810 FAKE_SCREEN_PORT=17651 SFTP_PORT=2300 \
    "$ROOT/testing/ui/wd.sh"
  echo "[worker main-window finished in $((SECONDS - t0))s]"
}

worker_calls_codes_screen() {
  local t0=$SECONDS
  local env_common=(TETHER_UI_DIR="$BASE-2" WD_DISPLAY=:75 WD_PORT=14454 TETHER_PORT=14820 FAKE_SCREEN_PORT=17652 SFTP_PORT=2301)
  env "${env_common[@]}" "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_calls.py"
  env "${env_common[@]}" "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_codes.py"
  env "${env_common[@]}" "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_screen.py"
  echo "[worker calls-codes-screen finished in $((SECONDS - t0))s]"
}

worker_features_msgs_flatpak_agents() {
  local t0=$SECONDS
  local env_common=(TETHER_UI_DIR="$BASE-3" WD_DISPLAY=:76 WD_PORT=14464 TETHER_PORT=14830 FAKE_SCREEN_PORT=17653 SFTP_PORT=2302)
  env "${env_common[@]}" "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_features.py"
  env "${env_common[@]}" "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_messages.py"
  env "${env_common[@]}" WD_FLATPAK=1 "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_flatpak.py"
  env "${env_common[@]}" "$ROOT/testing/ui/wd.sh" "$ROOT/testing/ui/test_agents.py"
  echo "[worker features-msgs-flatpak-agents finished in $((SECONDS - t0))s]"
}

worker_standin() {
  local t0=$SECONDS
  TETHER_PORT=14840 MEDIA_DISPLAY=:72 python3 "$ROOT/testing/media/e2e.py"
  TETHER_PORT=14850 WD_DISPLAY=:71 TETHER_UI_DIR=/tmp/tether-standin/computer python3 "$ROOT/testing/computer/test_computer.py"
  TETHER_PORT=14920 TETHER_UI_DIR=/tmp/tether-standin/cli python3 "$ROOT/testing/calls/cli_e2e.py"
  TETHER_PORT=14910 TETHER_UI_DIR=/tmp/tether-standin/missed python3 "$ROOT/testing/calls/missed_e2e.py"
  TETHER_PORT=14740 TETHER_UI_DIR=/tmp/tether-standin "$ROOT/testing/ui/tray_e2e.sh"
  echo "[worker standin finished in $((SECONDS - t0))s]"
}

names=(main-window calls-codes-screen features-msgs-flatpak-agents standin)
fns=(worker_main worker_calls_codes_screen worker_features_msgs_flatpak_agents worker_standin)
pids=()
t_all=$SECONDS

for i in "${!names[@]}"; do
  "${fns[$i]}" > "$BASE/worker-${names[$i]}.log" 2>&1 &
  pids+=($!)
done

fail=0
for i in "${!names[@]}"; do
  rc=0
  wait "${pids[$i]}" || rc=$?
  echo "==================== ${names[$i]} (exit $rc) ===================="
  cat "$BASE/worker-${names[$i]}.log"
  if [ "$rc" -ne 0 ]; then
    fail=1
  fi
done

# Collect per-worker daemon/wd logs under $BASE for CI diagnostics on failure.
for i in 1 2 3; do
  mkdir -p "$BASE/w$i"
  cp "$BASE-$i"/*.log "$BASE/w$i/" 2>/dev/null || true
done

echo "All window and stand-in suites finished in $((SECONDS - t_all))s (fail=$fail)"
exit "$fail"
