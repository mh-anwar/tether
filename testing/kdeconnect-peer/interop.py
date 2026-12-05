#!/usr/bin/env python3
"""Automated interop run: Tether against real upstream KDE Connect (kdeconnectd 26.08.2).

Both run in rootless Docker on a private bridge network, so discovery (UDP broadcast and mDNS), TLS,
pairing and payload connections all work in both directions, which the host-published peer of run.sh
can't do. Tether is the host-built binary mounted into the peer image; each container has its own
session bus with a stand-in notification server and MPRIS player (helpers/), so what each side shows
or plays can be checked.

    testing/kdeconnect-peer/interop.py                 # everything (about 5 minutes)
    testing/kdeconnect-peer/interop.py --list          # scenario names
    testing/kdeconnect-peer/interop.py --only ping,share_files
    testing/kdeconnect-peer/interop.py --quick         # skip the 30 s pairing timeouts and the network blip
    testing/kdeconnect-peer/interop.py --keep          # leave both containers running afterwards

Needs: `box heavy -- cargo build -p tether -p tether-app` first (or --tether-bin PATH), and the peer image
(built automatically when missing; --build forces a rebuild after editing the Dockerfile or helpers/).
Logs land in --logs (default /tmp/tether-interop/<time>): tether.log (RUST_LOG=debug), peer.log
(QT_LOGGING_RULES=kdeconnect.*=true), both containers' bus monitors and stand-in records, results.json.
They contain test strings only, but treat them as test data, not for commits.

Exit status: 0 if no scenario failed, 1 otherwise. Each scenario prints PASS, FAIL, SKIP or INFO
(INFO: observed and recorded, nothing to compare upstream against, e.g. no battery in a container).
Scenarios set up their own preconditions (pairing, connection), so any subset can run alone.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import queue
import re
import shlex
import shutil
import subprocess
import sys
import threading
import time
import traceback
import uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]

IMAGE = "tether-kdc-peer:latest"
NET = "tether-interop"
PEER = "tether-interop-peer"
TETHER = "tether-interop-tether"
PEER_VOLUME = "tether-interop-peer-config"
TETHER_NAME = "tether-interop"
LIB = "/usr/local/lib/tether-peer"
HELPER_LOG = "/tmp/interop"          # inside both containers
SOCK = "/tmp/runtime-peer/tether/tether.sock"
TETHER_DOWNLOADS = "/tmp/tether-downloads"
PEER_DOWNLOADS = "/home/peer/Downloads"  # QStandardPaths::DownloadLocation for the peer user
KDC = "org.kde.kdeconnect"

# kdeconnect-kde core/pairstate.h
PEER_NOT_PAIRED, PEER_REQUESTED, PEER_REQUESTED_BY_PEER, PEER_PAIRED = 0, 1, 2, 3
# kdeconnect-kde core/pairinghandler: a pairing request expires after 30 s (Tether: PAIR_TIMEOUT).
PAIR_TIMEOUT = 30

# Upstream plugin manifests (kdeconnect-kde plugins/*/kdeconnect_*.json, X-KdeConnect-SupportedPacketType /
# X-KdeConnect-OutgoingPacketType). A plugin is loaded for a device when its incoming types meet the device's
# outgoing ones or its outgoing types meet the device's incoming ones (core/device.cpp reloadPlugins), and it
# is enabled (sendnotifications and screensaver-inhibit are off by default).
UPSTREAM_PLUGINS = {
    "kdeconnect_battery": (["kdeconnect.battery"], ["kdeconnect.battery"]),
    "kdeconnect_clipboard": (["kdeconnect.clipboard", "kdeconnect.clipboard.connect", "kdeconnect.clipboard.file"],
                             ["kdeconnect.clipboard", "kdeconnect.clipboard.connect", "kdeconnect.clipboard.file"]),
    "kdeconnect_connectivity_report": (["kdeconnect.connectivity_report"], []),
    "kdeconnect_contacts": (["kdeconnect.contacts.response_uids_timestamps", "kdeconnect.contacts.response_vcards"],
                            ["kdeconnect.contacts.request_all_uids_timestamps", "kdeconnect.contacts.request_vcards_by_uid"]),
    "kdeconnect_findmyphone": ([], ["kdeconnect.findmyphone.request"]),
    "kdeconnect_findthisdevice": (["kdeconnect.findmyphone.request"], []),
    "kdeconnect_lockdevice": (["kdeconnect.lock.request", "kdeconnect.lock"], ["kdeconnect.lock.request", "kdeconnect.lock"]),
    "kdeconnect_mousepad": (["kdeconnect.mousepad.request"], ["kdeconnect.mousepad.keyboardstate"]),
    "kdeconnect_mpriscontrol": (["kdeconnect.mpris.request"], ["kdeconnect.mpris"]),
    "kdeconnect_mprisremote": (["kdeconnect.mpris"], ["kdeconnect.mpris.request"]),
    "kdeconnect_notifications": (["kdeconnect.notification"], ["kdeconnect.notification.request",
                                 "kdeconnect.notification.reply", "kdeconnect.notification.action"]),
    "kdeconnect_ping": (["kdeconnect.ping"], ["kdeconnect.ping"]),
    "kdeconnect_presenter": (["kdeconnect.presenter"], []),
    "kdeconnect_remotecommands": (["kdeconnect.runcommand"], ["kdeconnect.runcommand.request"]),
    "kdeconnect_remotecontrol": ([], ["kdeconnect.mousepad.request"]),
    "kdeconnect_remotekeyboard": (["kdeconnect.mousepad.echo", "kdeconnect.mousepad.keyboardstate"], ["kdeconnect.mousepad.request"]),
    "kdeconnect_remotesystemvolume": (["kdeconnect.systemvolume"], ["kdeconnect.systemvolume.request"]),
    "kdeconnect_runcommand": (["kdeconnect.runcommand.request"], ["kdeconnect.runcommand", "kdeconnect.runcommand.output"]),
    "kdeconnect_sendnotifications": (["kdeconnect.notification.request"], ["kdeconnect.notification"]),
    "kdeconnect_sftp": (["kdeconnect.sftp"], ["kdeconnect.sftp.request"]),
    "kdeconnect_share": (["kdeconnect.share.request"], ["kdeconnect.share.request", "kdeconnect.share.request.update"]),
    "kdeconnect_sms": (["kdeconnect.sms.messages", "kdeconnect.sms.attachment_file"],
                       ["kdeconnect.sms.request", "kdeconnect.sms.request_conversations",
                        "kdeconnect.sms.request_conversation", "kdeconnect.sms.request_attachment"]),
    "kdeconnect_systemvolume": (["kdeconnect.systemvolume.request"], ["kdeconnect.systemvolume"]),
    "kdeconnect_telephony": (["kdeconnect.telephony"], ["kdeconnect.telephony.request_mute"]),
}
OFF_BY_DEFAULT = {"kdeconnect_sendnotifications", "kdeconnect_screensaver_inhibit", "kdeconnect_shareinputdevices"}
# Plugins that need hardware or a desktop service the container lacks may legitimately be missing.
MAY_BE_ABSENT = {"kdeconnect_findthisdevice", "kdeconnect_mmtelephony", "kdeconnect_virtualmonitor",
                 "kdeconnect_presenter", "kdeconnect_mousepad", "kdeconnect_remotekeyboard",
                 "kdeconnect_lockdevice", "kdeconnect_systemvolume"}

# Log lines that point at a protocol mismatch (upstream core/device.cpp, core/backends/lan/*).
PEER_BAD = [
    ("discarding unsupported packet", "Tether sent a packet type the peer has no plugin for"),
    ("not paired, ignoring packet", "Tether sent a non-pairing packet while the peer saw it unpaired"),
    ("Device pairing error", "pairing error on the peer"),
    ("uses a different protocol version", "protocol version mismatch"),
    ("Tried to send an unsupported packet type", "peer wanted to send a type Tether doesn't list as incoming"),
    ("Discarding packet that's too large", "a Tether packet exceeded the peer's size limit"),
    ("Ignoring clipboard without timestamp", "clipboard.connect without timestamp"),
    # core/backends/pairinghandler.cpp packetReceived
    ("Ignoring pairing request without timestamp", "Tether's pair request lacked a timestamp"),
    ("Device clocks are out of sync", "pair timestamps more than 30 min apart"),
    ("Ignoring second pairing request", "Tether sent a second pair request while one was pending"),
    ("Directory traversal", "unsafe file name"),
    ("File transfer failed", "a file from Tether didn't arrive"),
]
TETHER_BAD = [r"\bERROR\b", r"\bWARN\b", r"panicked", r"malformed", r"invalid packet"]


def ts() -> str:
    return time.strftime("%H:%M:%S")


def log(msg: str) -> None:
    print(f"[{ts()}] {msg}", flush=True)


class Fail(Exception):
    pass


class Skip(Exception):
    pass


class Info(Exception):
    """Ends a scenario with INFO: observed, nothing to hold it against."""


def wait_until(fn, timeout: float, interval: float = 0.5, what: str = "condition"):
    """Polls fn until it returns something truthy; raises Fail with `what` after timeout."""
    end = time.monotonic() + timeout
    last_err = None
    while True:
        try:
            v = fn()
            if v:
                return v
        except Exception as e:  # noqa: BLE001 - a poll may race a restart; keep polling
            last_err = e
        if time.monotonic() >= end:
            raise Fail(f"timed out after {timeout:.0f}s waiting for {what}" + (f" (last error: {last_err})" if last_err else ""))
        time.sleep(interval)


# ---------------------------------------------------------------------------------------------- docker


class Docker:
    def __init__(self):
        os.environ.setdefault("DOCKER_HOST", f"unix:///run/user/{os.getuid()}/docker.sock")

    @staticmethod
    def run(*args, check=True, capture=True, input=None, timeout=120) -> subprocess.CompletedProcess:
        cp = subprocess.run(["docker", *args], capture_output=capture, text=True, input=input, timeout=timeout)
        if check and cp.returncode != 0:
            raise Fail(f"docker {' '.join(shlex.quote(a) for a in args[:6])}... failed: {(cp.stderr or cp.stdout).strip()[-400:]}")
        return cp

    def exec(self, container, *cmd, check=True, user=None, timeout=60) -> str:
        args = ["exec"] + (["-u", user] if user else []) + [container, *cmd]
        return self.run(*args, check=check, timeout=timeout).stdout

    def sh(self, container, script, check=True, timeout=60) -> str:
        return self.exec(container, "sh", "-c", script, check=check, timeout=timeout)

    def exists(self, kind, name) -> bool:
        return self.run(kind, "inspect", name, check=False).returncode == 0


D = Docker()


def gv(s: str) -> str:
    """A string as GVariant text for gdbus call arguments."""
    return "'" + s.replace("\\", "\\\\").replace("'", "\\'") + "'"


def gv_strings(out: str) -> list[str]:
    """Single-quoted strings in gdbus output, unescaped (gdbus escapes only quotes and backslashes in
    printable text; non-ASCII stays UTF-8)."""
    return [re.sub(r"\\(.)", r"\1", m) for m in re.findall(r"'((?:[^'\\]|\\.)*)'", out)]


# ------------------------------------------------------------------------------------------------ peer


class Peer:
    """kdeconnectd in its container, driven over its D-Bus API (the same one Plasma's applet uses)."""

    def gdbus(self, path, method, *args, dest=KDC, check=True, timeout=30) -> str:
        return D.exec(PEER, "gdbus", "call", "--session", "--dest", dest, "--object-path", path,
                      "--method", method, *args, check=check, timeout=timeout)

    def prop(self, path, iface, name, check=True) -> str:
        return self.gdbus(path, "org.freedesktop.DBus.Properties.Get", iface, name, check=check)

    def self_id(self) -> str:
        ids = gv_strings(self.gdbus("/modules/kdeconnect", f"{KDC}.daemon.selfId"))
        if not ids:
            raise Fail("peer selfId returned nothing")
        return ids[0]

    def devices(self, reachable=False, paired=False) -> list[str]:
        out = self.gdbus("/modules/kdeconnect", f"{KDC}.daemon.devices", str(reachable).lower(), str(paired).lower())
        return gv_strings(out)

    def dev(self, did) -> str:
        return f"/modules/kdeconnect/devices/{did}"

    def dev_call(self, did, method, *args, plugin=None, iface=None, check=True) -> str:
        path = self.dev(did) + (f"/{plugin}" if plugin else "")
        iface = iface or (f"{KDC}.device.{plugin}" if plugin else f"{KDC}.device")
        return self.gdbus(path, f"{iface}.{method}", *args, check=check)

    def pair_state(self, did) -> int:
        out = self.dev_call(did, "pairStateAsInt", check=False)
        m = re.search(r"\((\d+),\)", out)
        return int(m.group(1)) if m else -1

    def reachable(self, did) -> bool:
        return "true" in self.prop(self.dev(did), f"{KDC}.device", "isReachable", check=False)

    def verification_key(self, did) -> str:
        s = gv_strings(self.prop(self.dev(did), f"{KDC}.device", "verificationKey", check=False))
        return s[0] if s else ""

    def loaded_plugins(self, did) -> list[str]:
        return gv_strings(self.dev_call(did, "loadedPlugins", check=False))

    def encryption_info(self, did) -> str:
        s = gv_strings(self.dev_call(did, "encryptionInfo", check=False))
        return s[0] if s else ""

    def jsonl(self, name) -> list[dict]:
        return read_jsonl(D.exec(PEER, "cat", f"{HELPER_LOG}/{name}", check=False))

    def bus_log(self) -> str:
        return D.exec(PEER, "cat", f"{HELPER_LOG}/bus.log", check=False)

    def log(self) -> str:
        cp = D.run("logs", PEER, check=False)
        return (cp.stdout or "") + (cp.stderr or "")


def read_jsonl(text: str) -> list[dict]:
    out = []
    for line in text.splitlines():
        try:
            out.append(json.loads(line))
        except ValueError:
            pass
    return out


# ---------------------------------------------------------------------------------------------- tether


class ApiError(Exception):
    pass


class Tether:
    """Tether's JSON-lines API, reached through `docker exec -i ... sockrelay.py` (no socket sharing across
    user namespaces needed). Requests get {"id", "result"|"error"}; everything else is an event."""

    def __init__(self):
        self.proc = None
        self.lock = threading.Lock()
        self.replies: dict[int, queue.Queue] = {}
        self.events: list[dict] = []
        self.ev_cond = threading.Condition()
        self.next_id = 1

    def connect(self, timeout=40):
        self.close()

        def attempt():
            p = subprocess.Popen(["docker", "exec", "-i", TETHER, "python3", f"{LIB}/sockrelay.py", SOCK],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            self.proc = p
            threading.Thread(target=self._reader, args=(p,), daemon=True).start()
            try:
                self.call("identity", timeout=5)
                return True
            except Exception:
                self.close()
                return False

        wait_until(attempt, timeout, interval=1, what="Tether's API socket")

    def close(self):
        p, self.proc = self.proc, None
        if p:
            try:
                p.stdin.close()
            except OSError:
                pass
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()

    def _reader(self, p):
        for raw in p.stdout:
            try:
                msg = json.loads(raw)
            except ValueError:
                continue
            if isinstance(msg, dict) and "id" in msg and ("result" in msg or "error" in msg) and isinstance(msg["id"], int):
                q = self.replies.get(msg["id"])
                if q:
                    q.put(msg)
                continue
            with self.ev_cond:
                msg["_t"] = time.time()
                self.events.append(msg)
                self.ev_cond.notify_all()

    def call(self, method, timeout=20, **params):
        if not self.proc or self.proc.poll() is not None:
            raise ApiError("not connected to Tether's API")
        with self.lock:
            rid = self.next_id
            self.next_id += 1
            q = queue.Queue()
            self.replies[rid] = q
            line = json.dumps({"id": rid, "method": method, "params": params}) + "\n"
            try:
                self.proc.stdin.write(line.encode())
                self.proc.stdin.flush()
            except OSError as e:
                raise ApiError(f"API pipe closed: {e}")
        try:
            msg = q.get(timeout=timeout)
        except queue.Empty:
            raise ApiError(f"{method}: no reply in {timeout}s")
        finally:
            self.replies.pop(rid, None)
        if "error" in msg:
            raise ApiError(f"{method}: {msg['error']}")
        return msg["result"]

    def mark(self) -> int:
        with self.ev_cond:
            return len(self.events)

    def wait_event(self, pred, after: int, timeout: float, what: str) -> dict:
        end = time.monotonic() + timeout
        with self.ev_cond:
            i = after
            while True:
                while i < len(self.events):
                    e = self.events[i]
                    i += 1
                    try:
                        if pred(e):
                            return e
                    except (KeyError, TypeError, AttributeError):
                        pass
                left = end - time.monotonic()
                if left <= 0:
                    raise Fail(f"no Tether event within {timeout:.0f}s: {what}")
                self.ev_cond.wait(left)

    def updates(self, kind, after=0) -> list[dict]:
        with self.ev_cond:
            return [e["update"] for e in self.events[after:]
                    if e.get("event") == "update" and isinstance(e.get("update"), dict) and e["update"].get("kind") == kind]

    def device(self, did) -> dict | None:
        for d in self.call("devices"):
            if d.get("id") == did:
                return d
        return None

    def log(self) -> str:
        cp = D.run("logs", TETHER, check=False)
        return (cp.stdout or "") + (cp.stderr or "")

    def jsonl(self, name) -> list[dict]:
        return read_jsonl(D.exec(TETHER, "cat", f"{HELPER_LOG}/{name}", check=False))


def is_update(kind, device=None):
    def pred(e):
        return (e.get("event") == "update" and e["update"].get("kind") == kind
                and (device is None or e.get("device_id") == device))
    return pred


# --------------------------------------------------------------------------------------------- harness


class Run:
    def __init__(self, args):
        self.args = args
        self.peer = Peer()
        self.tether = Tether()
        self.logs = Path(args.logs)
        self.results: list[dict] = []
        self.peer_id = ""
        self.tether_id = ""
        self.nonce = uuid.uuid4().hex[:8]
        net = args.subnet.rsplit(".", 1)[0]
        self.peer_ip = f"{net}.10"
        self.tether_ip = f"{net}.20"

    # ---- environment

    def tether_config(self) -> str:
        return json.dumps({
            "device_name": TETHER_NAME,
            # No display in the container: the clipboard is checked through API events instead.
            "clipboard_sync": False,
            "send_notifications": True,
            "mirror_notifications": True,
            "allow_commands": True,
            "allow_ring": True,
            "commands": [{"id": "interop_touch", "name": "Interop touch",
                          "command": f"touch {HELPER_LOG}/ran-interop_touch"}],
            "downloads_dir": TETHER_DOWNLOADS,
            "auto_update": False,
            # Nothing listens there: keeps the update check offline.
            "update_url": "http://127.0.0.1:9/latest",
        })

    def setup(self):
        self.logs.mkdir(parents=True, exist_ok=True)
        if shutil.which("docker") is None:
            raise Fail("docker not found")
        binary = Path(self.args.tether_bin)
        if not binary.is_file():
            raise Fail(f"Tether binary not found at {binary}; build it: box heavy -- cargo build -p tether -p tether-app")
        # Copy it: the shared target/ may be rebuilt by another checkout mid-run (docs/gotchas.md).
        self.bin = self.logs / "tether"
        shutil.copy2(binary, self.bin)
        if self.args.build or not D.exists("image", IMAGE):
            log(f"building {IMAGE} (a few minutes the first time)")
            cmd = ["docker", "build", "-t", IMAGE, str(HERE)]
            if shutil.which("box"):
                cmd = ["box", "heavy", "--"] + cmd
            with open(self.logs / "image-build.log", "w") as f:
                if subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT).returncode != 0:
                    raise Fail(f"image build failed, see {self.logs / 'image-build.log'}")
        # Helpers are baked into the image; an old image without them can't run this.
        if D.run("run", "--rm", "--entrypoint", "test", IMAGE, "-x", f"{LIB}/tether-entry.sh", check=False).returncode != 0:
            raise Fail(f"{IMAGE} predates helpers/; rerun with --build")
        self.teardown(quiet=True)
        if not self.args.keep_identity:
            D.run("volume", "rm", "-f", PEER_VOLUME, check=False)
        if not D.exists("network", NET):
            D.run("network", "create", "--subnet", self.args.subnet, NET)
        self.start_peer()
        self.start_tether()

    def start_peer(self):
        D.run("run", "-d", "--name", PEER, "--hostname", "tether-interop-peer", "--network", NET, "--ip", self.peer_ip,
              "-e", "PEER_HELPERS=1", "-e", f"HELPER_LOG_DIR={HELPER_LOG}",
              "-e", "QT_LOGGING_RULES=kdeconnect.*=true",
              "-v", f"{PEER_VOLUME}:/home/peer/.config/kdeconnect", "--memory", "512m", IMAGE)
        self.peer_id = wait_until(lambda: self.peer.self_id(), 40, 1, "kdeconnectd on D-Bus")
        log(f"peer up: {self.peer_id} at {self.peer_ip}")

    def start_tether(self):
        D.run("run", "-d", "--name", TETHER, "--hostname", TETHER_NAME, "--network", NET, "--ip", self.tether_ip,
              "-v", f"{self.bin}:/usr/local/bin/tether:ro",
              "-e", "RUST_LOG=debug", "-e", f"HELPER_LOG_DIR={HELPER_LOG}",
              "-e", f"TETHER_CONFIG_JSON={self.tether_config()}",
              "--memory", "512m", "--entrypoint", f"{LIB}/tether-entry.sh", IMAGE)
        self.tether.connect()
        ident = self.tether.call("identity")
        self.tether_id = ident.get("deviceId") or ident.get("device_id") or ""
        log(f"tether up: {self.tether_id} at {self.tether_ip} (version {ident.get('version')})")

    def teardown(self, quiet=False):
        self.tether.close()
        for c in (TETHER, PEER):
            D.run("rm", "-f", c, check=False)
        if not quiet and not self.args.keep_identity:
            D.run("volume", "rm", "-f", PEER_VOLUME, check=False)

    def collect(self):
        """Saves both sides' logs and records, then greps them for known protocol trouble."""
        files = {
            "tether.log": self.tether.log(),
            "peer.log": self.peer.log(),
            "peer-bus.log": self.peer.bus_log(),
            "tether-bus.log": D.exec(TETHER, "cat", f"{HELPER_LOG}/bus.log", check=False),
            "peer-notifications.jsonl": D.exec(PEER, "cat", f"{HELPER_LOG}/notifications.jsonl", check=False),
            "tether-notifications.jsonl": D.exec(TETHER, "cat", f"{HELPER_LOG}/notifications.jsonl", check=False),
            "peer-mpris.jsonl": D.exec(PEER, "cat", f"{HELPER_LOG}/mpris.jsonl", check=False),
            "tether-mpris.jsonl": D.exec(TETHER, "cat", f"{HELPER_LOG}/mpris.jsonl", check=False),
            "tether-events.jsonl": "\n".join(json.dumps(e) for e in self.tether.events),
        }
        for name, text in files.items():
            (self.logs / name).write_text(text or "")
        findings = []
        peer_log = files["peer.log"]
        for pat, why in PEER_BAD:
            lines = [l for l in peer_log.splitlines() if pat in l]
            if lines:
                findings.append({"side": "peer", "pattern": pat, "why": why, "count": len(lines), "first": lines[0][:300]})
        tlog = files["tether.log"]
        for pat in TETHER_BAD:
            lines = [l for l in tlog.splitlines() if re.search(pat, l)]
            if lines:
                findings.append({"side": "tether", "pattern": pat, "count": len(lines), "first": lines[0][:300],
                                 "distinct": sorted({re.sub(r"^\S+\s+", "", l)[:160] for l in lines})[:15]})
        # House rule: message contents stay below info level. Every test string carries the nonce.
        leaks = [l for l in tlog.splitlines() if self.nonce in l and re.search(r"\b(INFO|WARN|ERROR)\b", l)]
        if leaks:
            findings.append({"side": "tether", "pattern": "content above debug", "count": len(leaks), "first": leaks[0][:300]})
        (self.logs / "findings.json").write_text(json.dumps(findings, indent=2))
        return findings

    # ---- shared steps

    def ensure_connected(self, timeout=45):
        """Both sides see each other over a live link (discovery may need a refresh on a fresh start)."""
        def both():
            d = self.tether.device(self.peer_id)
            return d and d.get("connected") and self.peer.reachable(self.tether_id)
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if both():
                return
            try:
                self.tether.call("refresh")
            except ApiError:
                pass
            time.sleep(2)
        d = self.tether.device(self.peer_id)
        raise Fail(f"not connected after {timeout}s (Tether sees {d and {k: d.get(k) for k in ('connected', 'pair', 'address')}}, "
                   f"peer reachable={self.peer.reachable(self.tether_id)})")

    def tether_pair(self) -> str:
        d = self.tether.device(self.peer_id)
        return d.get("pair", "") if d else ""

    def ensure_unpaired(self):
        self.ensure_connected()
        if self.tether_pair() != "unpaired":
            try:
                self.tether.call("unpair", device=self.peer_id)
            except ApiError:
                pass
        if self.peer.pair_state(self.tether_id) != PEER_NOT_PAIRED:
            self.peer.dev_call(self.tether_id, "unpair", check=False)
        wait_until(lambda: self.tether_pair() == "unpaired" and self.peer.pair_state(self.tether_id) == PEER_NOT_PAIRED,
                   10, what="both sides unpaired")
        self.ensure_connected()

    def ensure_paired(self):
        self.ensure_connected()
        if self.tether_pair() == "paired" and self.peer.pair_state(self.tether_id) == PEER_PAIRED:
            return
        self.ensure_unpaired()
        self.tether.call("pair", device=self.peer_id)
        wait_until(lambda: self.peer.pair_state(self.tether_id) == PEER_REQUESTED_BY_PEER, 10,
                   what="the peer to see Tether's pairing request")
        self.peer.dev_call(self.tether_id, "acceptPairing")
        wait_until(lambda: self.tether_pair() == "paired" and self.peer.pair_state(self.tether_id) == PEER_PAIRED,
                   10, what="both sides paired")
        # Plugins load after pairing; the peer's first packets (plugin connected()) follow.
        time.sleep(2)

    def ping_roundtrip(self, label):
        """Proves the link works both ways after a reconnect."""
        after = self.tether.mark()
        msg = f"{label} {self.nonce}"
        self.peer.dev_call(self.tether_id, "sendPing", gv(msg), plugin="ping")
        self.tether.wait_event(lambda e: is_update("ping", self.peer_id)(e) and e["update"].get("message") == msg,
                               after, 10, f"ping '{msg}' from the peer")
        n = len(self.peer.jsonl("notifications.jsonl"))
        self.tether.call("ping", device=self.peer_id)
        wait_until(lambda: len(self.peer.jsonl("notifications.jsonl")) > n, 10, what="the peer to show Tether's ping")


# ------------------------------------------------------------------------------------------- scenarios

SCENARIOS: list[tuple[str, str, bool]] = []  # (name, description, slow)


def scenario(desc, slow=False):
    def deco(fn):
        SCENARIOS.append((fn.__name__, desc, slow))
        return fn
    return deco


@scenario("Both sides find each other on the LAN (UDP broadcast and mDNS), identities match")
def discovery(r: Run):
    r.ensure_connected(timeout=60)
    d = r.tether.device(r.peer_id)
    names = r.peer.gdbus("/modules/kdeconnect", f"{KDC}.daemon.deviceNames", "false", "false")
    problems = []
    if TETHER_NAME not in names:
        problems.append(f"peer lists Tether under another name: {names.strip()[:200]}")
    if d.get("name") != "tether-interop-peer":
        problems.append(f"Tether shows the peer as {d.get('name')!r}, expected 'tether-interop-peer'")
    if d.get("kind") not in ("desktop", "laptop"):
        problems.append(f"Tether shows the peer's type as {d.get('kind')!r}")
    if not (d.get("address") or "").startswith(r.peer_ip):
        problems.append(f"Tether's address for the peer is {d.get('address')!r}, expected {r.peer_ip}")
    if problems:
        raise Fail("; ".join(problems))


@scenario("`tether connect <peer ip>` reaches the peer (manual address path) and the link survives")
def manual_connect(r: Run):
    r.ensure_connected()
    r.tether.call("connect", address=r.peer_ip)
    time.sleep(3)
    r.ensure_connected(timeout=20)
    # A second link for an already-connected device must not drop the first for good.
    time.sleep(5)
    d = r.tether.device(r.peer_id)
    if not d.get("connected"):
        raise Fail("link dropped after the manual connect")


@scenario("Peer rejects Tether's pairing request; both end unpaired")
def pair_rejected_by_peer(r: Run):
    r.ensure_unpaired()
    r.tether.call("pair", device=r.peer_id)
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_REQUESTED_BY_PEER, 10, what="peer to see the request")
    if r.tether_pair() != "requested_by_us":
        raise Fail(f"Tether's state while waiting is {r.tether_pair()!r}, expected requested_by_us")
    r.peer.dev_call(r.tether_id, "cancelPairing")
    wait_until(lambda: r.tether_pair() == "unpaired", 10, what="Tether to drop the request after the peer's reject")
    if r.peer.pair_state(r.tether_id) != PEER_NOT_PAIRED:
        raise Fail(f"peer state {r.peer.pair_state(r.tether_id)} after its own reject")


@scenario("Tether rejects the peer's pairing request; both end unpaired")
def pair_rejected_by_tether(r: Run):
    r.ensure_unpaired()
    after = r.tether.mark()
    r.peer.dev_call(r.tether_id, "requestPairing")
    r.tether.wait_event(lambda e: e.get("event") == "device" and e.get("id") == r.peer_id
                        and e.get("pair") == "requested_by_peer", after, 10, "pair request from the peer")
    if r.peer.pair_state(r.tether_id) != PEER_REQUESTED:
        raise Fail(f"peer state {r.peer.pair_state(r.tether_id)}, expected Requested")
    r.tether.call("reject", device=r.peer_id)
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_NOT_PAIRED, 10, what="peer to see Tether's reject")
    if r.tether_pair() != "unpaired":
        raise Fail(f"Tether state {r.tether_pair()!r} after rejecting")


@scenario("Tether's pairing request expires after 30 s on both sides when nobody answers", slow=True)
def pair_timeout_tether_request(r: Run):
    r.ensure_unpaired()
    r.tether.call("pair", device=r.peer_id)
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_REQUESTED_BY_PEER, 10, what="peer to see the request")
    t0 = time.monotonic()
    wait_until(lambda: r.tether_pair() == "unpaired", PAIR_TIMEOUT + 15, 1, "Tether's request to expire")
    t_tether = time.monotonic() - t0
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_NOT_PAIRED, 15, 1, "peer's side to expire")
    t_peer = time.monotonic() - t0
    if t_tether < PAIR_TIMEOUT - 3:
        raise Fail(f"Tether gave up after {t_tether:.0f}s, before the 30 s timeout")
    # Accepting after expiry must not pair (stale request).
    r.peer.dev_call(r.tether_id, "acceptPairing", check=False)
    time.sleep(3)
    if r.tether_pair() == "paired":
        raise Fail("a late accept after the timeout paired the devices")
    raise Info(f"expired after {t_tether:.0f}s on Tether, {t_peer:.0f}s on the peer; late accept ignored")


@scenario("The peer's pairing request expires after 30 s on both sides when Tether doesn't answer", slow=True)
def pair_timeout_peer_request(r: Run):
    r.ensure_unpaired()
    after = r.tether.mark()
    r.peer.dev_call(r.tether_id, "requestPairing")
    r.tether.wait_event(lambda e: e.get("event") == "device" and e.get("id") == r.peer_id
                        and e.get("pair") == "requested_by_peer", after, 10, "pair request from the peer")
    t0 = time.monotonic()
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_NOT_PAIRED, PAIR_TIMEOUT + 15, 1, "peer's request to expire")
    wait_until(lambda: r.tether_pair() == "unpaired", 15, 1, "Tether to forget the expired request")
    t = time.monotonic() - t0
    # Accepting a request the peer already gave up on must fail cleanly, not pair one side only.
    try:
        r.tether.call("accept", device=r.peer_id)
    except ApiError:
        pass
    time.sleep(3)
    tp, pp = r.tether_pair(), r.peer.pair_state(r.tether_id)
    if (tp == "paired") != (pp == PEER_PAIRED):
        raise Fail(f"half-paired after a late accept: Tether {tp!r}, peer {pp}")
    raise Info(f"expired after {t:.0f}s; late accept left Tether {tp!r}, peer {pp}")


@scenario("Tether asks, the peer accepts: paired, same verification key, expected plugins loaded")
def pair_from_tether(r: Run):
    r.ensure_unpaired()
    r.tether.call("pair", device=r.peer_id)
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_REQUESTED_BY_PEER, 10, what="peer to see the request")
    vk_t = (r.tether.device(r.peer_id) or {}).get("verification_key") or ""
    vk_p = r.peer.verification_key(r.tether_id)
    r.peer.dev_call(r.tether_id, "acceptPairing")
    wait_until(lambda: r.tether_pair() == "paired" and r.peer.pair_state(r.tether_id) == PEER_PAIRED, 10, what="both paired")
    if not vk_t or vk_t.replace(" ", "").upper() != vk_p.replace(" ", "").upper():
        raise Fail(f"verification keys differ: Tether {vk_t!r}, peer {vk_p!r}")
    check_plugins(r)


@scenario("Peer unpairs: Tether notices and stops treating it as paired")
def unpair_from_peer(r: Run):
    r.ensure_paired()
    r.peer.dev_call(r.tether_id, "unpair")
    wait_until(lambda: r.tether_pair() == "unpaired", 10, what="Tether to see the unpair")
    # Tether must not keep sending plugin packets to a peer that dropped it (peer would log
    # "not paired, ignoring packet" and unpair again).
    before = r.peer.log().count("not paired, ignoring packet")
    try:
        r.tether.call("ping", device=r.peer_id)
        raise Fail("Tether let a ping through to an unpaired device")
    except ApiError:
        pass
    time.sleep(3)
    if r.peer.log().count("not paired, ignoring packet") > before:
        raise Fail("Tether sent plugin packets after the peer unpaired")


@scenario("Peer asks, Tether accepts: paired, same verification key")
def pair_from_peer(r: Run):
    r.ensure_unpaired()
    after = r.tether.mark()
    r.peer.dev_call(r.tether_id, "requestPairing")
    r.tether.wait_event(lambda e: e.get("event") == "device" and e.get("id") == r.peer_id
                        and e.get("pair") == "requested_by_peer", after, 10, "pair request from the peer")
    vk_t = (r.tether.device(r.peer_id) or {}).get("verification_key") or ""
    vk_p = r.peer.verification_key(r.tether_id)
    r.tether.call("accept", device=r.peer_id)
    wait_until(lambda: r.tether_pair() == "paired" and r.peer.pair_state(r.tether_id) == PEER_PAIRED, 10, what="both paired")
    if not vk_t or vk_t.replace(" ", "").upper() != vk_p.replace(" ", "").upper():
        raise Fail(f"verification keys differ: Tether {vk_t!r}, peer {vk_p!r}")


@scenario("Tether unpairs: the peer notices")
def unpair_from_tether(r: Run):
    r.ensure_paired()
    r.tether.call("unpair", device=r.peer_id)
    wait_until(lambda: r.peer.pair_state(r.tether_id) == PEER_NOT_PAIRED, 10, what="peer to see Tether's unpair")
    if r.tether_pair() != "unpaired":
        raise Fail(f"Tether state {r.tether_pair()!r} after its own unpair")


@scenario("Pair again after an unpair; certificates are the same ones as before")
def repair(r: Run):
    r.ensure_paired()
    info1 = r.peer.encryption_info(r.tether_id)
    r.ensure_unpaired()
    r.ensure_paired()
    info2 = r.peer.encryption_info(r.tether_id)
    if info1 and info2 and info1 != info2:
        raise Fail("the peer sees different certificates after re-pairing")
    r.ping_roundtrip("repair")


def check_plugins(r: Run):
    """The peer loads exactly the plugins upstream's rule says Tether's capabilities ask for."""
    ident = r.tether.call("identity")
    t_in = set(ident.get("incomingCapabilities") or ident.get("incoming_capabilities") or [])
    t_out = set(ident.get("outgoingCapabilities") or ident.get("outgoing_capabilities") or [])
    loaded = set(r.peer.loaded_plugins(r.tether_id))
    expected = {name for name, (p_in, p_out) in UPSTREAM_PLUGINS.items()
                if (set(p_in) & t_out or set(p_out) & t_in) and name not in OFF_BY_DEFAULT}
    missing = expected - loaded - MAY_BE_ABSENT
    (r.logs / "peer-plugins.json").write_text(json.dumps(
        {"loaded": sorted(loaded), "expected": sorted(expected), "tether_in": sorted(t_in), "tether_out": sorted(t_out)}, indent=2))
    if missing:
        raise Fail(f"peer did not load {sorted(missing)} for Tether (loaded: {sorted(loaded)})")
    unknown_out = t_out - {t for p in UPSTREAM_PLUGINS.values() for t in p[0]} - {"kdeconnect.pair", "kdeconnect.identity"}
    if unknown_out:
        log(f"  note: Tether sends types no upstream desktop plugin takes: {sorted(unknown_out)}")


@scenario("Ping both ways, with and without a message")
def ping(r: Run):
    r.ensure_paired()
    after = r.tether.mark()
    r.peer.dev_call(r.tether_id, "sendPing", plugin="ping")
    r.tether.wait_event(is_update("ping", r.peer_id), after, 10, "plain ping from the peer")
    r.ping_roundtrip("ping")
    shown = [n for n in r.peer.jsonl("notifications.jsonl") if n.get("call") == "Notify"]
    if not any(TETHER_NAME in n.get("summary", "") for n in shown):
        raise Fail(f"the peer's ping notification doesn't name Tether: {shown[-1:]}")


@scenario("Share text and a URL both ways")
def share_text_url(r: Run):
    r.ensure_paired()
    text = f"interop text {r.nonce} grüße"
    url = f"https://example.com/interop/{r.nonce}?q=1&r=2"
    after = r.tether.mark()
    r.peer.dev_call(r.tether_id, "shareText", gv(text), plugin="share")
    r.tether.wait_event(lambda e: is_update("shared_text", r.peer_id)(e) and e["update"]["text"] == text, after, 10, "shared text")
    r.peer.dev_call(r.tether_id, "shareUrl", gv(url), plugin="share")
    r.tether.wait_event(lambda e: is_update("shared_url", r.peer_id)(e) and e["update"]["url"] == url, after, 10, "shared URL")
    r.tether.call("share_text", device=r.peer_id, text=text)
    wait_until(lambda: any(text in n.get("body", "") for n in r.peer.jsonl("notifications.jsonl")), 10,
               what="the peer's 'shared text' notification")
    r.tether.call("share_url", device=r.peer_id, url=url)
    # shareplugin.cpp: a URL emits shareReceived(url) (and tries to open it, which fails headless).
    wait_until(lambda: "shareReceived" in r.peer.bus_log() and r.nonce in r.peer.bus_log(), 10,
               what="the peer's shareReceived signal for the URL")


def make_files(container, base, nonce) -> dict[str, str]:
    """Empty, small with a non-ASCII name, and 5 MiB random. Returns name -> sha256."""
    names = ["empty.txt", f"Grüße – {nonce}.txt", f"random-{nonce}.bin"]
    D.sh(container, f"mkdir -p {base} && : > {shlex.quote(base + '/' + names[0])} && "
                    f"printf 'hello from interop {nonce}\\n' > {shlex.quote(base + '/' + names[1])} && "
                    f"head -c 5242880 /dev/urandom > {shlex.quote(base + '/' + names[2])}")
    return {n: sha256_in(container, f"{base}/{n}") for n in names}


def sha256_in(container, path) -> str:
    out = D.exec(container, "sha256sum", path, check=False).split()
    return out[0] if out else ""


@scenario("Send files (empty, non-ASCII name, 5 MiB) both ways; contents arrive intact")
def share_files(r: Run):
    r.ensure_paired()
    # Peer -> Tether: one shareUrls call with all three, as Dolphin's "Send to device" does.
    src = f"/tmp/out-{r.nonce}"
    sums = make_files(PEER, src, r.nonce)
    after = r.tether.mark()
    urls = "[" + ", ".join(gv("file://" + src + "/" + n) for n in sums) + "]"
    r.peer.dev_call(r.tether_id, "shareUrls", urls, plugin="share")
    got = {}

    def arrived():
        for u in r.tether.updates("file_received", after):
            got[Path(u["path"]).name] = u["path"]
        return len(got) >= len(sums)
    try:
        wait_until(arrived, 60, 1, "three files at Tether")
    except Fail:
        fails = r.tether.updates("transfer_failed", after)
        raise Fail(f"Tether got {sorted(got)} of {sorted(sums)}; transfer failures: {fails}")
    bad = []
    for name, want in sums.items():
        path = got.get(name) or next((p for n, p in got.items() if n.startswith(Path(name).stem)), None)
        if not path:
            bad.append(f"{name}: saved under another name ({sorted(got)})")
        elif sha256_in(TETHER, path) != want:
            bad.append(f"{name}: contents differ")
    # Tether -> peer.
    src_t = f"/tmp/out-{r.nonce}-t"
    sums_t = make_files(TETHER, src_t, r.nonce + "t")
    r.tether.call("share_files", device=r.peer_id, paths=[f"{src_t}/{n}" for n in sums_t], timeout=60)

    def landed():
        return all(sha256_in(PEER, f"{PEER_DOWNLOADS}/{n}") == s for n, s in sums_t.items())
    try:
        wait_until(landed, 60, 1, "three files in the peer's Downloads")
    except Fail:
        listing = D.exec(PEER, "ls", "-la", PEER_DOWNLOADS, check=False)
        bad.append(f"peer Downloads after 60 s:\n{listing}")
    if bad:
        raise Fail("; ".join(bad))


@scenario("Clipboard: Tether's text reaches the peer's clipboard, the peer sends it back")
def clipboard(r: Run):
    r.ensure_paired()
    text = f"clip {r.nonce} ünïcode"
    after = r.tether.mark()
    r.tether.call("clipboard", device=r.peer_id, content=text)
    time.sleep(1)
    # The peer has no way to set its clipboard from outside; sendClipboard() sends what it now holds, which
    # is what Tether just set (clipboardplugin.cpp receivePacket -> ClipboardListener::setText).
    r.peer.dev_call(r.tether_id, "sendClipboard", plugin="clipboard")
    r.tether.wait_event(lambda e: is_update("clipboard", r.peer_id)(e) and e["update"]["content"] == text,
                        after, 10, "the clipboard text back from the peer")


@scenario("Clipboard on reconnect: what the peer sends in kdeconnect.clipboard.connect (recorded)")
def clipboard_connect(r: Run):
    r.ensure_paired()
    text = f"clip-connect {r.nonce}"
    r.tether.call("clipboard", device=r.peer_id, content=text)
    time.sleep(1)
    restart_tether(r)
    after_restart = r.tether.events[:]  # events since reconnect (relay is fresh)
    got = [e["update"]["content"] for e in after_restart if is_update("clipboard", r.peer_id)(e)]
    raise Info(f"after a reconnect Tether reported clipboard {got!r} from the peer's clipboard.connect; upstream "
               "applies it only when its timestamp is newer than the local clipboard (clipboardplugin.cpp receivePacket)")


@scenario("Find my phone: Tether rings the peer, the peer rings Tether")
def findmyphone(r: Run):
    r.ensure_paired()
    after = r.tether.mark()
    r.peer.dev_call(r.tether_id, "ring", plugin="findmyphone")
    r.tether.wait_event(lambda e: is_update("computer", r.peer_id)(e)
                        and e["update"]["packet"].get("type") == "kdeconnect.findmyphone.request",
                        after, 10, "findmyphone.request from the peer")
    before = r.peer.log().count("findmyphone")
    r.tether.call("ring", device=r.peer_id)
    time.sleep(3)
    if "kdeconnect_findthisdevice" not in r.peer.loaded_plugins(r.tether_id):
        raise Info("peer has no findthisdevice plugin loaded (no Qt Multimedia in the image?); Tether->peer ring unverifiable")
    if "discarding unsupported packet \"kdeconnect.findmyphone.request\"" in r.peer.log():
        raise Fail("the peer discarded Tether's findmyphone.request")
    raise Info(f"peer received the ring (findthisdevice log lines: {r.peer.log().count('findmyphone') - before}); "
               "no sound card in the container")


@scenario("Battery: whatever each side reports reaches the other (containers usually have none)")
def battery(r: Run):
    r.ensure_paired()
    data = r.tether.call("device_data", device=r.peer_id)
    has = r.peer.prop(r.peer.dev(r.tether_id) + "/battery", f"{KDC}.device.battery", "hasBattery", check=False)
    charge = r.peer.prop(r.peer.dev(r.tether_id) + "/battery", f"{KDC}.device.battery", "charge", check=False)
    raise Info(f"Tether has peer battery {data.get('battery')!r}; peer has Tether battery hasBattery={has.strip()} charge={charge.strip()}")


@scenario("Run command: the peer lists Tether's commands and runs one")
def runcommand(r: Run):
    r.ensure_paired()
    path = r.peer.dev(r.tether_id) + "/remotecommands"
    # `commands` is a QByteArray (remotecommandsplugin.h), which gdbus prints as `[byte 0x7b, ...]`.
    def commands() -> str:
        raw = r.peer.prop(path, f"{KDC}.device.remotecommands", "commands", check=False)
        return bytes(int(b, 16) for b in re.findall(r"0x([0-9a-f]{2})", raw)).decode("utf-8", "replace") or raw
    out = wait_until(lambda: (lambda o: "interop_touch" in o and o)(commands()), 10, what="the command list at the peer")
    if "Interop touch" not in out and "Interop" not in out:
        log(f"  note: command list as the peer sees it: {out.strip()[:200]}")
    D.exec(TETHER, "rm", "-f", f"{HELPER_LOG}/ran-interop_touch", check=False)
    r.peer.dev_call(r.tether_id, "triggerCommand", gv("interop_touch"), plugin="remotecommands")
    wait_until(lambda: D.run("exec", TETHER, "test", "-e", f"{HELPER_LOG}/ran-interop_touch", check=False).returncode == 0,
               10, what="the command to run on Tether's side")
    # An unknown key must do nothing (and not crash).
    r.peer.dev_call(r.tether_id, "triggerCommand", gv("no-such-command"), plugin="remotecommands")
    time.sleep(1)
    r.tether.call("identity")


@scenario("Media: Tether controls the peer's player, the peer controls Tether's desktop player")
def mpris(r: Run):
    r.ensure_paired()
    # Peer's player -> Tether (mpriscontrol on the peer).
    def player():
        media = r.tether.call("device_data", device=r.peer_id).get("media") or {}
        return next((k for k, p in media.items() if "Interop" in k or p.get("title") == "Interop Song"), None)
    name = wait_until(player, 15, 1, "the peer's Interop Player in Tether's media list")
    p = r.tether.call("device_data", device=r.peer_id)["media"][name]
    if p.get("title") != "Interop Song" or "Interop Artist" not in (p.get("artist") or ""):
        raise Fail(f"metadata didn't come through: {p}")
    n = len(r.peer.jsonl("mpris.jsonl"))
    r.tether.call("media_action", device=r.peer_id, player=name, action="PlayPause")
    wait_until(lambda: any(c.get("call") in ("PlayPause", "Play") for c in r.peer.jsonl("mpris.jsonl")[n:]), 10,
               what="PlayPause at the peer's player")
    r.tether.call("media_volume", device=r.peer_id, player=name, volume=30)
    wait_until(lambda: any(c.get("call") == "Set" for c in r.peer.jsonl("mpris.jsonl")[n:]), 10, what="volume at the peer's player")
    # Tether's desktop player -> peer (mprisremote on the peer).
    path = r.peer.dev(r.tether_id) + "/mprisremote"
    iface = f"{KDC}.device.mprisremote"

    def remote_list():
        r.peer.gdbus(path, f"{iface}.requestPlayerList", check=False)
        return [s for s in gv_strings(r.peer.prop(path, iface, "playerList", check=False)) if "Interop" in s]
    players = wait_until(remote_list, 15, 1, "Tether's desktop player at the peer")
    r.peer.gdbus(path, "org.freedesktop.DBus.Properties.Set", iface, "player", f"<{gv(players[0])}>")
    n = len(r.tether.jsonl("mpris.jsonl"))
    r.peer.gdbus(path, f"{iface}.sendAction", gv("PlayPause"))
    wait_until(lambda: any(c.get("call") in ("PlayPause", "Play") for c in r.tether.jsonl("mpris.jsonl")[n:]), 10,
               what="PlayPause at Tether's desktop player")


@scenario("Notifications: the peer's desktop notifications reach Tether and vice versa, no echo")
def notifications(r: Run):
    r.ensure_paired()
    # sendnotifications is off by default upstream (kdeconnect_sendnotifications.json EnabledByDefault false).
    r.peer.dev_call(r.tether_id, "setPluginEnabled", gv("kdeconnect_sendnotifications"), "true")
    wait_until(lambda: "kdeconnect_sendnotifications" in r.peer.loaded_plugins(r.tether_id), 10, what="sendnotifications loaded")
    title = f"Peer note {r.nonce}"
    after = r.tether.mark()
    D.exec(PEER, "gdbus", "call", "--session", "--dest", "org.freedesktop.Notifications",
           "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify",
           gv("interop-app"), "0", gv(""), gv(title), gv("body text"), "@as []", "@a{sv} {}", "5000")
    e = r.tether.wait_event(lambda e: is_update("notification", r.peer_id)(e) and title in json.dumps(e["update"]),
                            after, 10, "the peer's notification at Tether")
    (r.logs / "notification-from-peer.json").write_text(json.dumps(e, indent=2))
    # Tether -> peer (send_notifications on): a desktop notification on Tether's bus.
    title2 = f"Tether note {r.nonce}"
    D.exec(TETHER, "gdbus", "call", "--session", "--dest", "org.freedesktop.Notifications",
           "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify",
           gv("interop-desktop-app"), "0", gv(""), gv(title2), gv("from tether"), "@as []", "@a{sv} {}", "5000")
    wait_until(lambda: any(title2 in n.get("summary", "") + n.get("body", "") for n in r.peer.jsonl("notifications.jsonl")),
               10, what="Tether's desktop notification shown on the peer")
    active = r.peer.dev_call(r.tether_id, "activeNotifications", plugin="notifications", check=False)
    time.sleep(3)
    # No echo: the peer's note must not come back to the peer, Tether's must not come back to Tether.
    # The peer's stand-in server logs every Notify on its bus, the original included: only a second copy is an echo.
    echoes = [n for n in r.peer.jsonl("notifications.jsonl") if title in n.get("summary", "") + n.get("body", "")][1:]
    if echoes:
        raise Fail(f"the peer's own notification came back to it through Tether: {echoes[0]}")
    back = [u for u in r.tether.updates("notification", after) if title2 in json.dumps(u)]
    if back:
        raise Fail("Tether's own desktop notification came back to Tether from the peer")
    log(f"  peer activeNotifications for Tether: {active.strip()[:120]}")


@scenario("Phone files (sftp): the desktop peer doesn't serve files; Tether must answer with an error, not hang")
def sftp(r: Run):
    r.ensure_paired()
    t0 = time.monotonic()
    try:
        r.tether.call("files_list", device=r.peer_id, timeout=40)
    except ApiError as e:
        took = time.monotonic() - t0
        if "no reply in" in str(e):
            raise Fail("files_list hung for 40 s against a peer without sftp")
        raise Info(f"clean error after {took:.1f}s: {e}")
    raise Fail("files_list succeeded against a peer that has no sftp server")


def restart_tether(r: Run):
    r.tether.close()
    D.run("restart", TETHER, timeout=60)
    r.tether.events.clear()
    r.tether.connect()
    wait_until(lambda: (lambda d: d and d.get("connected") and d.get("pair") == "paired")(r.tether.device(r.peer_id)),
               45, 1, "Tether to reconnect to the paired peer after its restart")


@scenario("Reconnect after the peer's container restarts (no user action)")
def reconnect_peer_restart(r: Run):
    r.ensure_paired()
    after = r.tether.mark()
    D.run("restart", PEER, timeout=60)
    r.tether.wait_event(lambda e: e.get("event") == "device" and e.get("id") == r.peer_id and not e.get("connected"),
                        after, 30, "Tether to notice the peer went away")
    t0 = time.monotonic()
    wait_until(lambda: r.peer.self_id(), 40, 1, "kdeconnectd back")
    wait_until(lambda: (lambda d: d and d.get("connected"))(r.tether.device(r.peer_id)) and r.peer.reachable(r.tether_id),
               45, 1, "the link back after the peer restarted")
    took = time.monotonic() - t0
    if r.tether_pair() != "paired" or r.peer.pair_state(r.tether_id) != PEER_PAIRED:
        raise Fail(f"pairing lost: Tether {r.tether_pair()!r}, peer {r.peer.pair_state(r.tether_id)}")
    r.ping_roundtrip("after peer restart")
    raise Info(f"reconnected {took:.0f}s after kdeconnectd came back")


@scenario("Reconnect after the Tether daemon restarts")
def reconnect_tether_restart(r: Run):
    r.ensure_paired()
    t0 = time.monotonic()
    restart_tether(r)
    wait_until(lambda: r.peer.reachable(r.tether_id), 20, 1, "the peer to see Tether again")
    took = time.monotonic() - t0
    if r.peer.pair_state(r.tether_id) != PEER_PAIRED:
        raise Fail("the peer lost the pairing over Tether's restart")
    r.ping_roundtrip("after tether restart")
    raise Info(f"reconnected in {took:.0f}s including the container restart")


@scenario("Network blip: the peer leaves the network for 20 s and comes back with the same address", slow=True)
def reconnect_network_blip(r: Run):
    r.ensure_paired()
    after = r.tether.mark()
    D.run("network", "disconnect", NET, PEER)
    t0 = time.monotonic()
    try:
        r.tether.wait_event(lambda e: e.get("event") == "device" and e.get("id") == r.peer_id and not e.get("connected"),
                            after, 60, "Tether to notice the link is gone")
        noticed = f"noticed after {time.monotonic() - t0:.0f}s"
    except Fail:
        noticed = "did not notice within 60 s (still 'connected')"
    time.sleep(max(0, 20 - (time.monotonic() - t0)))
    D.run("network", "connect", "--ip", r.peer_ip, NET, PEER)
    t1 = time.monotonic()
    wait_until(lambda: (lambda d: d and d.get("connected"))(r.tether.device(r.peer_id)) and r.peer.reachable(r.tether_id),
               60, 1, "the link back after the network returned")
    r.ping_roundtrip("after blip")
    raise Info(f"drop {noticed}; back {time.monotonic() - t1:.0f}s after the network returned")


@scenario("Unknown and malformed traffic from the peer side doesn't break the link")
def robustness(r: Run):
    r.ensure_paired()
    # A shareUrls with a missing file makes the peer skip it; a huge ping message tests big packets.
    r.peer.dev_call(r.tether_id, "shareUrls", "[" + gv("file:///nonexistent/" + r.nonce) + "]", plugin="share", check=False)
    big = "x" * 100_000  # one exec argument is capped at 128 KiB (MAX_ARG_STRLEN)
    r.peer.dev_call(r.tether_id, "sendPing", gv(big), plugin="ping", check=False)
    time.sleep(3)
    r.tether.call("identity")
    r.ping_roundtrip("after robustness")


# --------------------------------------------------------------------------------------------- main


def main():
    target = os.environ.get("CARGO_TARGET_DIR") or str(REPO / "target")
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--list", action="store_true", help="list scenarios and exit")
    ap.add_argument("--only", help="comma-separated scenario names")
    ap.add_argument("--skip", help="comma-separated scenario names to leave out")
    ap.add_argument("--quick", action="store_true", help="skip slow scenarios (pairing timeouts, network blip)")
    ap.add_argument("--build", action="store_true", help="rebuild the peer image first")
    ap.add_argument("--keep", action="store_true", help="leave the containers running afterwards")
    ap.add_argument("--keep-identity", action="store_true", help="don't wipe the peer's identity volume at start/end")
    ap.add_argument("--tether-bin", default=str(Path(target) / "debug" / "tether"))
    ap.add_argument("--subnet", default=os.environ.get("INTEROP_SUBNET", "172.29.71.0/24"))
    ap.add_argument("--logs", default=f"/tmp/tether-interop/{time.strftime('%Y%m%d-%H%M%S')}")
    args = ap.parse_args()

    if args.list:
        for name, desc, slow in SCENARIOS:
            print(f"{name:28} {'(slow) ' if slow else ''}{desc}")
        return 0
    names = [n for n, _, _ in SCENARIOS]
    chosen = args.only.split(",") if args.only else names
    unknown = [n for n in chosen + (args.skip.split(",") if args.skip else []) if n not in names]
    if unknown:
        print(f"unknown scenarios: {unknown}; see --list", file=sys.stderr)
        return 2
    skip = set(args.skip.split(",")) if args.skip else set()
    slow = {n for n, _, s in SCENARIOS if s}

    r = Run(args)
    status = 0
    try:
        log(f"logs: {r.logs}")
        r.setup()
        for name, desc, _ in SCENARIOS:
            if name not in chosen:
                continue
            if name in skip or (args.quick and name in slow):
                r.results.append({"name": name, "status": "SKIP", "detail": "not selected"})
                continue
            log(f"{name}: {desc}")
            t0 = time.monotonic()
            try:
                globals()[name](r)
                res = ("PASS", "")
            except Info as e:
                res = ("INFO", str(e))
            except Skip as e:
                res = ("SKIP", str(e))
            except (Fail, ApiError) as e:
                res = ("FAIL", str(e))
            except Exception as e:  # noqa: BLE001 - a broken scenario mustn't stop the others
                res = ("FAIL", f"{type(e).__name__}: {e}\n{traceback.format_exc(limit=3)}")
            r.results.append({"name": name, "status": res[0], "detail": res[1], "seconds": round(time.monotonic() - t0, 1)})
            log(f"  {res[0]}{': ' + res[1] if res[1] else ''}")
            if res[0] == "FAIL":
                # Leave the next scenario a working link if this one broke it.
                try:
                    if D.run("inspect", "-f", "{{.State.Running}}", TETHER, check=False).stdout.strip() != "true":
                        D.run("start", TETHER)
                    r.tether.connect()
                except Exception as e:  # noqa: BLE001
                    log(f"  could not recover Tether's API: {e}")
    except (Fail, ApiError) as e:
        log(f"setup failed: {e}")
        r.results.append({"name": "setup", "status": "FAIL", "detail": str(e)})
    finally:
        findings = []
        try:
            if D.exists("container", PEER) and D.exists("container", TETHER):
                findings = r.collect()
        except Exception as e:  # noqa: BLE001
            log(f"log collection failed: {e}")
        if not args.keep:
            r.teardown()
        (r.logs / "results.json").write_text(json.dumps({"nonce": r.nonce, "results": r.results, "findings": findings}, indent=2))

    print("\nScenario                      Result")
    for res in r.results:
        print(f"{res['name']:29} {res['status']}{'  ' + res['detail'].splitlines()[0][:150] if res['detail'] else ''}")
        if res["status"] == "FAIL":
            status = 1
    if findings:
        print("\nLog findings (also in findings.json):")
        for f in findings:
            print(f"  {f['side']}: {f['pattern']!r} x{f['count']}: {f['first'][:200]}")
    print(f"\nLogs: {r.logs}")
    return status


if __name__ == "__main__":
    sys.exit(main())
