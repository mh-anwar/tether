"""Two-factor codes, against the stand-in Tether phone app in the fake phone.

Run: testing/ui/wd.sh testing/ui/test_codes.py
Covers: the setup steps, pairing by link, the empty state, adding accounts by pasting links (preview,
duplicates), codes that match the account's secret, copying by click and by keyboard (the clipboard
holds the code), search, the Ctrl+K command, and the phone saying no. Screenshots in light and dark.
"""

import base64
import hashlib
import hmac
import os
import struct
import subprocess
import sys
import time
from pathlib import Path

from selenium import webdriver
from selenium.common.exceptions import StaleElementReferenceException
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

HERE = Path(__file__).parent
SHOTS = Path(os.environ.get("TETHER_SHOTS", Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots"))
SHOTS_WANTED = os.environ.get("WD_SHOTS", "1") != "0"
if SHOTS_WANTED:
    SHOTS.mkdir(parents=True, exist_ok=True)

# Made-up test secrets.
GITHUB = "otpauth://totp/GitHub:octo@example.com?secret=JBSWY3DPEHPK3PXP&issuer=GitHub"
CLOUD = "otpauth://totp/Cloud:admin?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Cloud&algorithm=SHA256&digits=8&period=60"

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
            d.save_screenshot(str(SHOTS / f"codes-fail-{len(failures)}.png"))
        except Exception:
            pass


def key(k):
    return wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, f"[data-key='{k}']")))


def click_key(k):
    def go(_):
        key(k).click()
        return True
    wait.until(go)


def shown(k):
    return wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, f"[data-key='{k}']")))


def text_shown(text):
    wait.until(EC.visibility_of_element_located((By.XPATH, f"//*[text()[contains(normalize-space(.), \"{text}\")]]")))


def totp(secret, digits=6, period=30, algo="sha1", at=None):
    key_bytes = base64.b32decode(secret + "=" * (-len(secret) % 8))
    counter = int((at or time.time()) // period)
    mac = hmac.new(key_bytes, struct.pack(">Q", counter), getattr(hashlib, algo)).digest()
    o = mac[-1] & 15
    n = (struct.unpack(">I", mac[o:o + 4])[0] & 0x7FFFFFFF) % 10 ** digits
    return str(n).zfill(digits)


def totp_valid(secret, digits=6, period=30, algo="sha1"):
    now = time.time()
    return {totp(secret, digits, period, algo, now), totp(secret, digits, period, algo, now - 2)}


def clipboard():
    r = subprocess.run([sys.executable, str(HERE / "clip.py"), os.environ["DISPLAY"], "get"],
                       capture_output=True, text=True)
    return r.stdout.strip()


def shots(name):
    if not SHOTS_WANTED:
        return
    for theme in ["light", "dark"]:
        d.execute_script("document.documentElement.dataset.theme = arguments[0]", theme)
        time.sleep(0.3)
        d.save_screenshot(str(SHOTS / f"{name}{'-dark' if theme == 'dark' else ''}.png"))
    d.execute_script("delete document.documentElement.dataset.theme")


def rows():
    return d.execute_script("return [...document.querySelectorAll('.code-row')].map((r) => ["
                            "r.querySelector('.who b').textContent, r.querySelector('.digits').textContent,"
                            "r.getAttribute('data-code-row')])")


try:
    if not Path(os.environ["XDG_DATA_HOME"], "../phone/paired").resolve().exists():
        try:
            wait.until(EC.element_to_be_clickable((By.XPATH, "//button[normalize-space(.)='Accept']"))).click()
        except Exception:
            pass
    check("window connects to the phone", lambda: text_shown("Connected"))

    def setup():
        d.execute_script("showView('codes')")
        shown("codes-setup")
        text_shown("Install the Tether app on your phone")
        shots("codes-setup")
    check("Codes page explains the setup", setup)

    def pair():
        click_key("codes-pair")
        # The fake phone opens the link it got through KDE Connect, like tapping the notification.
        shown("codes-empty")
        text_shown("No accounts yet")
        shots("codes-empty")
    check("pairing link leads to the empty list", pair)

    def add_by_link():
        click_key("codes-add-empty")
        # As a paste: typing a newline would press Enter, which reads the link at once.
        d.execute_script("arguments[0].value = arguments[1]", key("codes-paste"), GITHUB + "\n" + CLOUD)
        shots("codes-add")
        click_key("codes-read")
        shown("codes-preview")
        text_shown("Add 2 accounts to your phone")
        shots("codes-add-preview")
        click_key("codes-add-confirm")
        wait.until(lambda _: len(rows()) == 2)
    check("pasted links go to the phone after a preview", add_by_link)

    def codes_match():
        d.execute_script("loadCodes()")
        want = lambda: {
            "GitHub": totp_valid("JBSWY3DPEHPK3PXP"),
            "Cloud": totp_valid("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", 8, 60, "sha256"),
        }
        got = lambda: {who: digits.replace(" ", "") for who, digits, _ in rows()}
        try:
            wait.until(lambda _: (g := got()) and set(g) == {"GitHub", "Cloud"} and all(g[k] in want()[k] for k in g))
        except Exception:
            raise AssertionError(f"{got()} not in {want()}")
        shots("codes-list")
    check("codes match the accounts' secrets", codes_match)

    def duplicates():
        click_key("codes-add")
        key("codes-paste").send_keys(GITHUB)
        click_key("codes-read")
        shown("codes-preview")
        text_shown("already on your phone")
        assert not d.find_elements(By.CSS_SELECTOR, "[data-key=codes-add-confirm]")
        shots("codes-add-duplicate")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "[data-key=codes-preview]"))
    check("an account already on the phone is marked and not added twice", duplicates)

    def bad_link():
        click_key("codes-add")
        key("codes-paste").send_keys("hello")
        click_key("codes-read")
        shown("codes-add-error")
        shots("codes-add-error")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "[data-key=codes-paste]"))
    check("text that isn't a link says what is wrong", bad_link)

    def copy_click():
        gh = [r for r in rows() if r[0] == "GitHub"][0]
        click_key(f"code-{gh[2]}")
        wait.until(lambda _: clipboard() in totp_valid("JBSWY3DPEHPK3PXP"))
    check("clicking a code copies it", copy_click)

    def search_and_keys():
        # The page redraws when a code period ends, which replaces the field; focus moves to the new one.
        click_key("codes-filter")
        wait.until(lambda _: d.execute_script("return document.activeElement.dataset.key") == "codes-filter")
        d.switch_to.active_element.send_keys("clo")
        wait.until(lambda _: [r[0] for r in rows()] == ["Cloud"])
        # The page redraws as you type; focus stays in the field.
        assert d.execute_script("return document.activeElement.dataset.key") == "codes-filter"
        d.switch_to.active_element.send_keys(Keys.ARROW_DOWN)
        assert d.execute_script("return document.activeElement.classList.contains('code-row')")
        d.switch_to.active_element.send_keys(Keys.ENTER)
        wait.until(lambda _: clipboard() in totp_valid("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", 8, 60, "sha256"))
        click_key("codes-filter")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: len(rows()) == 2)
    check("search, arrow keys and Enter copy without a mouse", search_and_keys)

    def command_palette():
        subprocess.run([sys.executable, str(HERE / "clip.py"), os.environ["DISPLAY"], "set", "something else", "1"], check=False)
        d.execute_script("showView('messages')")
        d.find_element(By.TAG_NAME, "body").send_keys(Keys.CONTROL, "k")
        box = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".palette input")))
        box.send_keys("copy code for git")
        text_shown("Copy code for GitHub")
        box.send_keys(Keys.ENTER)
        wait.until(lambda _: clipboard() in totp_valid("JBSWY3DPEHPK3PXP"))
    check("Ctrl+K copies a code from anywhere", command_palette)

    def phone_says_no():
        # With "Confirm on this phone" on, the page waits for the phone and says when it refused.
        d.execute_script("showView('codes')")
        Path(os.environ["FAKE_SCREEN_CONTROL"]).write_text("confirm-all deny")
        wait.until(lambda _: not Path(os.environ["FAKE_SCREEN_CONTROL"]).exists())
        # Codes asked for earlier stay until they run out; start from none.
        d.execute_script("codes.shown.clear(); loadCodes()")
        shown("codes-confirm-note")
        gh = [r for r in rows() if r[0] == "GitHub"][0]
        assert gh[1] in ("Ask for code", ""), gh
        shots("codes-confirm")
        click_key(f"code-{gh[2]}")
        text_shown("allowed on the phone")
        Path(os.environ["FAKE_SCREEN_CONTROL"]).write_text("confirm-all allow")
    check("the phone's no is shown", phone_says_no)
finally:
    d.quit()

if failures:
    print(f"{len(failures)} failed: {', '.join(failures)}")
    sys.exit(1)
print("PASSED: Codes setup, pairing, add with preview and duplicates, codes, copy, search, keys, Ctrl+K, phone's no")
