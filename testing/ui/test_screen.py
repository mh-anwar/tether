"""Phone apps through Tether Screen, against the stand-in Tether Screen app in the fake phone.

Run: testing/ui/wd.sh testing/ui/test_screen.py
Covers: the Settings switch, the setup steps, pairing by link over KDE Connect, the app grid from
Tether Screen, opening an app into the Phone screen window (its own process: checked with a screenshot
of the virtual display and a click that must reach the phone as a tap), closing it, and forgetting.
"""

import json
import os
import subprocess
import sys
import time
from pathlib import Path

from selenium import webdriver
from selenium.common.exceptions import StaleElementReferenceException
from selenium.webdriver.common.by import By
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

HERE = Path(__file__).parent
SHOTS = Path(os.environ.get("TETHER_SHOTS", Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots"))
SHOTS_WANTED = os.environ.get("WD_SHOTS", "1") != "0"
if SHOTS_WANTED:
    SHOTS.mkdir(parents=True, exist_ok=True)
INPUT_LOG = Path(os.environ["FAKE_SCREEN_LOG"])

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
wait = WebDriverWait(d, 20, ignored_exceptions=(StaleElementReferenceException,))
failures = []


def check(name, fn):
    started = time.monotonic()
    try:
        fn()
        print(f"ok    {name} ({time.monotonic() - started:.1f} s)")
    except Exception as e:
        import traceback
        traceback.print_exc(limit=3)
        failures.append(name)
        print(f"FAIL  {name}: {type(e).__name__} {str(e).splitlines()[0] if str(e) else ''}")
        try:
            d.save_screenshot(str(SHOTS / f"screen-fail-{len(failures)}.png"))
        except Exception:
            pass


def key(k):
    return wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, f"[data-key='{k}']")))


def click_key(k):
    def go(_):
        key(k).click()
        return True
    wait.until(go)


def text_shown(text):
    wait.until(EC.visibility_of_element_located((By.XPATH, f"//*[text()[contains(normalize-space(.), \"{text}\")]]")))


def shot(name):
    if SHOTS_WANTED:
        d.save_screenshot(str(SHOTS / name))


def desktop_shot(name):
    if not SHOTS_WANTED:
        return
    subprocess.run(["uv", "run", "-q", "--no-project", "--with", "pillow", "python", str(HERE / "shot.py"),
                    os.environ["DISPLAY"], str(SHOTS / name)], check=True, capture_output=True)


def phone_window():
    """The Phone screen window's X id, or None."""
    r = subprocess.run(["xdotool", "search", "--name", "^Phone screen$"], capture_output=True, text=True)
    ids = r.stdout.split()
    return ids[0] if ids else None


try:
    text_shown("Connected")

    def switch_on():
        d.execute_script("showView('settings')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=access]"))).click()
        box = key("set-screen_companion")
        if not box.is_selected():
            box.click()
        wait.until(lambda _: d.execute_script("return settings.data.screen_companion === true"))
    check("Settings switch for the Tether app is on by default", switch_on)

    def setup_steps():
        d.execute_script("showView('apps')")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=screen-setup]")))
        text_shown("Install Tether on your phone")
        text_shown("Allow restricted settings")
        # Not the wireless-debugging steps.
        assert not d.find_elements(By.XPATH, "//*[contains(text(), 'Build number')]")
        shot("screen-setup.png")
    check("Apps page shows the Tether Screen setup", setup_steps)

    def pair():
        click_key("screen-pair")
        # The fake phone opens the link it got through KDE Connect, like tapping the notification.
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key='app-org.example.maps']")))
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=apps-screen-note]")))
        shot("screen-apps.png")
        # WebKit's WebDriver returns empty .text for these labels; read them from the page.
        names = d.execute_script("return [...document.querySelectorAll('.app-tile .name')].map((e) => e.textContent)")
        assert "Maps" in names, names
    check("pairing link leads to the app grid from Tether Screen", pair)

    def open_app():
        click_key("app-org.example.maps")
        text_shown("Phone screen window")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=close-screen]")))
        wait.until(lambda _: phone_window())
        if SHOTS_WANTED:
            time.sleep(2)  # first frames
            desktop_shot("screen-window.png")
    check("an app opens in the Phone screen window", open_app)

    def tap_reaches_phone():
        wid = phone_window()
        assert wid, "no Phone screen window"
        geo = subprocess.run(["xdotool", "getwindowgeometry", "--shell", wid], capture_output=True, text=True).stdout
        g = dict(line.split("=", 1) for line in geo.split() if "=" in line)
        x, y = int(g["X"]) + int(g["WIDTH"]) // 2, int(g["Y"]) + int(g["HEIGHT"]) // 3
        deadline = time.time() + 10
        while time.time() < deadline:
            # Input reaches the phone once the first frame is live; retry the click until it lands.
            subprocess.run(["xdotool", "mousemove", str(x), str(y), "click", "1"], check=True)
            time.sleep(0.25)
            lines = INPUT_LOG.read_text().splitlines() if INPUT_LOG.exists() else []
            taps = [json.loads(l) for l in lines if '"tap"' in l]
            if taps:
                t = taps[-1]
                assert 0.3 < t["x"] < 0.7 and 0.15 < t["y"] < 0.5, t
                return
        raise AssertionError("no tap reached the phone")
    check("a click in the Phone screen window is a tap on the phone", tap_reaches_phone)

    def rotate():
        wid = phone_window()
        def wide():
            geo = subprocess.check_output(["xdotool", "getwindowgeometry", "--shell", wid], text=True)
            size = dict(line.split("=", 1) for line in geo.split() if "=" in line)
            return int(size["WIDTH"]) > int(size["HEIGHT"])

        control = Path(os.environ["FAKE_SCREEN_CONTROL"])
        control.write_text("landscape")
        wait.until(lambda _: wide())
        desktop_shot("screen-landscape.png")
        control.write_text("portrait")
        wait.until(lambda _: not wide())
    check("the same window follows the phone into landscape and back", rotate)

    def close_window():
        click_key("close-screen")
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "[data-key=apps-open-windows]"))
        wait.until(lambda _: phone_window() is None)
    check("Close on the Apps page closes the Phone screen window", close_window)

    def forget_and_off():
        d.execute_script("showView('settings')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=access]"))).click()
        click_key("set-screen-forget")
        wait.until(lambda _: d.execute_script("return settings.data.screen_paired === false"))
        key("set-screen_companion").click()
        wait.until(lambda _: d.execute_script("return settings.data.screen_companion === false"))
    check("Forget and switch off in Settings", forget_and_off)
finally:
    try:
        d.execute_script("api('settings_set', {screen_companion: false})")
    except Exception:
        pass
    d.quit()

if failures:
    print(f"{len(failures)} failed: {', '.join(failures)}")
    sys.exit(1)
print("PASSED: Tether Screen switch, setup, pairing link, app grid, Phone screen window, tap, close, forget")
