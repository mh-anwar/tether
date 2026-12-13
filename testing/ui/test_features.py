"""Settings > Features and the background switch, against the real window and service.

Run: testing/ui/wd.sh testing/ui/test_features.py (fake phone paired once, like the other tests).
Turns Messages and Phone apps off: the service restarts, and their pages, Ctrl+K entries and settings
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


def nav_labels():
    return d.execute_script("return [...document.querySelectorAll('.nav button .label:not(.count)')].map((e) => e.textContent)")


def palette_labels():
    return d.execute_script("return featureCommands(commands()).map((c) => c.label)")


def set_feature(key, on):
    w.until(lambda _: d.execute_script("return !!settings.data && !settings.saving"))
    field = w.until(EC.presence_of_element_located((By.CSS_SELECTOR, f"[data-key=feature-{key}]")))
    if field.is_selected() != on:
        d.execute_script("arguments[0].scrollIntoView({block:'center'})", field)
        field.click()


def features_tab():
    w.until(EC.element_to_be_clickable((By.XPATH, "//button[.//span[text()='Settings']]"))).click()
    # Right after a feature change the service restarts and Settings reloads its data.
    w.until(lambda _: d.execute_script("return !!settings.data && !settings.saving"))
    w.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=features]"))).click()


try:
    w.until(lambda _: "Messages" in nav_labels())
    features_tab()
    rows = d.find_elements(By.CSS_SELECTOR, "[data-key^=feature-]")
    keys = [r.get_attribute("data-key") for r in rows]
    for key in ["messages", "notifications", "clipboard", "media", "files", "calls", "apps"]:
        assert f"feature-{key}" in keys, keys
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
    # A page that is off can't be reached.
    d.execute_script("showView('messages')")
    assert d.execute_script("return state.view") == "devices"
    # Its settings go too.
    features_tab()
    w.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=access]"))).click()
    assert not d.find_elements(By.CSS_SELECTOR, "[data-key=set-screen_companion]")
    d.save_screenshot(str(shots / "features-off.png"))

    features_tab()
    set_feature("messages", True)
    w.until(lambda _: d.execute_script("return state.me?.features?.messages === true"))
    features_tab()
    set_feature("apps", True)
    w.until(lambda _: d.execute_script("return state.me?.features?.apps === true"))
    w.until(lambda _: "Messages" in nav_labels() and "Apps" in nav_labels())

    # Keep running in the background: saved, and the hint says what off means.
    w.until(EC.element_to_be_clickable((By.XPATH, "//button[.//span[text()='Settings']]"))).click()
    w.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=general]"))).click()
    w.until(lambda _: d.execute_script("return !!settings.data && !settings.saving"))
    field = w.until(EC.presence_of_element_located((By.CSS_SELECTOR, "[data-key=set-keep_running]")))
    assert field.is_selected()
    d.execute_script("arguments[0].scrollIntoView({block:'center'})", field)
    field.click()
    w.until(lambda _: json.loads(cfg.read_text()).get("keep_running") is False)
    w.until(lambda _: "quits Tether" in d.find_element(By.XPATH, "//label[.//input[@data-key='set-keep_running']]").text)
    d.save_screenshot(str(shots / "keep-running.png"))
    field = d.find_element(By.CSS_SELECTOR, "[data-key=set-keep_running]")
    field.click()
    w.until(lambda _: json.loads(cfg.read_text()).get("keep_running") is True)
    print("PASSED: Features tab, Messages and Phone apps off and on (pages, Ctrl+K, settings), keep running switch")
finally:
    d.quit()
    # Leave the shared test folder as found, even after a failure: the other window tests expect
    # every feature on.
    saved = json.loads(cfg.read_text())
    saved.pop("features", None)
    saved["keep_running"] = True
    cfg.write_text(json.dumps(saved))
