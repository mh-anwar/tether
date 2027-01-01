"""Settings > Agents over WebDriver: the switches (off by default, the narrower ones waiting on the
main one), the setup lines, keyboard reach, and the activity list filling in live while a real
`tether mcp` makes calls. Run with: testing/ui/wd.sh testing/ui/test_agents.py
"""

import json
import os
import subprocess
from pathlib import Path

from selenium import webdriver
from selenium.common.exceptions import ElementClickInterceptedException, StaleElementReferenceException
from selenium.webdriver.common.action_chains import ActionChains
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

CFG = Path(os.environ["XDG_CONFIG_HOME"]) / "tether/config.json"
DATA = Path(os.environ["XDG_DATA_HOME"]) / "tether"
SHOTS = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
TETHER = Path(os.environ["TETHER_APP"]).parent / "tether"
CONTROLS = ["agents_ring", "agents_media", "agents_apps", "agents_screen", "agents_input"]
KEYS = ["agents_enabled", *CONTROLS, "agents_read", "agents_send", "agents_files", "agents_codes", "agents_codes_confirm", "agents_debug", "debug_server", "agents_confirm_send"]

# Every run starts from the defaults: agents off, nothing in the activity list.
cfg = json.loads(CFG.read_text())
for k in KEYS:
    cfg.pop(k, None)
CFG.write_text(json.dumps(cfg))
(DATA / "agent-activity.json").unlink(missing_ok=True)

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
w = WebDriverWait(d, 25, ignored_exceptions=(StaleElementReferenceException, ElementClickInterceptedException))


def switch(key):
    return d.find_element(By.CSS_SELECTOR, f"[data-key=set-{key}]")


def flip(key):
    w.until(lambda _: d.execute_script("return !settings.saving"))
    before = bool(json.loads(CFG.read_text()).get(key, key in ("agents_confirm_send", "agents_codes")))

    def go(_):
        field = switch(key)
        if field.is_selected() != before:
            return True
        d.execute_script("arguments[0].scrollIntoView({block:'center'})", field)
        field.click()
        return True

    w.until(go)
    w.until(lambda _: json.loads(CFG.read_text()).get(key) is (not before))


def mcp(*calls):
    """Runs `tether mcp` once with the window's folders and returns its answers."""
    lines = [{"jsonrpc": "2.0", "id": 0, "method": "initialize",
              "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "WebDriver agent", "version": "1"}}}]
    lines += [{"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": n, "arguments": a}}
              for i, (n, a) in enumerate(calls)]
    out = subprocess.run([str(TETHER), "mcp"], input="".join(json.dumps(m) + "\n" for m in lines),
                         capture_output=True, text=True, timeout=60, check=True).stdout
    return sorted((json.loads(l) for l in out.splitlines()), key=lambda m: m["id"])


try:
    w.until(EC.element_to_be_clickable((By.XPATH, "//button[.//span[text()='Settings']]"))).click()
    w.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".settings-tabs")))
    # Keyboard: End on the tab list reaches the last tab, Agents. WebKit doesn't focus a button on
    # click (Tab would land there), so focus it directly, and try again if the list was redrawn.
    w.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=general]"))).click()

    def end_key(_):
        if d.execute_script("return document.activeElement?.dataset.tab") == "agents":
            return True
        d.execute_script("document.querySelector('[role=tab][aria-selected=true]').focus()")
        ActionChains(d).send_keys(Keys.END).perform()
        return False

    w.until(end_key)
    w.until(EC.visibility_of_element_located((By.XPATH, "//b[text()='Let agents use my phone']")))

    # Off by default. A saved permission can still be withdrawn while off.
    assert not switch("agents_enabled").is_selected()
    access = (By.CSS_SELECTOR, "[data-key=agent-access]")
    w.until(EC.text_to_be_present_in_element(access, "Agent access is off. No pending requests."))
    for k in CONTROLS:
        assert not switch(k).is_selected(), k
    for k in [*CONTROLS, "agents_read", "agents_send", "agents_files", "agents_codes_confirm", "agents_debug", "agents_confirm_send"]:
        assert not switch(k).is_enabled(), k
    # Owner's decision, 2026-12-12: codes on, the phone's question off.
    assert switch("agents_codes").is_enabled()
    assert switch("agents_codes").is_selected(), "two-factor codes are on by default"
    assert not switch("agents_codes_confirm").is_selected(), "asking on the phone is off by default"
    assert switch("agents_confirm_send").is_selected(), "asking before a text is on by default"

    # Setup lines for this install, each with a Copy button.
    claude = w.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=agent-cmd-claude]"))).text
    assert claude.startswith("claude mcp add tether -- ") and claude.endswith(" mcp"), claude
    assert d.find_element(By.CSS_SELECTOR, "[data-key=agent-cmd-codex]").text.startswith("codex mcp add tether -- ")
    assert json.loads(d.find_element(By.CSS_SELECTOR, "[data-key=agent-cmd-json]").text)["mcpServers"]["tether"]["args"][-1] == "mcp"
    for k in ["claude", "codex", "json"]:
        assert d.find_element(By.CSS_SELECTOR, f"[data-key=agent-copy-{k}]").is_displayed()
    w.until(EC.visibility_of_element_located((By.XPATH, "//*[contains(text(),'Nothing yet. When an agent uses Tether')]")))

    # A call while agents are off is refused, and the list shows it without a reload.
    r = mcp(("phone_status", {}))
    assert r[1]["result"]["isError"] is True, r
    w.until(EC.visibility_of_element_located((By.XPATH, "//ul[contains(@class,'agent-activity')]//span[contains(.,'Denied')]")))

    flip("agents_enabled")
    w.until(EC.text_to_be_present_in_element(access, "Agent access is on."))
    w.until(lambda _: all(switch(k).is_enabled() for k in [*CONTROLS, "agents_read", "agents_send", "agents_files", "agents_codes", "agents_codes_confirm"]))
    for k in CONTROLS:
        flip(k)
    w.until(lambda _: all(switch(k).is_selected() for k in CONTROLS))
    assert not switch("agents_debug").is_selected(), "opening apps must not enable debugging"
    assert not switch("agents_confirm_send").is_enabled(), "asking waits on Send texts"
    flip("agents_send")
    w.until(lambda _: switch("agents_confirm_send").is_enabled())

    r = mcp(("phone_status", {}), ("list_conversations", {}))
    assert r[1]["result"]["isError"] is False, r
    assert "Read messages and notifications" in r[2]["result"]["content"][0]["text"], r
    w.until(lambda _: len(d.find_elements(By.CSS_SELECTOR, ".agent-activity li")) == 3)
    rows = [li.text for li in d.find_elements(By.CSS_SELECTOR, ".agent-activity li")]
    # The two calls of one run finish in either order; the first run's refusal is oldest.
    assert any("List text conversations" in r and "Read messages and notifications" in r and "Denied" in r for r in rows[:2]), rows
    assert any("Phone status" in r and "Allowed" in r and "WebDriver agent" in r for r in rows[:2]), rows
    assert "Agents are off" in rows[2] and "Denied" in rows[2], rows

    # Debugging: the server field only shows with its switch on, and says how the link is doing.
    assert not d.find_elements(By.CSS_SELECTOR, "[data-key=set-debug_server]")
    flip("agents_debug")
    field = w.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=set-debug_server]")))
    d.execute_script("arguments[0].scrollIntoView({block:'center'})", field)
    field.send_keys("me@devbox" + Keys.ENTER)
    w.until(EC.text_to_be_present_in_element((By.CSS_SELECTOR, "[data-key=debug-link]"), "but not to your phone"))
    if os.environ.get("WD_SHOTS", "1") != "0":
        SHOTS.mkdir(parents=True, exist_ok=True)
        d.execute_script("document.querySelectorAll('#toasts > *').forEach((t) => t.remove())")
        d.execute_script("document.querySelector('[data-key=debug-link]').scrollIntoView({block:'end'})")
        d.save_screenshot(str(SHOTS / "agents-debug.png"))
    (Path(os.environ["FAKE_APPS_DIR"]) / "sshfail").write_text("ssh: connect to host other port 22: Connection refused\n")
    field = switch("debug_server")
    field.clear()
    field.send_keys("me@other" + Keys.ENTER)
    w.until(EC.text_to_be_present_in_element((By.CSS_SELECTOR, "[data-key=debug-link]"), "me@other isn't answering."))
    flip("agents_debug")
    w.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "[data-key=set-debug_server]"))

    if os.environ.get("WD_SHOTS", "1") != "0":
        SHOTS.mkdir(parents=True, exist_ok=True)
        d.execute_script("document.querySelectorAll('#toasts > *').forEach((t) => t.remove())")
        d.execute_script("document.querySelector('.settings-body').scrollIntoView({block:'start',behavior:'instant'})")
        d.save_screenshot(str(SHOTS / "agents.png"))
        d.execute_script("document.querySelector('.agent-activity').scrollIntoView({block:'end'})")
        d.save_screenshot(str(SHOTS / "agents-activity.png"))
    # The main switch overrides saved permissions without resetting them.
    flip("agents_enabled")
    w.until(EC.text_to_be_present_in_element(access, "Agent access is off. No pending requests."))
    for k in CONTROLS:
        assert switch(k).is_enabled() and switch(k).is_selected(), k
    r = mcp(("ring_phone", {}), ("media_control", {"action": "pause"}), ("list_phone_apps", {}))
    assert len(r) == 4, r
    for reply in r[1:]:
        assert "Agents are turned off" in reply["result"]["content"][0]["text"], reply
    flip("agents_codes")
    w.until(lambda _: not switch("agents_codes").is_enabled() and not switch("agents_codes").is_selected())
    assert not switch("agents_enabled").is_selected()
    print("PASSED: Agents tab permissions, global off, setup lines, keyboard reach, live activity list")
finally:
    for k in KEYS:
        cfg.pop(k, None)
    CFG.write_text(json.dumps(cfg))
    d.quit()
