#!/usr/bin/env python3
"""Measures Tether at rest: the background service with the fake phone connected, then with the phone
away, then (optionally) the window. Numbers for docs/performance.md.

Usage: testing/perf/measure.py BIN_DIR [--window] [--seconds 60] [--config '{"features":{...}}']
  BIN_DIR holds `tether` (and `tether-app` for --window); the fake phone comes from
  $CARGO_TARGET_DIR/debug/examples/fake_phone (or target/ in the checkout).
Env: PERF_DISPLAY (default :79), TETHER_PORT (default 15900), PERF_DIR (scratch, default /tmp/tp-$USER).

Everything runs isolated: its own config and data folders, its own session bus, a virtual screen, the
daemon on loopback only, stand-in pactl/loginctl that log each run (so helper processes are counted).
Wakeups are context switches of the service's threads (voluntary + involuntary), the closest thing to
"times the CPU had to wake up for us" that needs no root.
"""

import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def proc_tree(pid):
    """pid and all its descendants."""
    out, todo = [], [pid]
    while todo:
        p = todo.pop()
        out.append(p)
        try:
            for t in os.listdir(f"/proc/{p}/task"):
                kids = Path(f"/proc/{p}/task/{t}/children").read_text().split()
                todo += [int(k) for k in kids]
        except OSError:
            pass
    return out


def kb(path, key):
    for line in Path(path).read_text().splitlines():
        if line.startswith(key + ":"):
            return int(line.split()[1])
    return 0


def snapshot(pid):
    """Memory, threads, files, CPU and context switches of one process."""
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    hz = os.sysconf("SC_CLK_TCK")
    switches, by_thread = 0, {}
    for t in os.listdir(f"/proc/{pid}/task"):
        try:
            s = Path(f"/proc/{pid}/task/{t}/status").read_text()
            name = Path(f"/proc/{pid}/task/{t}/comm").read_text().strip()
        except OSError:
            continue
        for line in s.splitlines():
            if line.startswith(("voluntary_ctxt_switches", "nonvoluntary_ctxt_switches")):
                switches += int(line.split()[1])
                by_thread[name] = by_thread.get(name, 0) + int(line.split()[1])
    return {
        "rss_kb": kb(f"/proc/{pid}/status", "VmRSS"),
        "pss_kb": kb(f"/proc/{pid}/smaps_rollup", "Pss"),
        "threads": kb(f"/proc/{pid}/status", "Threads"),
        "fds": len(os.listdir(f"/proc/{pid}/fd")),
        # utime + stime, plus children waited for (pactl and friends), in ms.
        "cpu_ms": (int(stat[11]) + int(stat[12])) * 1000 // hz,
        "child_cpu_ms": (int(stat[13]) + int(stat[14])) * 1000 // hz,
        "switches": switches,
        "by_thread": by_thread,
    }


def helper_runs(w):
    log = w / "computer" / "calls.log"
    return len(log.read_text().splitlines()) if log.exists() else 0


def sample(pid, w, seconds):
    a, runs_a = snapshot(pid), helper_runs(w)
    time.sleep(seconds)
    b, runs_b = snapshot(pid), helper_runs(w)
    per_min = 60 / seconds
    return {
        "rss_mb": round(b["rss_kb"] / 1024, 1),
        "pss_mb": round(b["pss_kb"] / 1024, 1),
        "threads": b["threads"],
        "fds": b["fds"],
        "wakeups_per_min": round((b["switches"] - a["switches"]) * per_min),
        "cpu_ms_per_min": round((b["cpu_ms"] - a["cpu_ms"]) * per_min),
        "helper_cpu_ms_per_min": round((b["child_cpu_ms"] - a["child_cpu_ms"]) * per_min),
        "helper_runs_per_min": round((runs_b - runs_a) * per_min),
        # Which threads wake most (threads of one name summed; ones that ended in between are lost).
        "wakeups_by_thread": dict(sorted(
            ((n, round((v - a["by_thread"].get(n, 0)) * per_min)) for n, v in b["by_thread"].items()),
            key=lambda kv: -kv[1])[:6]),
    }


def wait_for(fn, timeout, what):
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.1)
    raise SystemExit(f"timed out waiting for {what}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("bin")
    ap.add_argument("--window", action="store_true")
    ap.add_argument("--seconds", type=int, default=60)
    ap.add_argument("--config", default="{}", help="extra config.json keys, as JSON")
    args = ap.parse_args()
    bin_dir = Path(args.bin).resolve()
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    phone_bin = target / "debug/examples/fake_phone"
    w = Path(os.environ.get("PERF_DIR", f"/tmp/tp-{os.environ.get('USER', 'me')}"))
    display = os.environ.get("PERF_DISPLAY", ":79")
    port = os.environ.get("TETHER_PORT", "15900")
    shutil.rmtree(w, ignore_errors=True)
    for d in ["cfg/tether", "data", "run", "state", "computer", "dl"]:
        (w / d).mkdir(parents=True)
    os.chmod(w / "run", 0o700)
    config = {
        "device_name": "Perf",
        "downloads_dir": str(w / "dl"),
        "mdns": False,
        # The daily update check would reach GitHub 90 s in; point it at nothing.
        "update_url": "http://127.0.0.1:9/",
    }
    config.update(json.loads(args.config))
    (w / "cfg/tether/config.json").write_text(json.dumps(config))
    env = dict(os.environ)
    for k in ["WAYLAND_DISPLAY", "RUST_LOG", "TOKIO_WORKER_THREADS", "XDG_CURRENT_DESKTOP"]:
        env.pop(k, None)
    env.update({
        "XDG_CONFIG_HOME": str(w / "cfg"), "XDG_DATA_HOME": str(w / "data"),
        "XDG_RUNTIME_DIR": str(w / "run"), "XDG_STATE_HOME": str(w / "state"),
        "TETHER_PORT": port, "TETHER_BIND": "127.0.0.1", "DISPLAY": display,
        "XDG_SESSION_TYPE": "x11",
        "PATH": f"{ROOT}/testing/computer:{env['PATH']}", "FAKE_COMPUTER_DIR": str(w / "computer"),
    })
    procs = []

    def start(cmd, log, **kw):
        p = subprocess.Popen(cmd, env=env, stdout=open(w / log, "w"), stderr=subprocess.STDOUT,
                             stdin=subprocess.DEVNULL, **kw)
        procs.append(p)
        return p

    try:
        start(["Xvfb", display, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], "xvfb.log")
        bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1"],
                               env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        procs.append(bus)
        env["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().decode().strip()
        time.sleep(1)
        daemon = start([str(bin_dir / "tether"), "daemon"], "daemon.log")
        wait_for(lambda: "on tcp" in (w / "daemon.log").read_text(), 15, "the service")
        phone = start([str(phone_bin), f"127.0.0.1:{port}", str(w / "phone")], "phone.log")
        wait_for(lambda: "asked to pair" in (w / "phone.log").read_text(), 15, "the fake phone")
        subprocess.run([str(bin_dir / "tether"), "accept"], env=env, check=True, capture_output=True)
        time.sleep(15)  # the greeting, the cache write, the first state rounds
        results = {"connected": sample(daemon.pid, w, args.seconds)}
        phone.send_signal(signal.SIGTERM)
        phone.wait()
        time.sleep(20)  # link loss noticed, redials start
        results["phone away"] = sample(daemon.pid, w, args.seconds)
        if args.window:
            results["window"] = window(bin_dir, env, w, daemon)
        print(json.dumps(results, indent=1))
    finally:
        for p in reversed(procs):
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(5)
                except subprocess.TimeoutExpired:
                    p.kill()


def window(bin_dir, env, w, daemon):
    """Start-up to first paint, memory once settled, and whether closing it leaves only the service."""
    out = subprocess.run(
        ["uv", "run", "-q", "--no-project", "--with", "python-xlib", "python",
         str(ROOT / "testing/perf/window.py"), str(bin_dir / "tether-app")],
        env={**env, "PERF_DIR": str(w)}, capture_output=True, text=True)
    if out.returncode != 0:
        raise SystemExit(f"window measurement failed: {out.stderr[-2000:]}")
    result = json.loads(out.stdout.strip().splitlines()[-1])
    # With keep_running off the close button quits the service too, a moment after the window.
    try:
        daemon.wait(3)
    except subprocess.TimeoutExpired:
        pass
    result["service_still_running"] = daemon.poll() is None
    return result


if __name__ == "__main__":
    sys.exit(main())
