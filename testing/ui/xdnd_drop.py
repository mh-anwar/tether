"""Drops files on an X11 window the way a file manager does, over the XDND protocol, with no window
manager needed. It is the drag source: it owns XdndSelection, walks the target through Enter, Position
and Drop, and answers the target's request for `text/uri-list`.

Run: uv run -q --no-project --with python-xlib python testing/ui/xdnd_drop.py [--at X,Y] FILE...
     (DISPLAY picks the screen; --at is a point in root coordinates, default the middle of the topmost
     XDND-aware window, which is the Tether window when it's the only one.)
Prints one line per protocol step and exits 0 once the target sends XdndFinished with success, 2 if
it refused the drop (no XdndStatus accepted it before the timeout, or XdndFinished without
success), 1 on a timeout.

Protocol: https://www.freedesktop.org/wiki/Specifications/XDND/ (version 5). GTK 3, under WebKitGTK and
so under Tauri's window, is the receiving side; it fetches the data with XConvertSelection after Drop.
"""

import argparse
import os
import sys
import time
from pathlib import Path
from urllib.parse import quote

from Xlib import X, Xatom, display
from Xlib.protocol import event

XDND_VERSION = 5


def find_target(d, root, at):
    """Topmost viewable window that is XdndAware (or names an XdndProxy) and contains the point."""
    aware, proxy = d.intern_atom("XdndAware"), d.intern_atom("XdndProxy")
    for w in reversed(root.query_tree().children):  # last child is on top
        try:
            if w.get_attributes().map_state != X.IsViewable:
                continue
            g = w.get_geometry()
            o = root.translate_coords(w, 0, 0)
            box = (o.x, o.y, g.width, g.height)
            if at and not (box[0] <= at[0] < box[0] + box[2] and box[1] <= at[1] < box[1] + box[3]):
                continue
            if w.get_full_property(aware, X.AnyPropertyType) is None:
                continue
            p = w.get_full_property(proxy, Xatom.WINDOW)
            msg_window = d.create_resource_object("window", p.value[0]) if p and len(p.value) else w
            point = at or (box[0] + box[2] // 2, box[1] + box[3] // 2)
            return w, msg_window, point
        except Exception:
            continue  # windows can vanish while we look
    return None


def server_time(d, w):
    """A real server timestamp: Xdnd selection ownership with CurrentTime is refused by some toolkits."""
    w.change_attributes(event_mask=X.PropertyChangeMask)
    w.change_property(d.intern_atom("_TETHER_TIME"), Xatom.STRING, 8, b"")
    d.flush()
    while True:
        e = d.next_event()
        if e.type == X.PropertyNotify:
            return e.time


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--at", help="X,Y in root coordinates")
    ap.add_argument("--timeout", type=float, default=15)
    ap.add_argument("files", nargs="+")
    args = ap.parse_args()
    at = tuple(int(v) for v in args.at.split(",")) if args.at else None
    uris = "".join(f"file://{quote(str(Path(f).resolve()))}\r\n" for f in args.files).encode()

    d = display.Display(os.environ.get("DISPLAY"))
    root = d.screen().root
    atom = d.intern_atom
    uri_list, copy = atom("text/uri-list"), atom("XdndActionCopy")
    selection = atom("XdndSelection")

    found = find_target(d, root, at)
    if not found:
        print("no XDND-aware window" + (f" at {at}" if at else ""))
        return 1
    target, msg_to, (x, y) = found
    print(f"target 0x{target.id:x} at {x},{y}")

    src = root.create_window(-10, -10, 1, 1, 0, X.CopyFromParent, X.InputOnly, X.CopyFromParent)
    t = server_time(d, src)
    src.set_selection_owner(selection, t)

    def send(name, data):
        msg_to.send_event(
            event.ClientMessage(window=target, client_type=atom(name), data=(32, data)), event_mask=0)
        d.flush()
        print(f"sent  {name}")

    # Enter, then Position until the target answers with a Status.
    send("XdndEnter", [src.id, XDND_VERSION << 24, uri_list, 0, 0])
    send("XdndPosition", [src.id, 0, (x << 16) | y, t, copy])

    deadline = time.monotonic() + args.timeout
    dropped, accepted, last_position = False, None, time.monotonic()
    while time.monotonic() < deadline:
        if not d.pending_events():
            if not dropped and time.monotonic() - last_position > 0.5:
                # Targets may ignore a Position that arrives before they've handled Enter, and a first
                # refusal can be provisional (the page hasn't said yet), so ask again.
                send("XdndPosition", [src.id, 0, (x << 16) | y, t, copy])
                last_position = time.monotonic()
            time.sleep(0.02)
            continue
        e = d.next_event()
        if e.type == X.ClientMessage:
            name = d.get_atom_name(e.client_type)
            data = e.data[1]
            if name == "XdndStatus" and not dropped:
                accepted = bool(data[1] & 1)
                print(f"got   XdndStatus accept={accepted} action={d.get_atom_name(data[4]) if data[4] else None}")
                if not accepted:
                    continue
                send("XdndDrop", [src.id, 0, t, 0, 0])
                dropped = True
            elif name == "XdndFinished":
                ok = bool(data[1] & 1)
                print(f"got   XdndFinished success={ok}")
                return 0 if ok else 2
        elif e.type == X.SelectionRequest:
            requestor, prop = e.requestor, e.property or e.target
            want = d.get_atom_name(e.target)
            if e.target == atom("TARGETS"):
                requestor.change_property(prop, Xatom.ATOM, 32, [uri_list, atom("TARGETS")])
            elif e.target == uri_list:
                requestor.change_property(prop, uri_list, 8, uris)
            else:
                prop = X.NONE
            requestor.send_event(event.SelectionNotify(
                time=e.time, requestor=requestor, selection=e.selection, target=e.target, property=prop),
                event_mask=0)
            d.flush()
            print(f"gave  {want}" + ("" if prop else " (refused)"))
    if not dropped:
        send("XdndLeave", [src.id, 0, 0, 0, 0])
        if accepted is False:
            print("refused: every XdndStatus said no")
            return 2
    print("timed out" + (" after Drop" if dropped else " waiting for XdndStatus"))
    return 1


if __name__ == "__main__":
    sys.exit(main())
