#!/usr/bin/env bash
# Proves a test daemon can't be reached from outside this machine: every socket it holds is on
# 127.0.0.1, and its TCP port refuses connections to this machine's other addresses (what a phone or
# another KDE Connect on the LAN would use). A real device that connected to an earlier test run, and a
# Docker container that reached the test service over the bridge, are the cases this guards against.
# Usage: assert_hermetic.sh DAEMON_PID TCP_PORT
set -euo pipefail
pid=$1 port=$2
sockets=$(ss -H -ltunp 2>/dev/null | grep "pid=$pid," || true)
[ -n "$sockets" ] || { echo "hermetic: no sockets found for pid $pid" >&2; exit 1; }
if printf '%s\n' "$sockets" | awk '{print $5}' | grep -qv '^127\.0\.0\.1:'; then
  echo "hermetic: the daemon listens beyond loopback:" >&2
  printf '%s\n' "$sockets" | awk '{print "  " $1, $5}' | grep -v ' 127\.0\.0\.1:' >&2
  exit 1
fi
# Nothing joined the mDNS port either (it binds 0.0.0.0:5353).
if printf '%s\n' "$sockets" | awk '{print $5}' | grep -q ':5353$'; then
  echo "hermetic: the daemon opened the mDNS port" >&2; exit 1
fi
# Active check: connect to every other IPv4 address of this machine. Refused or timing out is fine.
for ip in $(ip -4 -o addr show | awk '{split($4, a, "/"); print a[1]}' | grep -v '^127\.'); do
  if python3 - "$ip" "$port" <<'P'
import socket, sys
s = socket.socket()
s.settimeout(2)
try:
    s.connect((sys.argv[1], int(sys.argv[2])))
except OSError:
    sys.exit(1)
sys.exit(0)
P
  then echo "hermetic: $ip:$port accepted a connection" >&2; exit 1; fi
done
echo "hermetic: the daemon (pid $pid) is reachable on loopback only"
