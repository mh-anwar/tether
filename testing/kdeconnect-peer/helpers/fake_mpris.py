"""Stand-in MPRIS player "Interop Player" (bus name org.mpris.MediaPlayer2.interop).

Records every control call as a JSON line in $HELPER_LOG_DIR/mpris.jsonl so interop.py can check that
a media command sent over KDE Connect reached the player. Needs python3-dbus and python3-gi."""
import json
import os
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

LOG = os.path.join(os.environ.get("HELPER_LOG_DIR", "/tmp/interop"), "mpris.jsonl")
ROOT = "org.mpris.MediaPlayer2"
PLAYER = "org.mpris.MediaPlayer2.Player"
PROPS = "org.freedesktop.DBus.Properties"


def record(entry):
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(json.dumps(entry) + "\n")


class Player(dbus.service.Object):
    def __init__(self, bus):
        super().__init__(bus, "/org/mpris/MediaPlayer2")
        self.status = "Paused"
        self.position = dbus.Int64(0)
        self.volume = 0.5

    def props(self, iface):
        if iface == ROOT:
            return {"Identity": "Interop Player", "DesktopEntry": "interop", "CanQuit": False, "CanRaise": False,
                    "HasTrackList": False, "SupportedUriSchemes": dbus.Array([], signature="s"),
                    "SupportedMimeTypes": dbus.Array([], signature="s")}
        if iface == PLAYER:
            return {
                "PlaybackStatus": self.status, "LoopStatus": "None", "Rate": 1.0, "Shuffle": False,
                "Metadata": dbus.Dictionary({
                    "mpris:trackid": dbus.ObjectPath("/org/interop/track/1"),
                    "mpris:length": dbus.Int64(180_000_000),
                    "xesam:title": "Interop Song",
                    "xesam:artist": dbus.Array(["Interop Artist"], signature="s"),
                    "xesam:album": "Interop Album",
                }, signature="sv"),
                "Volume": self.volume, "Position": self.position, "MinimumRate": 1.0, "MaximumRate": 1.0,
                "CanGoNext": True, "CanGoPrevious": True, "CanPlay": True, "CanPause": True, "CanSeek": True,
                "CanControl": True,
            }
        raise dbus.exceptions.DBusException("org.freedesktop.DBus.Error.UnknownInterface", iface)

    def set_status(self, status):
        self.status = status
        self.PropertiesChanged(PLAYER, {"PlaybackStatus": status}, dbus.Array([], signature="s"))

    @dbus.service.method(PROPS, in_signature="ss", out_signature="v")
    def Get(self, iface, name):
        return self.props(iface)[name]

    @dbus.service.method(PROPS, in_signature="s", out_signature="a{sv}")
    def GetAll(self, iface):
        return self.props(iface)

    @dbus.service.method(PROPS, in_signature="ssv")
    def Set(self, iface, name, value):
        record({"call": "Set", "property": str(name), "value": float(value) if name == "Volume" else str(value)})
        if name == "Volume":
            self.volume = float(value)
            self.PropertiesChanged(PLAYER, {"Volume": self.volume}, dbus.Array([], signature="s"))

    @dbus.service.signal(PROPS, signature="sa{sv}as")
    def PropertiesChanged(self, iface, changed, invalidated):
        pass

    @dbus.service.method(ROOT)
    def Raise(self):
        record({"call": "Raise"})

    @dbus.service.method(ROOT)
    def Quit(self):
        record({"call": "Quit"})

    @dbus.service.method(PLAYER)
    def Play(self):
        record({"call": "Play"})
        self.set_status("Playing")

    @dbus.service.method(PLAYER)
    def Pause(self):
        record({"call": "Pause"})
        self.set_status("Paused")

    @dbus.service.method(PLAYER)
    def PlayPause(self):
        record({"call": "PlayPause"})
        self.set_status("Paused" if self.status == "Playing" else "Playing")

    @dbus.service.method(PLAYER)
    def Stop(self):
        record({"call": "Stop"})
        self.set_status("Stopped")

    @dbus.service.method(PLAYER)
    def Next(self):
        record({"call": "Next"})

    @dbus.service.method(PLAYER)
    def Previous(self):
        record({"call": "Previous"})

    @dbus.service.method(PLAYER, in_signature="x")
    def Seek(self, offset):
        record({"call": "Seek", "offset": int(offset)})

    @dbus.service.method(PLAYER, in_signature="ox")
    def SetPosition(self, track, position):
        record({"call": "SetPosition", "track": str(track), "position": int(position)})
        self.position = dbus.Int64(position)

    @dbus.service.method(PLAYER, in_signature="s")
    def OpenUri(self, uri):
        record({"call": "OpenUri", "uri": str(uri)})


def main():
    os.makedirs(os.path.dirname(LOG), exist_ok=True)
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    name = dbus.service.BusName("org.mpris.MediaPlayer2.interop", bus, do_not_queue=True)
    _player = Player(bus)
    print("fake mpris ready", file=sys.stderr, flush=True)
    GLib.MainLoop().run()
    del name


if __name__ == "__main__":
    main()
