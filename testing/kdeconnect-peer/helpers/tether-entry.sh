#!/bin/sh
# Entry point for the Tether-under-test container (same image as the peer, Tether's binary mounted at
# /usr/local/bin/tether). Private session bus with the stand-in notification server and MPRIS player,
# config from $TETHER_CONFIG_JSON, then the daemon in the foreground so `docker logs` has its log.
set -e
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f "$XDG_RUNTIME_DIR/bus"
dbus-daemon --config-file=/etc/tether-peer/session.conf --nofork --nopidfile &
i=0; while [ ! -S "$XDG_RUNTIME_DIR/bus" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done
/usr/local/lib/tether-peer/start-helpers.sh
if [ -n "$TETHER_CONFIG_JSON" ]; then
  mkdir -p "$HOME/.config/tether"
  printf '%s\n' "$TETHER_CONFIG_JSON" >"$HOME/.config/tether/config.json"
fi
exec /usr/local/bin/tether daemon
