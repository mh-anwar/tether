"""Pipe stdin/stdout to a Unix socket (a tiny socat), so interop.py on the host can speak Tether's
JSON-lines API through `docker exec -i` without sharing the socket's file across user namespaces."""
import socket
import sys
import threading


def main():
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.connect(sys.argv[1])
    except OSError as e:
        print(f"relay: cannot connect to {sys.argv[1]}: {e}", file=sys.stderr, flush=True)
        sys.exit(3)

    def upstream():
        for line in sys.stdin.buffer:
            s.sendall(line)
        s.shutdown(socket.SHUT_WR)

    threading.Thread(target=upstream, daemon=True).start()
    out = sys.stdout.buffer
    while True:
        chunk = s.recv(65536)
        if not chunk:
            break
        out.write(chunk)
        out.flush()


if __name__ == "__main__":
    main()
