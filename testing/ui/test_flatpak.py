"""Phone apps in a Flatpak without adb and scrcpy (Flathub's build, aarch64): Tether Screen only.

Run: WD_FLATPAK=1 testing/ui/wd.sh testing/ui/test_flatpak.py
Covers: the Apps page leads with the Tether Screen setup even with its Settings switch off, the
wireless-debugging way is explained instead of offered, no helper download, and Settings shows Tether
Screen as the way phone apps work instead of a switch.
"""

import os
import sys
import time
from pathlib import Path

from selenium import webdriver
from selenium.common.exceptions import StaleElementReferenceException
from selenium.webdriver.common.by import By
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

SHOTS = Path(os.environ.get("TETHER_SHOTS", Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots"))
SHOTS_WANTED = os.environ.get("WD_SHOTS", "1") != "0"
if SHOTS_WANTED:
    SHOTS.mkdir(parents=True, exist_ok=True)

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
            d.save_screenshot(str(SHOTS / f"flatpak-fail-{len(failures)}.png"))
        except Exception:
            pass


def present(k):
    return d.find_elements(By.CSS_SELECTOR, f"[data-key='{k}']")


def text_shown(text):
    wait.until(EC.visibility_of_element_located((By.XPATH, f"//*[text()[contains(normalize-space(.), \"{text}\")]]")))


try:
    text_shown("Connected")

    def sandboxed():
        assert d.execute_script("return state.me && state.me.flatpak === true"), "the window doesn't see a Flatpak"
    check("The window sees a Flatpak", sandboxed)

    def apps_page():
        d.execute_script("showView('apps')")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=screen-setup]")))
        text_shown("Install Tether on your phone")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=screen-no-adb]")))
        assert not present("screen-use-adb"), "wireless debugging is offered"
        assert not present("apps-download"), "the helper download is offered"
        st = d.execute_script("return apps.status")
        assert st["adbUnavailable"] is True and st["canDownload"] is False, st
        if SHOTS_WANTED:
            d.save_screenshot(str(SHOTS / "flatpak-apps.png"))
    check("Apps page leads with Tether Screen, wireless debugging explained", apps_page)

    def no_download():
        err = d.execute_async_script(
            "const done = arguments[0]; api('apps_download').then(() => done(''), (e) => done(String(e)))")
        assert "Tether app on your phone" in err, err
    check("The helper download is refused", no_download)

    def settings():
        d.execute_script("showView('settings')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=access]"))).click()
        row = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=set-screen-only]")))
        d.execute_script("arguments[0].scrollIntoView({block: 'center'})", row)
        assert not present("set-screen_companion"), "the switch is still there"
        if SHOTS_WANTED:
            d.save_screenshot(str(SHOTS / "flatpak-settings.png"))
    check("Settings shows Tether Screen as the way, not a switch", settings)
finally:
    d.quit()

if failures:
    print(f"{len(failures)} failed: {', '.join(failures)}")
    sys.exit(1)
print("PASSED: Flatpak without helpers: Apps page, no download, Settings")
