#!/bin/sh
# Starts a session bus at a fixed path (so `docker exec` / cli.sh can reach it), then kdeconnectd on that bus.
set -e
mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
rm -f "$XDG_RUNTIME_DIR/bus"

dbus-daemon --config-file=/etc/tether-peer/session.conf --nofork --nopidfile &
i=0; while [ ! -S "$XDG_RUNTIME_DIR/bus" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i+1)); done

# interop.sh sets PEER_HELPERS=1: stand-in notification server and MPRIS player plus a bus monitor, started
# before kdeconnectd so it finds a notification server (ping, shared text and mirrored notifications show up
# in $HELPER_LOG_DIR/notifications.jsonl).
if [ "$PEER_HELPERS" = 1 ]; then /usr/local/lib/tether-peer/start-helpers.sh; fi

exec kdeconnectd "$@"
