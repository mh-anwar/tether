#!/usr/bin/env python3
"""Today's window (WebKit) against the GPUI Messages test, on the same service and fake phone.

Usage: spikes/gpui-messages/compare.py WEB_BIN_DIR GPUI_BIN [--rounds 3]
  WEB_BIN_DIR holds release `tether` and `tether-app`; GPUI_BIN is the release `gpui-messages`.
Per window, each round: launch to window on screen, to first painted frame, memory 10 s in
(window process and its helpers, PSS and RSS), close. The GPUI window then also runs its timed
steps (TETHER_BENCH, the same steps as testing/ui/perf_messages.py) and its memory is read again
with the 600-text conversation open. The web window's timed steps come from perf_messages.py.
Same isolation as testing/perf/measure.py, whose setup this reuses.
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "testing/perf"))
from measure import kb, proc_tree, wait_for  # noqa: E402


def memory(pid):
    pids = proc_tree(pid)
    return {
        "rss_mb": round(sum(kb(f"/proc/{p}/status", "VmRSS") for p in pids) / 1024, 1),
        "pss_mb": round(sum(kb(f"/proc/{p}/smaps_rollup", "Pss") for p in pids) / 1024, 1),
    }


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("web")
    ap.add_argument("gpui")
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--shots", help="folder for one screenshot of each window")
    args = ap.parse_args()
    web = Path(args.web).resolve()
    gpui = Path(args.gpui).resolve()
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    w = Path(os.environ.get("PERF_DIR", f"/tmp/tg-{os.environ.get('USER', 'me')}"))
    display = os.environ.get("PERF_DISPLAY", ":78")
    port = os.environ.get("TETHER_PORT", "15910")
    shutil.rmtree(w, ignore_errors=True)
    for d in ["cfg/tether", "data", "run", "state", "computer", "dl"]:
        (w / d).mkdir(parents=True)
    os.chmod(w / "run", 0o700)
    (w / "cfg/tether/config.json").write_text(json.dumps({
        "device_name": "Perf", "downloads_dir": str(w / "dl"), "mdns": False,
        "update_url": "http://127.0.0.1:9/",
    }))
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

    def window(binary):
        out = subprocess.run(
            ["uv", "run", "-q", "--no-project", "--with", "python-xlib", "python",
             str(ROOT / "testing/perf/window.py"), str(binary)],
            env={**env, "PERF_DIR": str(w)}, capture_output=True, text=True)
        if out.returncode != 0:
            raise SystemExit(f"window measurement failed for {binary}: {out.stderr[-2000:]}")
        return json.loads(out.stdout.strip().splitlines()[-1])

    def shot(name):
        if args.shots:
            Path(args.shots).mkdir(parents=True, exist_ok=True)
            subprocess.run(["uv", "run", "-q", "--no-project", "--with", "pillow", "python",
                            str(ROOT / "testing/ui/shot.py"), display, str(Path(args.shots) / name)],
                           capture_output=True)

    def screenshots():
        for name, cmd, extra in [("web.png", [str(web / "tether-app")], {}),
                                 ("gpui.png", [str(gpui)], {}),
                                 ("gpui-600.png", [str(gpui)], {"TETHER_BENCH": "1"})]:
            p = subprocess.Popen(cmd, env={**env, **extra}, stdout=subprocess.DEVNULL,
                                 stderr=open(w / "shots.log", "a"))
            time.sleep(8)
            shot(name)
            p.terminate()
            p.wait(5)

    def gpui_bench():
        p = subprocess.Popen([str(gpui)], env={**env, "TETHER_BENCH": "1"}, stdout=subprocess.PIPE,
                             stderr=open(w / "gpui-bench.log", "a"), text=True)
        try:
            line = p.stdout.readline()
            if not line:
                raise SystemExit(f"GPUI bench printed nothing; see {w / 'gpui-bench.log'}")
            r = json.loads(line)
            time.sleep(2)
            r["memory with the 600-text conversation open"] = memory(p.pid)
            return r
        finally:
            p.terminate()
            p.wait(5)

    results = {"web": [], "gpui": [], "gpui steps": []}
    try:
        start(["Xvfb", display, "-screen", "0", "1400x900x24", "-nolisten", "tcp"], "xvfb.log")
        bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1"],
                               env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        procs.append(bus)
        env["DBUS_SESSION_BUS_ADDRESS"] = bus.stdout.readline().decode().strip()
        time.sleep(1)
        start([str(web / "tether"), "daemon"], "daemon.log")
        wait_for(lambda: "on tcp" in (w / "daemon.log").read_text(), 15, "the service")
        start([str(target / "debug/examples/fake_phone"), f"127.0.0.1:{port}", str(w / "phone")], "phone.log")
        wait_for(lambda: "asked to pair" in (w / "phone.log").read_text(), 15, "the fake phone")
        subprocess.run([str(web / "tether"), "accept"], env=env, check=True, capture_output=True)
        time.sleep(10)  # texts and contacts arrive
        screenshots()
        for _ in range(args.rounds):
            # Alternating, so a busy moment on the machine doesn't land on one side only.
            results["web"].append(window(web / "tether-app"))
            results["gpui"].append(window(gpui))
            results["gpui steps"].append(gpui_bench())
    finally:
        for p in reversed(procs):
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(5)
                except subprocess.TimeoutExpired:
                    p.kill()

    def median(runs, key):
        vals = [r[key] for r in runs if isinstance(r.get(key), (int, float))]
        return round(statistics.median(vals), 2) if vals else None

    summary = {}
    for side in ["web", "gpui"]:
        runs = results[side]
        summary[side] = {k: median(runs, k) for k in ["mapped_s", "first_paint_s", "pss_mb", "rss_mb", "closed_in_s"]}
        summary[side]["processes"] = runs[0]["processes"]
        summary[side]["left_after_close"] = max(r["left_after_close"] for r in runs)
    steps = results["gpui steps"]
    summary["gpui steps (ms, median)"] = {
        k: median(steps, k) for k in steps[0] if not isinstance(steps[0][k], dict)}
    summary["gpui memory with the 600-text conversation open (median)"] = {
        k: round(statistics.median(s["memory with the 600-text conversation open"][k] for s in steps), 1)
        for k in ["pss_mb", "rss_mb"]}
    print(json.dumps({"summary": summary, "runs": results}, indent=1))


if __name__ == "__main__":
    sys.exit(main())
