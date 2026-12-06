#!/bin/sh
# Start the stand-in notification server, the stand-in MPRIS player and a bus monitor on this
# container's session bus. Logs go to $HELPER_LOG_DIR (default /tmp/interop); interop.py reads them.
set -e
HELPER_LOG_DIR="${HELPER_LOG_DIR:-/tmp/interop}"
export HELPER_LOG_DIR
mkdir -p "$HELPER_LOG_DIR"
D=/usr/local/lib/tether-peer
# Signals and method calls only (no replies), so the log stays greppable. Appends: survives restarts.
dbus-monitor --session "type='signal'" "type='method_call'" >>"$HELPER_LOG_DIR/bus.log" 2>&1 &
python3 "$D/fake_notifications.py" >>"$HELPER_LOG_DIR/helpers.log" 2>&1 &
python3 "$D/fake_mpris.py" >>"$HELPER_LOG_DIR/helpers.log" 2>&1 &
# Wait until both names are owned, so kdeconnectd/Tether see a notification server from the start.
i=0
while [ $i -lt 50 ]; do
  names=$(gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
            --method org.freedesktop.DBus.ListNames 2>/dev/null || true)
  case "$names" in *org.freedesktop.Notifications*org.mpris.MediaPlayer2.interop*|*org.mpris.MediaPlayer2.interop*org.freedesktop.Notifications*) exit 0 ;; esac
  sleep 0.1; i=$((i+1))
done
echo "start-helpers: helpers did not come up, see $HELPER_LOG_DIR/helpers.log" >&2
