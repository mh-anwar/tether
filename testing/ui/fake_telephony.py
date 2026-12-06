"""Stand-in for PipeWire's Bluetooth telephony service (org.pipewire.Telephony) on the session bus.

Mirrors the objects in pipewire spa/plugins/bluez5/telephony.c: /org/pipewire/Telephony/ag1 is the
phone (AudioGateway1 + AudioGatewayTransport1), its calls are /org/pipewire/Telephony/ag1/callN
(Call1). Driven by lines on stdin, so a window test can act as the phone:
  gateway            the phone connects for calls
  ring <number>      an incoming call ("waiting" while another call is active)
  remote_hangup      the other side hangs up every call
  drop_link          the phone's Bluetooth drops: calls vanish without "disconnected", then the phone
Every method call is printed as "called <Method> <args>" for the test to check.

Behaves like PipeWire where a client can tell (telephony.c, backend-native.c, master 2026-12):
- methods reply when the phone says OK, and the call changes a moment later (its +CIEV/+CLCC);
- errors are org.pipewire.Telephony.Error.* with PipeWire's descriptions;
- Answer only on an "incoming" call, SendTones only with an "active" one, Dial and SendTones check
  their characters, HangupAll with no call never replies;
- a call ending normally turns "disconnected" before it is removed.

Run: uv run --no-project --with dbus-fast python testing/ui/fake_telephony.py
"""

import asyncio
import sys

from dbus_fast import DBusError
from dbus_fast.aio import MessageBus
from dbus_fast.service import PropertyAccess, ServiceInterface, dbus_property, method

ROOT = "/org/pipewire/Telephony"
AG = f"{ROOT}/ag1"
# How long after its reply a method's effect shows, as the phone's indicators follow its OK.
LAG = 0.05
ERR = "org.pipewire.Telephony.Error."


def invalid_state():
    return DBusError(ERR + "InvalidState", "The current state does not allow this method call")


def check_chars(s, extra=""):
    # validate_phone_number / validate_tones in telephony.c
    if not s or any(not (c.isdigit() and c.isascii()) and c not in "ABCD#*" + extra for c in s):
        raise DBusError(ERR + "InvalidFormat", "Invalid phone number or tones")


def later(fn):
    asyncio.get_running_loop().call_later(LAG, fn)


def log(*parts):
    print(*parts, flush=True)


class Call(ServiceInterface):
    def __init__(self, phone, path, number, state):
        super().__init__("org.pipewire.Telephony.Call1")
        self.phone, self.path, self.number, self.state = phone, path, number, state

    @method()
    def Answer(self):
        log("called Answer", self.path)
        if self.state != "incoming":
            raise invalid_state()
        later(lambda: self.state == "incoming" and self.set_state("active"))

    @method()
    def Hangup(self):
        log("called Hangup", self.path)
        later(lambda: self in self.phone.calls and self.phone.remove(self))

    def set_state(self, state):
        self.state = state
        self.emit_properties_changed({"State": state})

    @dbus_property(access=PropertyAccess.READ)
    def LineIdentification(self) -> "s":
        return self.number

    @dbus_property(access=PropertyAccess.READ)
    def IncomingLine(self) -> "s":
        return ""

    @dbus_property(access=PropertyAccess.READ)
    def Name(self) -> "s":
        return ""

    @dbus_property(access=PropertyAccess.READ)
    def Multiparty(self) -> "b":
        return False

    @dbus_property(access=PropertyAccess.READ)
    def State(self) -> "s":
        return self.state


class Gateway(ServiceInterface):
    def __init__(self, phone):
        super().__init__("org.pipewire.Telephony.AudioGateway1")
        self.phone = phone

    @method()
    def Dial(self, number: "s"):
        log("called Dial", number)
        check_chars(number, "+,")
        if len(number) > 80:
            raise DBusError(ERR + "InvalidFormat", "Invalid phone number or tones")

        def ring_out():
            call = self.phone.add(number, "dialing")
            # The callee picks up a moment later, as a real call would.
            asyncio.get_running_loop().call_later(1.5, lambda: call.state == "dialing" and call.set_state("active"))
        later(ring_out)

    @method()
    async def HangupAll(self):
        log("called HangupAll")
        if not self.phone.calls:
            # hfp_hf_hangup_all sends no AT command without a call, so this never replies.
            await asyncio.Future()
        gone = list(self.phone.calls)
        later(lambda: [self.phone.remove(c) for c in gone if c in self.phone.calls])

    @method()
    def SendTones(self, tones: "s"):
        log("called SendTones", tones)
        if not any(c.state == "active" for c in self.phone.calls):
            raise invalid_state()
        check_chars(tones)

    @method()
    def HoldAndAnswer(self):
        # PipeWire sends AT+CHLD=2 for this only with an active and a waiting call (backend-native.c).
        log("called HoldAndAnswer")
        self.chld2(["active", "waiting"])

    @method()
    def SwapCalls(self):
        # ... and for this only with a held call.
        log("called SwapCalls")
        self.chld2(["held"])

    def chld2(self, needs):
        if not all(any(c.state == n for c in self.phone.calls) for n in needs):
            raise invalid_state()

        def swap():
            for c in list(self.phone.calls):
                if c.state == "active":
                    c.set_state("held")
                elif c.state in ("waiting", "held"):
                    c.set_state("active")
        later(swap)

    @dbus_property(access=PropertyAccess.READ)
    def Address(self) -> "s":
        return "AA:BB:CC:DD:EE:FF"

    @dbus_property(access=PropertyAccess.READ)
    def SpeakerVolume(self) -> "y":
        return 15

    @dbus_property(access=PropertyAccess.READ)
    def MicrophoneVolume(self) -> "y":
        return 15


class Transport(ServiceInterface):
    def __init__(self):
        super().__init__("org.pipewire.Telephony.AudioGatewayTransport1")
        self.state = "idle"

    @method()
    def Activate(self):
        log("called Activate")
        self.state = "active"
        self.emit_properties_changed({"State": "active"})

    @dbus_property(access=PropertyAccess.READ)
    def State(self) -> "s":
        return self.state

    @dbus_property(access=PropertyAccess.READ)
    def Codec(self) -> "y":
        return 2  # mSBC

    @dbus_property(access=PropertyAccess.READ)
    def RejectSCO(self) -> "b":
        return False


class Phone:
    def __init__(self, bus):
        self.bus, self.calls = bus, []
        self.gateway, self.transport = Gateway(self), Transport()

    def connect(self):
        self.bus.export(AG, self.gateway)
        self.bus.export(AG, self.transport)

    def drop_link(self):
        # rfcomm_free -> telephony_ag_destroy: each call is removed with no "disconnected" first,
        # then the phone itself.
        for c in self.calls:
            self.bus.unexport(c.path, c)
        self.calls.clear()
        self.transport.state = "idle"
        self.bus.unexport(AG, self.gateway)
        self.bus.unexport(AG, self.transport)

    def add(self, number, state):
        # find_free_object_id in telephony.c: one past the highest live id, so paths come back.
        n = max((int(c.path.rsplit("call", 1)[1]) for c in self.calls), default=0) + 1
        call = Call(self, f"{AG}/call{n}", number, state)
        self.calls.append(call)
        self.bus.export(call.path, call)
        return call

    def remove(self, call):
        call.set_state("disconnected")
        self.calls.remove(call)
        self.bus.unexport(call.path, call)
        if not self.calls:
            self.transport.state = "idle"
            self.transport.emit_properties_changed({"State": "idle"})


async def main():
    bus = await MessageBus().connect()
    phone = Phone(bus)
    await bus.request_name("org.pipewire.Telephony")
    log("ready")
    loop = asyncio.get_running_loop()
    while True:
        line = await loop.run_in_executor(None, sys.stdin.readline)
        if not line:
            return
        cmd, _, arg = line.strip().partition(" ")
        if cmd == "gateway":
            phone.connect()
        elif cmd == "ring":
            # A second call while talking rings as "waiting", as on a real phone.
            phone.add(arg, "waiting" if any(c.state == "active" for c in phone.calls) else "incoming")
        elif cmd == "remote_hangup":
            for c in list(phone.calls):
                phone.remove(c)
        elif cmd == "drop_link":
            phone.drop_link()
        log("did", cmd)


asyncio.run(main())
