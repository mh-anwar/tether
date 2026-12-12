"""The window's start-up, memory and closing, for measure.py. Prints one JSON line.

Run with python-xlib: uv run --no-project --with python-xlib python window.py PATH/TO/tether-app
Start-up: from launch until the window is on screen, and until its first painted frame (pixels in
the middle of the window stop being one flat colour). Memory: the window process and its WebKit
helpers together, 10 s after start. Closing: the close button's message (WM_DELETE_WINDOW), then
how long until every window process is gone.
"""

import json
import os
import subprocess
import sys
import time

from Xlib import X, Xatom, display, protocol

from measure import kb, proc_tree

d = display.Display()
root = d.screen().root
NET_WM_PID = d.intern_atom("_NET_WM_PID")


def find(pid):
    todo = [root]
    while todo:
        win = todo.pop()
        try:
            prop = win.get_full_property(NET_WM_PID, Xatom.CARDINAL)
            if prop and prop.value[0] == pid and win.get_attributes().map_state == X.IsViewable:
                return win
            todo += win.query_tree().children
        except Exception:
            pass
    return None


def painted(win):
    """Reads the screen itself (WebKit may draw into a child window of its own)."""
    try:
        g = win.get_geometry()
        pos = win.translate_coords(root, 0, 0)
        x, y = -pos.x, -pos.y
    except Exception:
        return False
    if g.width < 100 or g.height < 100:
        return False
    try:
        img = root.get_image(x + g.width // 2 - 150, y + g.height // 2 - 100, 300, 200, X.ZPixmap, 0xFFFFFFFF)
    except Exception:
        return False
    return len(set(img.data)) > 8


t0 = time.monotonic()
app = subprocess.Popen([sys.argv[1]], stdout=subprocess.DEVNULL, stderr=open(
    os.path.join(os.environ["PERF_DIR"], "app.log"), "w"))
win = None
while win is None and time.monotonic() - t0 < 30:
    win = find(app.pid)
    if win is None:
        time.sleep(0.02)
mapped = time.monotonic() - t0
while not painted(win) and time.monotonic() - t0 < 30:
    time.sleep(0.02)
paint = time.monotonic() - t0
time.sleep(max(0, 10 - (time.monotonic() - t0)))
pids = proc_tree(app.pid)
rss = sum(kb(f"/proc/{p}/status", "VmRSS") for p in pids)
pss = sum(kb(f"/proc/{p}/smaps_rollup", "Pss") for p in pids)
names = sorted(open(f"/proc/{p}/comm").read().strip() for p in pids)

# The close button.
WM_PROTOCOLS = d.intern_atom("WM_PROTOCOLS")
WM_DELETE = d.intern_atom("WM_DELETE_WINDOW")
ev = protocol.event.ClientMessage(window=win, client_type=WM_PROTOCOLS, data=(32, [WM_DELETE, X.CurrentTime, 0, 0, 0]))
win.send_event(ev)
d.flush()
t1 = time.monotonic()


def alive():
    return [p for p in pids if os.path.exists(f"/proc/{p}") and
            open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()[0] != "Z"]


while alive() and time.monotonic() - t1 < 10:
    app.poll()
    time.sleep(0.05)
left = alive()
print(json.dumps({
    "mapped_s": round(mapped, 2), "first_paint_s": round(paint, 2),
    "processes": names, "rss_mb": round(rss / 1024, 1), "pss_mb": round(pss / 1024, 1),
    "closed_in_s": round(time.monotonic() - t1, 2), "left_after_close": len(left),
}))
