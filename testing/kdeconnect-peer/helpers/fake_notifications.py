"""Stand-in org.freedesktop.Notifications for the interop containers.

Appends one JSON line per call to $HELPER_LOG_DIR/notifications.jsonl, so interop.py can see what
kdeconnectd (ping, shared text, mirrored phone notifications) or Tether showed. Needs python3-dbus and
python3-gi (in the peer image)."""
import json
import os
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

LOG = os.path.join(os.environ.get("HELPER_LOG_DIR", "/tmp/interop"), "notifications.jsonl")
IFACE = "org.freedesktop.Notifications"


def record(entry):
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(json.dumps(entry, ensure_ascii=False) + "\n")


def plain(v):
    """dbus-python values to JSON-friendly ones (hint values can be byte arrays or structs)."""
    if isinstance(v, (dbus.String, str)):
        return str(v)
    if isinstance(v, (dbus.Boolean, bool)):
        return bool(v)
    if isinstance(v, (int, float)):
        return v
    if isinstance(v, dbus.Dictionary):
        return {str(k): plain(x) for k, x in v.items()}
    if isinstance(v, (dbus.Array, dbus.Struct, list, tuple)):
        return "<%d items>" % len(v)
    return str(v)


class Server(dbus.service.Object):
    def __init__(self, bus):
        super().__init__(bus, "/org/freedesktop/Notifications")
        self.next_id = 100

    @dbus.service.method(IFACE, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(self, app, replaces, icon, summary, body, actions, hints, timeout):
        nid = int(replaces) or self.next_id
        if not int(replaces):
            self.next_id += 1
        record({"call": "Notify", "id": nid, "app": str(app), "summary": str(summary), "body": str(body),
                "actions": [str(a) for a in actions], "hints": {str(k): plain(v) for k, v in hints.items()}})
        return dbus.UInt32(nid)

    @dbus.service.method(IFACE, in_signature="u")
    def CloseNotification(self, nid):
        record({"call": "CloseNotification", "id": int(nid)})
        self.NotificationClosed(nid, dbus.UInt32(3))

    @dbus.service.method(IFACE, out_signature="as")
    def GetCapabilities(self):
        return ["actions", "body", "body-markup", "icon-static", "persistence", "inline-reply", "x-kde-origin-name"]

    @dbus.service.method(IFACE, out_signature="ssss")
    def GetServerInformation(self):
        return ("interop-fake", "tether", "1", "1.2")

    @dbus.service.signal(IFACE, signature="uu")
    def NotificationClosed(self, nid, reason):
        pass

    @dbus.service.signal(IFACE, signature="us")
    def ActionInvoked(self, nid, key):
        pass


def main():
    os.makedirs(os.path.dirname(LOG), exist_ok=True)
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    name = dbus.service.BusName(IFACE, bus, do_not_queue=True)
    _server = Server(bus)
    print("fake notifications ready", file=sys.stderr, flush=True)
    GLib.MainLoop().run()
    del name


if __name__ == "__main__":
    main()
