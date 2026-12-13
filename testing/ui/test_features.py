"""Settings > Features and the background switch, against the real window and service.

Run: testing/ui/wd.sh testing/ui/test_features.py (fake phone paired once, like the other tests).
Turns Messages, Phone apps and Two-factor codes off: the service restarts, and their pages, Ctrl+K entries and settings
go; then turns them back on. Also checks "Keep running in the background" is saved.
"""

import json
import os
from pathlib import Path

from selenium import webdriver
from selenium.common.exceptions import ElementClickInterceptedException, StaleElementReferenceException
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
w = WebDriverWait(d, 30, ignored_exceptions=(StaleElementReferenceException, ElementClickInterceptedException))
cfg = Path(os.environ["XDG_CONFIG_HOME"]) / "tether/config.json"
shots = Path(os.environ["XDG_CONFIG_HOME"]).parent
SHOTS_WANTED = os.environ.get("WD_SHOTS", "1") != "0"


def nav_labels():
    return d.execute_script("return [...document.querySelectorAll('.nav button .label:not(.count)')].map((e) => e.textContent)")


def palette_labels():
    return d.execute_script("return featureCommands(commands()).map((c) => c.label)")


def set_feature(key, on):
    w.until(lambda _: d.execute_script("return !!settings.data && !settings.saving"))

    # Settings can redraw under us while the service restarts from an earlier change: look again.
    def flip(_):
        field = d.find_element(By.CSS_SELECTOR, f"[data-key=feature-{key}]")
        if field.is_selected() != on:
            d.execute_script("arguments[0].scrollIntoView({block:'center'})", field)
            field.click()
        return True
    w.until(flip)


def click(locator):
    """Find and click in one retried step: the nav and tabs redraw while the service restarts, so an
    element found a moment ago can be gone by the click."""
    def go(_):
        el = EC.element_to_be_clickable(locator)(d)
        if not el:
            return False
        el.click()
        return True
    w.until(go)


def features_tab():
    click((By.XPATH, "//button[.//span[text()='Settings']]"))
    # Right after a feature change the service restarts and Settings reloads its data.
    w.until(lambda _: d.execute_script("return !!settings.data && !settings.saving"))
    click((By.CSS_SELECTOR, "[role=tab][data-tab=features]"))


try:
    w.until(lambda _: "Messages" in nav_labels())
    features_tab()
    rows = d.find_elements(By.CSS_SELECTOR, "[data-key^=feature-]")
    keys = [r.get_attribute("data-key") for r in rows]
    for key in ["messages", "notifications", "clipboard", "media", "files", "calls", "apps", "codes"]:
        assert f"feature-{key}" in keys, keys
    if SHOTS_WANTED:
        d.save_screenshot(str(shots / "features.png"))

    set_feature("messages", False)
    w.until(lambda _: json.loads(cfg.read_text()).get("features", {}).get("messages") is False)
    # The service restarts and the window reconnects; the page goes once the new identity is in.
    w.until(lambda _: d.execute_script("return state.me?.features?.messages === false"))
    w.until(lambda _: "Messages" not in nav_labels())
    assert "New message" not in palette_labels(), palette_labels()
    features_tab()
    set_feature("apps", False)
    w.until(lambda _: d.execute_script("return state.me?.features?.apps === false"))
    w.until(lambda _: "Apps" not in nav_labels())
    assert "Show phone apps" not in palette_labels()
    features_tab()
    set_feature("codes", False)
    w.until(lambda _: d.execute_script("return state.me?.features?.codes === false"))
    w.until(lambda _: "Codes" not in nav_labels())
    assert "Show two-factor codes" not in palette_labels(), palette_labels()
    # A page that is off can't be reached.
    d.execute_script("showView('messages')")
    assert d.execute_script("return [state.view, settings.tab]") == ["settings", "devices"]
    # Its settings go too.
    features_tab()
    click((By.CSS_SELECTOR, "[role=tab][data-tab=access]"))
    assert not d.find_elements(By.CSS_SELECTOR, "[data-key=set-screen_companion]")
    if SHOTS_WANTED:
        d.save_screenshot(str(shots / "features-off.png"))

    features_tab()
    set_feature("messages", True)
    w.until(lambda _: d.execute_script("return state.me?.features?.messages === true"))
    features_tab()
    set_feature("apps", True)
    w.until(lambda _: d.execute_script("return state.me?.features?.apps === true"))
    features_tab()
    set_feature("codes", True)
    w.until(lambda _: d.execute_script("return state.me?.features?.codes === true"))
    w.until(lambda _: all(p in nav_labels() for p in ["Messages", "Apps", "Codes"]))

    # Keep running in the background: saved, and the hint says what off means.
    click((By.XPATH, "//button[.//span[text()='Settings']]"))
    click((By.CSS_SELECTOR, "[role=tab][data-tab=general]"))
    w.until(lambda _: d.execute_script("return !!settings.data && !settings.saving"))
    keep = (By.CSS_SELECTOR, "[data-key=set-keep_running]")
    w.until(lambda _: d.find_element(*keep).is_selected())

    def click_keep(_):
        field = d.find_element(*keep)
        d.execute_script("arguments[0].scrollIntoView({block:'center'})", field)
        field.click()
        return True
    w.until(click_keep)
    w.until(lambda _: json.loads(cfg.read_text()).get("keep_running") is False)
    w.until(lambda _: "quits Tether" in d.find_element(By.XPATH, "//label[.//input[@data-key='set-keep_running']]").text)
    if SHOTS_WANTED:
        d.save_screenshot(str(shots / "keep-running.png"))
    w.until(click_keep)
    w.until(lambda _: json.loads(cfg.read_text()).get("keep_running") is True)
    print("PASSED: Features tab, Messages, Phone apps and Two-factor codes off and on (pages, Ctrl+K, settings), keep running switch")
finally:
    d.quit()
    # Leave the shared test folder as found, even after a failure: the other window tests expect
    # every feature on.
    saved = json.loads(cfg.read_text())
    saved.pop("features", None)
    saved["keep_running"] = True
    cfg.write_text(json.dumps(saved))
