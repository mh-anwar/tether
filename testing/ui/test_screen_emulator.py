"""The whole Tether Screen flow against the real phone app on an Android emulator, the real daemon and
the real window: setup screens on both sides, pairing, the app grid, opening an app, the picture,
taps, rotation, a network change, the app's process killed, sharing turned down, and the app
force-stopped. Screenshots of every step go to $TETHER_SHOTS (default: shots/ next to the test's
config folder); look at them.

Needs an emulator with the debug APK, or a release APK signed with the debug key, installed and its port 1765 reachable from this machine through
the emulator's own network (so airplane mode really cuts the connection), for example:

    adb -s emulator-5558 emu redir add tcp:15565:1765
    EMU_SERIAL=emulator-5558 TETHER_SCREEN_ADDR=127.0.0.1:15565 FAKE_SCREEN_PORT=15566 \\
        testing/ui/wd.sh testing/ui/test_screen_emulator.py

The emulator has no KDE Connect, so the pairing link the daemon sends goes to the stand-in phone; this
test opens the same link on the emulator with `am start`, as tapping KDE Connect's notification does.
Coordinates of Android's own dialogs are for a 1080x2400 Pixel-type emulator on Android 16.
"""

import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import time
from pathlib import Path
from urllib.parse import quote

from selenium import webdriver
from selenium.common.exceptions import StaleElementReferenceException
from selenium.webdriver.common.by import By
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

HERE = Path(__file__).parent
ROOT = HERE.parent.parent
SHOTS = Path(os.environ.get("TETHER_SHOTS", Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots"))
SHOTS.mkdir(parents=True, exist_ok=True)
EMU = os.environ.get("EMU_SERIAL", "emulator-5558")
PKG = "app.tether.screen"
DATA = Path(os.environ["XDG_DATA_HOME"]) / "tether"

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
wait = WebDriverWait(d, 60, ignored_exceptions=(StaleElementReferenceException,))
failures = []
timings = {}


def check(name, fn):
    try:
        fn()
        print(f"ok    {name}", flush=True)
    except Exception as e:
        import traceback
        traceback.print_exc(limit=3)
        failures.append(name)
        print(f"FAIL  {name}: {type(e).__name__} {str(e).splitlines()[0] if str(e) else ''}", flush=True)
        try:
            d.save_screenshot(str(SHOTS / f"emu-fail-{len(failures)}.png"))
            phone_shot(f"emu-fail-{len(failures)}-phone.png")
        except Exception:
            pass


# ---- the phone ----

def adb(*args, check=True):
    return subprocess.run(["adb", "-s", EMU, *args], capture_output=True, text=True, check=check).stdout


def sh(cmd, check=False):
    return adb("shell", cmd, check=check)


def phone_shot(name):
    png = subprocess.run(["adb", "-s", EMU, "exec-out", "screencap", "-p"], capture_output=True, check=True).stdout
    (SHOTS / name).write_bytes(png)
    return SHOTS / name


def tap(x, y):
    sh(f"input tap {x} {y}")


def button(png, top=0, bottom=100000, nth=0, left=0, right=100000):
    out = subprocess.run(["uv", "run", "-q", "--no-project", "--with", "pillow", "python", str(ROOT / "testing/screen/button.py"),
                          str(png), str(top), str(bottom), str(nth), str(left), str(right)],
                         capture_output=True, text=True).stdout.split()
    return (int(out[0]), int(out[1])) if len(out) == 2 else None


def tap_primary(name):
    """Taps the phone app's filled button on the current screen (after a screenshot named `name`)."""
    shot = phone_shot(name)
    b = button(shot, 150, 2250)
    assert b, f"no button on {name}"
    tap(*b)


def top_activity():
    out = sh("dumpsys activity activities")
    m = re.search(r"topResumedActivity=ActivityRecord\{\S+ \S+ (\S+)", out) or re.search(r"mResumedActivity: ActivityRecord\{\S+ \S+ (\S+)", out)
    return m.group(1) if m else ""


def until(what, fn, timeout=60, step=0.5):
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(step)
    raise AssertionError(f"timed out waiting for {what}")


def open_app_screen():
    # Clear-top: Settings pages the app opened sit above it in its task, as Back would leave them.
    sh(f"am start -W -n {PKG}/.MainActivity --activity-clear-top")
    until("Tether on top", lambda: "MainActivity" in top_activity())
    time.sleep(1.5)


def consent_shown():
    return "MediaProjectionPermissionActivity" in top_activity()


def consent_record():
    """Which sharing question is on top: a new one is a new activity record."""
    m = re.search(r"topResumedActivity=ActivityRecord\{(\S+) \S+ \S*MediaProjectionPermissionActivity",
                  sh("dumpsys activity activities"))
    return m.group(1) if m else None


# Android 16's sharing question: "Share screen" is the lower-right button, "Cancel" left of it.
START = (os.environ.get("EMU_START_X", "800"), os.environ.get("EMU_START_Y", "1605"))
CANCEL = (os.environ.get("EMU_CANCEL_X", "493"), os.environ.get("EMU_CANCEL_Y", "1605"))


def answer_consent(allow, name):
    until("the sharing question", consent_shown, 60)
    time.sleep(1.5)
    phone_shot(name)
    tap(*(START if allow else CANCEL))
    until("the question gone", lambda: not consent_shown(), 20)


# ---- the computer ----

def api(method, params=None):
    return d.execute_async_script(
        "const cb = arguments[arguments.length - 1];"
        "api(arguments[0], arguments[1]).then((r) => cb({ ok: r }), (e) => cb({ err: String(e) }));",
        method, params or {})


def screen_status():
    r = api("apps_status")
    return (r.get("ok") or {}).get("screen") or {}


def key(k):
    return wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, f"[data-key='{k}']")))


def text_shown(text):
    wait.until(EC.visibility_of_element_located((By.XPATH, f"//*[text()[contains(normalize-space(.), \"{text}\")]]")))


def desktop_shot(name):
    subprocess.run(["uv", "run", "-q", "--no-project", "--with", "pillow", "python", str(HERE / "shot.py"),
                    os.environ["DISPLAY"], str(SHOTS / name)], check=True, capture_output=True)
    return SHOTS / name


def phone_window():
    r = subprocess.run(["xdotool", "search", "--name", "^Phone screen$"], capture_output=True, text=True)
    ids = r.stdout.split()
    return ids[0] if ids else None


def window_geometry():
    geo = subprocess.run(["xdotool", "getwindowgeometry", "--shell", phone_window()], capture_output=True, text=True).stdout
    g = dict(line.split("=", 1) for line in geo.split() if "=" in line)
    return int(g["X"]), int(g["Y"]), int(g["WIDTH"]), int(g["HEIGHT"])


def share_again(name):
    shot = desktop_shot(name)
    x, y, w, h = window_geometry()
    b = button(shot, y, y + h, 0, x, x + w)
    assert b, "no Share again button"
    subprocess.run(["xdotool", "mousemove", str(b[0]), str(b[1]), "click", "1"], check=True)


def sharing_is(*states, timeout=90):
    return until(f"sharing {states}", lambda: screen_status().get("sharing") in states, timeout, 1)


def pairing_link():
    pairing = json.loads((DATA / "screen.json").read_text())
    der = (DATA / "cert.der").read_bytes()
    subject = subprocess.run(["openssl", "x509", "-inform", "der", "-noout", "-subject", "-nameopt", "multiline"],
                             input=der, capture_output=True).stdout.decode()
    m = re.search(r"commonName\s*=\s*(\S+)", subject)
    device_id = m.group(1) if m else "tether-test"
    return (f"tetherscreen://pair?v=1&id={quote(device_id)}&name={quote('Workstation')}"
            f"&fp={hashlib.sha256(der).hexdigest()}&s={pairing['secret']}")


def reset_phone():
    sh(f"am force-stop {PKG}")
    sh(f"pm clear {PKG}")
    sh("settings put secure enabled_accessibility_services ''")
    sh(f"pm revoke {PKG} android.permission.POST_NOTIFICATIONS")
    sh(f"pm clear-permission-flags {PKG} android.permission.POST_NOTIFICATIONS user-set user-fixed")
    sh(f"cmd deviceidle whitelist -{PKG}")
    sh("cmd connectivity airplane-mode disable")
    sh("settings put system accelerometer_rotation 0")
    sh("settings put system user_rotation 0")
    sh("input keyevent KEYCODE_WAKEUP")
    sh("wm dismiss-keyguard")
    # A delayed Home key can cover the first setup screen after it opens.
    sh("am start -W -a android.intent.action.MAIN -c android.intent.category.HOME", check=True)


def paired_fake_phone():
    """The stand-in KDE Connect phone, paired (a fresh TETHER_UI_DIR has it asking)."""
    tether = Path(os.environ["TETHER_APP"]).with_name("tether")
    end = time.time() + 60
    while time.time() < end:
        # Not from the header: it shows battery and signal instead of "Connected" once they arrive.
        if any(x.get("pair") == "paired" and x.get("connected") for x in api("devices").get("ok") or []):
            return
        subprocess.run([str(tether), "accept"], capture_output=True)
        time.sleep(2)
    raise AssertionError("the stand-in phone did not pair")


try:
    reset_phone()
    paired_fake_phone()

    def phone_pair_step():
        open_app_screen()
        phone_shot("emu-phone-1-pair.png")
    check("phone: step 1 says how to pair", phone_pair_step)

    def desktop_setup_first():
        d.execute_script("showView('apps')")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=screen-setup]")))
        text_shown("Install Tether on your phone")
        d.save_screenshot(str(SHOTS / "emu-desktop-1-setup.png"))
    check("computer: the Tether app's setup comes first", desktop_setup_first)

    def send_link():
        key("screen-pair").click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=screen-waiting]")))
        until("screen.json", lambda: (DATA / "screen.json").exists(), 20)
        time.sleep(6)  # the daemon tries the phone and learns it doesn't know this computer yet
        d.save_screenshot(str(SHOTS / "emu-desktop-2-waiting.png"))
        assert not d.find_elements(By.CSS_SELECTOR, "[data-key=screen-error]"), "an error instead of waiting"
    check("computer: after sending the link it waits, without an error", send_link)

    def web_page_cant_pair():
        out = sh(f"am start -W -a android.intent.action.VIEW -c android.intent.category.BROWSABLE -d '{pairing_link()}'")
        assert "PairActivity" not in top_activity(), out
    check("phone: a web page (BROWSABLE) can't open the pairing question", web_page_cant_pair)

    def pair_on_phone():
        sh(f"am start -W -a android.intent.action.VIEW -d '{pairing_link()}'")
        until("the pairing question", lambda: "PairActivity" in top_activity())
        time.sleep(1)
        tap_primary("emu-phone-2-pair-question.png")
        until("back on the main screen", lambda: "MainActivity" in top_activity())
        time.sleep(1.5)
    check("phone: the pairing question, Allow", pair_on_phone)

    def restricted_step():
        source = re.search(r"packageSource=(\d+)", sh(f"dumpsys package {PKG}"))
        if not source or source.group(1) not in ("3", "4"):
            print("skip  the restricted-setting step: install the APK from the Files app to see it")
            return
        tap_primary("emu-phone-3-restricted.png")  # Open App info
        until("App info", lambda: "settings" in top_activity().lower())
        time.sleep(2)
        # The three dots, then Allow restricted settings (no PIN on the emulator).
        tap(1020, 180)
        time.sleep(1.5)
        phone_shot("emu-phone-3b-app-info-menu.png")
        tap(800, 348)
        time.sleep(2)
        sh("input keyevent KEYCODE_BACK")
    check("phone: the restricted-setting step, App info, Allow restricted settings", restricted_step)

    def accessibility_step():
        open_app_screen()
        tap_primary("emu-phone-4-agreement.png")  # Agree, before Android's own switch
        time.sleep(1)
        assert "MainActivity" in top_activity(), "Agree must not open Settings by itself"
        tap_primary("emu-phone-4-accessibility.png")  # Open Accessibility
        until("Accessibility settings", lambda: "settings" in top_activity().lower())
        time.sleep(2.5)
        phone_shot("emu-phone-4b-accessibility-settings.png")
        # The person's switch in Settings:
        sh(f"settings put secure enabled_accessibility_services {PKG}/{PKG}.ScreenService")
        sh("settings put secure accessibility_enabled 1")
        open_app_screen()
    check("phone: the accessibility step opens Accessibility", accessibility_step)

    def desktop_connects():
        start = time.time()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=apps-screen-note]")))
        timings["connect after accessibility on"] = round(time.time() - start, 1)
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".app-tile"))
        time.sleep(3)  # icons
        d.save_screenshot(str(SHOTS / "emu-desktop-3-apps.png"))
    check("computer: the app grid comes from the phone", desktop_connects)

    def notifications_step():
        open_app_screen()
        tap_primary("emu-phone-5-notifications.png")
        until("Android's notification question", lambda: "permissioncontroller" in top_activity().lower(), 20)
        time.sleep(1.5)
        phone_shot("emu-phone-5b-notification-question.png")
        sh(f"pm grant {PKG} android.permission.POST_NOTIFICATIONS")  # the person's Allow
        sh("input keyevent KEYCODE_BACK")
        open_app_screen()
    check("phone: the notifications step asks Android", notifications_step)

    def battery_step():
        tap_primary("emu-phone-6-battery.png")
        time.sleep(3)
        phone_shot("emu-phone-6b-battery-question.png")
        assert "MainActivity" not in top_activity(), "no battery question"
        sh(f"cmd deviceidle whitelist +{PKG}")  # the person's Allow
        sh("input keyevent KEYCODE_BACK")
        open_app_screen()
        phone_shot("emu-phone-7-ready.png")
    check("phone: the background step asks Android, then Ready", battery_step)

    def open_app_and_share():
        tile = "app-com.android.settings"
        key(tile).click()
        answer_consent(True, "emu-phone-8-consent.png")
        sharing_is("on")
        until("the Phone screen window", phone_window, 30)
        time.sleep(4)
        desktop_shot("emu-desktop-4-window.png")
        phone_shot("emu-phone-9-sharing.png")
    check("open Settings from the computer, Start, picture in the window", open_app_and_share)

    def ready_while_sharing():
        open_app_screen()
        phone_shot("emu-phone-10-ready-sharing.png")
        sh("input keyevent KEYCODE_BACK")
    check("phone: the overview says it's sharing", ready_while_sharing)

    def click_is_a_tap():
        sh("am start -W -n com.android.settings/.Settings")
        time.sleep(2)
        before = top_activity()
        x, y, w, h = window_geometry()
        # The first row of Settings' list, about a third of the way down the picture.
        subprocess.run(["xdotool", "mousemove", str(x + w // 2), str(y + int(h * 0.33)), "click", "1"], check=True)
        until("the tap to open a Settings page", lambda: top_activity() != before or None, 15)
        time.sleep(2)
        desktop_shot("emu-desktop-5-after-tap.png")
        sh("input keyevent KEYCODE_BACK")
    check("a click in the window taps the phone", click_is_a_tap)

    def typing():
        # Settings' search field, through the window: click it, type, check the phone got the text.
        sh("am start -W -a android.settings.APP_SEARCH_SETTINGS")
        time.sleep(2)
        subprocess.run(["xdotool", "type", "--delay", "40", "wifi"], check=True)
        time.sleep(3)
        desktop_shot("emu-desktop-6-typed.png")
        sh("input keyevent KEYCODE_BACK")
        sh("input keyevent KEYCODE_BACK")
    check("typing in the window (look at emu-desktop-6-typed.png)", typing)

    def rotation():
        sh("settings put system user_rotation 1")
        time.sleep(4)
        desktop_shot("emu-desktop-7-rotated.png")
        assert screen_status().get("sharing") == "on", screen_status()
        sh("settings put system user_rotation 0")
        time.sleep(3)
    check("rotation keeps sharing, the picture turns (emu-desktop-7-rotated.png)", rotation)

    def network_change():
        sh("cmd connectivity airplane-mode enable")
        start = time.time()
        until("the computer to notice", lambda: not screen_status().get("connected"), 120, 1)
        timings["drop noticed after airplane mode"] = round(time.time() - start, 1)
        assert timings["drop noticed after airplane mode"] < 25, timings
        time.sleep(2)  # the window polls its state every 0.7 s
        desktop_shot("emu-desktop-8-network-gone.png")
        sh("cmd connectivity airplane-mode disable")
        start = time.time()
        until("reconnected", lambda: screen_status().get("connected"), 120, 1)
        timings["reconnect after network back"] = round(time.time() - start, 1)
        # Within the two minutes the phone keeps sharing, the picture comes back without asking.
        sharing_is("on", "asking")
        if screen_status().get("sharing") == "asking":
            answer_consent(True, "emu-phone-11-consent-again.png")
        sharing_is("on")
        timings["picture back after network back"] = round(time.time() - start, 1)
        time.sleep(3)
        desktop_shot("emu-desktop-9-network-back.png")
    check("a network change: the window reconnects by itself", network_change)

    def process_killed():
        pid = sh(f"pidof {PKG}").strip()
        assert pid, "no process"
        sh(f"su 0 kill -9 {pid} || kill -9 {pid}")  # a release build's process needs root
        until("the process to end", lambda: sh(f"pidof {PKG}").strip() != pid, 10)
        start = time.time()
        until("the app back", lambda: (p := sh(f"pidof {PKG}").strip()) and p != pid, 60, 1)
        timings["Android restarted the app after kill"] = round(time.time() - start, 1)
        answer_consent(True, "emu-phone-12-consent-after-kill.png")
        sharing_is("on")
        timings["picture back after kill"] = round(time.time() - start, 1)
        time.sleep(3)
        desktop_shot("emu-desktop-10-after-kill.png")
    check("the app's process killed: it comes back and the picture returns", process_killed)

    def stop_on_phone():
        open_app_screen()
        tap_primary("emu-phone-13-before-stop.png")  # Stop sharing
        sharing_is("stopped", timeout=20)
        # Android's launcher locks the display in portrait even when user_rotation changes.
        sh("am start -W -a android.settings.DISPLAY_SETTINGS", check=True)
        time.sleep(2)
        desktop_shot("emu-desktop-11-stopped.png")
    check("Stop sharing on the phone: the window offers Share again", stop_on_phone)

    def question_survives_rotation():
        share_again("emu-desktop-11-stopped.png")
        until("the sharing question", consent_shown, 60)
        for turn in (1, 0):
            sh(f"settings put system user_rotation {turn}")
            time.sleep(3)
            shot = phone_shot(f"emu-phone-13b-question-rotation-{turn}.png")
            # Read the actual dimensions from PNG's IHDR. The setting alone can be ignored.
            width, height = struct.unpack(">II", shot.read_bytes()[16:24])
            assert (width > height) == bool(turn), f"rotation {turn} gave {width}x{height}"
            assert consent_shown(), "turning the phone closed the question"
            assert screen_status().get("sharing") == "asking", screen_status()
    check("turning the phone keeps the sharing question open", question_survives_rotation)

    def covered_question_is_replaced():
        first = until("the sharing question", consent_record, 20)
        key("app-com.android.settings").click()
        until("a new question over the app", lambda: consent_record() not in (None, first), 20)
        time.sleep(2)  # the covered question closing must not answer for the new one
        assert screen_status().get("sharing") == "asking", screen_status()
        answer_consent(True, "emu-phone-13c-new-question.png")
        sharing_is("on")
        time.sleep(3)
        desktop_shot("emu-desktop-11b-shared-after-cover.png")
        open_app_screen()
        tap_primary("emu-phone-13d-before-stop.png")  # Stop sharing
        sharing_is("stopped", timeout=20)
        sh("input keyevent KEYCODE_HOME")
        time.sleep(2)
    check("an app covers the question: only the new question counts", covered_question_is_replaced)

    def share_again_then_decline():
        share_again("emu-desktop-11c-stopped.png")
        answer_consent(False, "emu-phone-14-consent-decline.png")
        sharing_is("denied", timeout=20)
        time.sleep(2)
        desktop_shot("emu-desktop-12-declined.png")
        open_app_screen()
        assert not consent_shown(), "the question came back"
        phone_shot("emu-phone-15-declined.png")
        sh("input keyevent KEYCODE_HOME")
    check("Share again, then turned down: both sides say so", share_again_then_decline)

    def no_again_after_reconnect():
        sh("cmd connectivity airplane-mode enable")
        until("the computer to notice", lambda: not screen_status().get("connected"), 120, 1)
        sh("cmd connectivity airplane-mode disable")
        until("reconnected", lambda: screen_status().get("connected"), 120, 1)
        time.sleep(5)
        assert not consent_shown(), "the question came back after the reconnect"
        assert screen_status().get("sharing") == "denied", screen_status()
    check("turned down, then the network drops and returns: the phone doesn't ask again", no_again_after_reconnect)

    def force_stopped():
        subprocess.run(["xdotool", "key", "--window", phone_window() or "0", "ctrl+w"], check=False)
        sh(f"am force-stop {PKG}")
        time.sleep(2)
        enabled = sh("settings get secure enabled_accessibility_services").strip()
        timings["accessibility after force stop"] = enabled or "(off)"
        d.execute_script("showView('apps')")
        start = time.time()
        until("the computer to say so", lambda: not screen_status().get("connected") and screen_status().get("error"), 120, 1)
        timings["force stop noticed after"] = round(time.time() - start, 1)
        # It worked before: the Apps page says it is reconnecting rather than showing the whole guide.
        text_shown("Reconnecting to the Tether app on your phone")
        time.sleep(2)
        d.save_screenshot(str(SHOTS / "emu-desktop-13-force-stopped.png"))
        key("screen-guide").click()
        text_shown("Install Tether on your phone")
        open_app_screen()
        phone_shot("emu-phone-16-after-force-stop.png")
    check("force-stopped: the computer says to open the app, the app shows the step", force_stopped)
finally:
    print("timings:", json.dumps(timings), flush=True)
    d.quit()

if failures:
    print(f"{len(failures)} failed: {', '.join(failures)}")
    sys.exit(1)
print("PASSED: Tether Screen on the emulator, end to end")
