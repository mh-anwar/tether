"""Window smoke test over WebDriver. Run with testing/ui/wd.sh (it starts everything this needs).

Finds things by role and text, the way a person would, so layout changes don't break it.
"""

import os
import sys
import time
from pathlib import Path

from selenium import webdriver
from selenium.webdriver.common.action_chains import ActionChains
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait
from selenium.common.exceptions import ElementClickInterceptedException, StaleElementReferenceException

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
# The window redraws regions on every event, so a found element can go stale between steps.
wait = WebDriverWait(d, 20, ignored_exceptions=(StaleElementReferenceException, ElementClickInterceptedException))
failures = []


# WD_SHOTS=0 (CI, which keeps only logs) skips the steps that only take pictures for a person to look at.
SHOTS_WANTED = os.environ.get("WD_SHOTS", "1") != "0"


def check(name, fn):
    started = time.monotonic()
    try:
        fn()
        print(f"ok    {name} ({time.monotonic() - started:.1f} s)")
    except Exception as e:  # report every step, not just the first failure
        import traceback
        traceback.print_exc(limit=3)
        failures.append(name)
        print(f"FAIL  {name}: {type(e).__name__} {str(e).splitlines()[0] if str(e) else ''}")
        # What the window looked like and which phone it was on, for the log.
        try:
            shots = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
            shots.mkdir(parents=True, exist_ok=True)
            d.save_screenshot(str(shots / f"fail-{len(failures)}.png"))
            print("      window:", d.execute_script(
                "return JSON.stringify({view: state.view, device: state.deviceId, filter: state.filter,"
                " devices: state.devices.map((x) => [x.name, x.pair, x.connected])})"))
        except Exception as dump_error:  # the window may be gone; the failure above is what matters
            print("      no window state:", type(dump_error).__name__)
        # A dialog, menu or drawer a failed step left open would block every later step's clicks,
        # so close them and go back to Messages: one failure stays one failure.
        try:
            d.execute_script(
                "closeModal(); closeMenu(false);"
                " if (state.feedOpen) toggleFeed(false); showView('messages');")
        except Exception:
            pass


def button(text):
    return wait.until(EC.element_to_be_clickable(
        (By.XPATH, f"//button[normalize-space(.)='{text}' or .//span[normalize-space(.)='{text}']]")))


def click(text):
    # Find and click in one retried step: the button can be redrawn between the two.
    def go(_):
        button(text).click()
        return True
    wait.until(go)


def settings_tab(name):
    # Devices and Keyboard are tabs in Settings.
    click("Settings")
    wait.until(EC.element_to_be_clickable((By.XPATH, f"//*[@role='tab'][normalize-space(.)='{name}']"))).click()


def text_shown(text):
    # The element whose own text holds it, so hidden text elsewhere on the page doesn't count.
    wait.until(EC.visibility_of_element_located(
        (By.XPATH, f"//*[text()[contains(normalize-space(.), \"{text}\")]]")))


try:
    # Fresh isolated runs start with the incoming pairing request.
    import subprocess
    if not Path(os.environ["XDG_DATA_HOME"], "../phone/paired").resolve().exists():
        try:
            click("Accept")
        except Exception:
            pass
    check("window connects to the phone", lambda: text_shown("Connected"))
    check("conversations load", lambda: wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".threads > *")))

    def sidebar():
        # Seven pages in the sidebar; Contacts, Keyboard and Devices live in Messages, Calls and Settings.
        labels = d.execute_script("return [...document.querySelectorAll('.nav button .label:not(.count)')].map((e) => e.textContent)")
        assert labels == ["Messages", "Calls", "Apps", "Photos", "Files", "Codes", "Settings"], labels
        # The phone's status line says in words what its dot shows in colour.
        said = d.execute_script("return document.querySelector('.phone-card .status .sr-only').textContent")
        assert said.startswith("Connected") and "battery 82%" in said, said
    check("sidebar: short page list and the phone's status in words", sidebar)

    def notifications_drawer():
        # Closed at the start; the bell next to the phone's name opens it over any page.
        if d.execute_script("return state.feedOpen"):
            d.execute_script("toggleFeed()")
        shown = lambda: d.find_element(By.CSS_SELECTOR, ".feed").is_displayed()
        assert not shown()
        bell = lambda attr: d.execute_script("return document.querySelector('[data-key=bell]').getAttribute(arguments[0])", attr)
        count = d.execute_script("return Object.keys(state.notifications).length")
        assert bell("aria-label") == (f"Notifications, {count} new" if count else "Notifications"), bell("aria-label")
        assert bell("aria-expanded") == "false"
        # Keyboard: Enter opens it and focus goes in; Escape closes it and focus is back on the bell.
        d.execute_script("document.querySelector('[data-key=bell]').focus()")
        d.switch_to.active_element.send_keys(Keys.ENTER)
        wait.until(lambda _: shown())
        assert bell("aria-expanded") == "true"
        assert d.execute_script("return !!document.activeElement.closest('.feed')"), "focus didn't move into the drawer"
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not shown())
        assert d.switch_to.active_element.get_attribute("data-key") == "bell", "focus didn't return to the bell"
        # From another page: the close button, then a click outside, close it.
        d.execute_script("showView('settings')")
        d.find_element(By.CSS_SELECTOR, "[data-key=bell]").click()
        wait.until(lambda _: shown())
        d.find_element(By.CSS_SELECTOR, "[data-key=feed-close]").click()
        wait.until(lambda _: not shown())
        d.find_element(By.CSS_SELECTOR, "[data-key=bell]").click()
        wait.until(lambda _: shown())
        d.find_element(By.CSS_SELECTOR, ".settings-page h1").click()
        wait.until(lambda _: not shown())
        # One click on a page in the sidebar both closes the drawer and opens the page.
        d.find_element(By.CSS_SELECTOR, "[data-key=bell]").click()
        wait.until(lambda _: shown())
        d.find_element(By.CSS_SELECTOR, ".nav button[aria-label^='Messages']").click()
        wait.until(lambda _: not shown())
        assert d.execute_script("return state.view") == "messages"
        d.find_element(By.CSS_SELECTOR, "[data-key=bell]").click()  # later steps use the drawer
        wait.until(lambda _: shown())
    check("notifications drawer opens from the bell; Escape, close and a click outside close it", notifications_drawer)

    def phone_menu():
        # Ring, Ping and the rest are in the menu next to the phone's name, keyboard first.
        d.execute_script("document.querySelector('[data-key=phone-more]').focus()")
        d.switch_to.active_element.send_keys(Keys.ENTER)
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".msg-menu[role=menu]"))
        items = d.execute_script("return [...document.querySelectorAll('.msg-menu [role=menuitem]')].map((b) => b.textContent)")
        assert items[:2] == ["Ring my phone", "Ping my phone"], items
        focused = lambda: d.execute_script("const e = document.activeElement; return e.dataset.key || e.textContent.trim()")
        wait.until(lambda _: focused() == "Ring my phone")
        d.switch_to.active_element.send_keys(Keys.ARROW_DOWN)
        wait.until(lambda _: focused() == "Ping my phone")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".msg-menu"))
        assert focused() == "phone-more", f"focus didn't return to the menu button: {focused()}"
        d.switch_to.active_element.send_keys(Keys.ENTER)
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".msg-menu"))
        d.switch_to.active_element.send_keys(Keys.ARROW_DOWN, Keys.ENTER)
        text_shown("Ping sent")
    check("the phone's menu rings and pings, by keyboard", phone_menu)

    def column_widths():
        handle = d.find_element(By.CSS_SELECTOR, ".resizer[data-part=rail]")
        before = d.find_element(By.CSS_SELECTOR, ".rail").size["width"]
        ActionChains(d).click_and_hold(handle).move_by_offset(60, 0).release().perform()
        wait.until(lambda _: d.find_element(By.CSS_SELECTOR, ".rail").size["width"] >= before + 40)
        # Keyboard works too, and the width is kept for next time.
        handle.send_keys(Keys.ARROW_LEFT)
        assert "rail" in d.execute_script("return localStorage.getItem('tether.widths')")
        d.execute_script("resetWidths()")
        wait.until(lambda _: abs(d.find_element(By.CSS_SELECTOR, ".rail").size["width"] - before) <= 1)
    check("Columns resize by drag and keyboard, and reset", column_widths)

    def copy_screenshot():
        if not os.environ.get("FAKE_SFTP"):
            raise RuntimeError("no stand-in file server (FAKE_SFTP); run wd.sh once more")
        # Dragging a column edge in the step before was a click outside the drawer, which closes it.
        d.execute_script("if (!state.feedOpen) toggleFeed()")
        card = wait.until(EC.visibility_of_element_located(
            (By.CSS_SELECTOR, "article.note-card[aria-label*='Screenshot saved']")))
        # A card's buttons show on hover or focus.
        ActionChains(d).move_to_element(card).perform()
        card.find_element(By.XPATH, ".//button[normalize-space(.)='Copy']").click()
        text_shown("Screenshot copied")
    check("screenshot notification copies the picture", copy_screenshot)

    def photos_page():
        click("Photos")
        wait.until(lambda _: len(d.find_elements(By.CSS_SELECTOR, ".photo-tile img")) == 5)
        d.find_element(By.XPATH, "//button[@role='tab'][contains(., 'Screenshots')]").click()
        wait.until(lambda _: len(d.find_elements(By.CSS_SELECTOR, ".photo-tile img")) == 2)
        tiles = d.find_elements(By.CSS_SELECTOR, ".photo-tile")
        names = [tile.get_attribute("aria-label") for tile in tiles]
        tiles[0].click()

        def picture(index):
            wait.until(lambda _: d.execute_script("return document.querySelector('.viewer-body img')?.alt") == names[index])

        picture(0)
        d.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        picture(1)
        d.switch_to.active_element.send_keys(Keys.ARROW_LEFT)
        picture(0)
        click("Save to Downloads")
        text_shown("Saved to")
        d.find_element(By.CSS_SELECTOR, ".viewer button[aria-label='Close']").click()
    check("Photos page shows the phone's pictures and saves one", photos_page)

    def files_page():
        click("Files")
        wait.until(lambda _: not d.execute_script("return files.loading"))
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".storage-roots button"))).click()
        wait.until(EC.element_to_be_clickable((By.XPATH, "//button[@class='file-name' and text()='DCIM']"))).click()
        wait.until(EC.element_to_be_clickable((By.XPATH, "//button[@class='file-name' and text()='Camera']"))).click()
        wait.until(lambda _: len(d.find_elements(By.CSS_SELECTOR, ".file-row")) == 6)
        click("New folder")
        d.switch_to.active_element.send_keys("Window test", Keys.ENTER)
        wait.until(EC.element_to_be_clickable((By.XPATH, "//button[@class='file-name' and text()='Window test']")))
        row = d.find_element(By.XPATH, "//article[contains(@class,'file-row')][.//button[text()='Window test']]")
        row.find_element(By.XPATH, ".//button[text()='Rename']").click()
        field = d.switch_to.active_element
        field.send_keys(Keys.CONTROL, "a")
        field.send_keys("Renamed folder", Keys.ENTER)
        wait.until(EC.element_to_be_clickable((By.XPATH, "//button[@class='file-name' and text()='Renamed folder']")))
        row = d.find_element(By.XPATH, "//article[contains(@class,'file-row')][.//button[text()='Renamed folder']]")
        row.find_element(By.XPATH, ".//button[text()='Delete']").click()
        d.find_element(By.CSS_SELECTOR, "dialog .danger").click()
        wait.until(lambda _: not d.find_elements(By.XPATH, "//button[text()='Renamed folder']"))
        upload = Path(os.environ["XDG_DATA_HOME"], "upload test.txt")
        upload.write_text("Uploaded from the computer")
        d.execute_script("uploadFile(arguments[0])", str(upload))
        item = wait.until(EC.element_to_be_clickable((By.XPATH, "//button[@class='file-name' and text()='upload test.txt']")))
        row = item.find_element(By.XPATH, "ancestor::article")
        row.find_element(By.XPATH, ".//button[text()='Save']").click()
        wait.until(lambda _: Path(os.environ["XDG_DATA_HOME"], "../dl/upload test.txt").resolve().exists())
        row.find_element(By.XPATH, ".//button[text()='Delete']").click()
        d.find_element(By.CSS_SELECTOR, "dialog .danger").click()
        wait.until(lambda _: not d.find_elements(By.XPATH, "//button[text()='upload test.txt']"))
    check("Files browse, create, rename, upload, save, delete", files_page)

    def contacts_page():
        # No sidebar entry: Contacts opens from Calls and from a new message.
        d.execute_script("showView('calls')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=calls-contacts]"))).click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".contact-card")))
        d.execute_script("showView('messages')")
        d.find_element(By.CSS_SELECTOR, ".list-head button[aria-label='New message']").click()
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=all-contacts]"))).click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".contact-card")))
        name = d.find_element(By.CSS_SELECTOR, ".contact-card h2").text
        d.find_element(By.CSS_SELECTOR, "[aria-label='Search contacts']").send_keys(name)
        # The card's own button: rows in the conversation list say "Text" too.
        wait.until(EC.element_to_be_clickable((By.XPATH, "//*[contains(@class,'contact-card')]//button[normalize-space(.)='Text']"))).click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".composer textarea")))
        assert d.execute_script("return state.newTo.length") == 1
    check("Contacts search and Text starts a conversation", contacts_page)

    def keyboard_page():
        settings_tab("Keyboard")
        text_shown("Pick KDE Connect Remote Keyboard")
        box = d.find_element(By.ID, "keyboard-box")
        box.send_keys("Hello", Keys.ARROW_LEFT, Keys.BACKSPACE, Keys.ENTER)
        text_shown("Received by your phone")
        log = Path(os.environ["FAKE_MOUSEPAD_LOG"])
        import json
        wait.until(lambda _: log.exists() and len(log.read_text().splitlines()) >= 8)
        packets = [json.loads(line) for line in log.read_text().splitlines()]
        assert any(p.get("key") == "H" for p in packets)
        assert any(p.get("specialKey") == 4 for p in packets)
        assert any(p.get("specialKey") == 12 for p in packets)
    check("Keyboard streams text and special keys with acknowledgements", keyboard_page)

    def device_card():
        settings_tab("Devices")
        text_shown("Battery 82%")
        text_shown("5G signal")
        assert d.find_elements(By.XPATH, "//button[text()='Forget phone']")
    check("Devices page shows battery, signal and forget", device_card)

    def readiness_checklist():
        settings_tab("Devices")
        text_shown("Phone features")
        # The full list is folded away; only what needs doing shows at first.
        assert not d.find_element(By.CSS_SELECTOR, ".readiness-list").is_displayed()
        d.find_element(By.CSS_SELECTOR, ".all-features summary").click()
        text_shown("needs its switch on")
        text_shown("Battery > Unrestricted")
        rows = d.find_elements(By.CSS_SELECTOR, ".readiness-list li")
        assert len(rows) == 17
        # Read in one script call each: a held element goes stale when the list is redrawn.
        feature = lambda f: d.execute_script(
            "const e = document.querySelector('.readiness-list [data-feature=' + arguments[0] + ']');"
            "return e ? { text: e.textContent, svg: !!e.querySelector('svg') } : null", f)
        texts = wait.until(lambda _: feature("texts"))
        if "kdeconnect.sms.messages" in os.environ.get("FAKE_PHONE_OMIT_CAPABILITIES", ""):
            assert "Not on this phone" in texts["text"]
        else:
            # The stand-in phone has sent conversations, so texts are proven to work.
            assert "Working" in texts["text"]
            # The stand-in phone also reported its battery, so that must not wait.
            assert "Working" in feature("battery")["text"]
            assert "Texts" in d.execute_script("return document.querySelector('.feature-chips').textContent")
        assert texts["svg"]
        # With nothing received yet, each page points at the right switch on the phone.
        d.execute_script("window.savedContacts = state.contacts; window.savedThreads = state.threads; window.savedKeyboard = state.keyboardActive; state.threads = new Map(); state.keyboardActive = false; renderList()")
        try:
            for view, feature in [("messages", "Send SMS"), ("contacts", "Contacts Synchronizer"), ("keyboard", "Keyboard receiver")]:
                d.execute_script("showView(arguments[0])", view)
                if view == "contacts":
                    d.execute_script("state.contacts = []; contactsQuery = ''; renderTools()")
                text_shown(feature)
            d.execute_script("window.clickSftp = device().readiness.find(f => f.id === 'sftp'); clickSftp.ready = false; showView('files')")
            text_shown("does not have this")
        finally:
            d.execute_script("clickSftp.ready = true; state.keyboardActive = savedKeyboard; state.threads = savedThreads; state.contacts = savedContacts; showView('devices')")
    check("phone capability checklist and shared setup hints", readiness_checklist)

    def screenshots():
        # The window's own pixels (no desktop around it); $TETHER_SHOTS picks the folder.
        output = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
        output.mkdir(parents=True, exist_ok=True)
        d.execute_script("contactsQuery = ''; state.selected = 1; document.querySelectorAll('.toast').forEach((t) => t.remove())")
        d.set_window_size(1280, 800)
        views = [("messages", "messages"), ("calls", "calls-page"), ("files", "files-page"), ("contacts", "contacts-page"), ("keyboard", "keyboard"),
                 ("devices", "device-card"), ("photos", "photos-page"), ("settings", "settings-page")]
        for theme in ["light", "dark"]:
            d.execute_script("document.documentElement.dataset.theme = arguments[0]", theme)
            for view, name in views:
                d.execute_script("showView(arguments[0])", view)
                wait.until(lambda _: d.execute_script("return state.view !== 'files' || !files.loading"))
                # Park the pointer on the page title so no nav item shows its hover colour.
                # A redraw can replace the title between finding it and moving there; then skip it.
                try:
                    visible = [t for t in d.find_elements(By.CSS_SELECTOR, "h1") if t.is_displayed()]
                    if visible:
                        ActionChains(d).move_to_element(visible[0]).perform()
                except StaleElementReferenceException:
                    pass
                if view == "photos":
                    __import__("time").sleep(3)  # previews arrive a few at a time
                d.save_screenshot(str(output / f"{name}{'-dark' if theme == 'dark' else ''}.png"))
                if view == "devices":
                    d.save_screenshot(str(output / ("readiness-dark.png" if theme == "dark" else "readiness.png")))
            # The notifications drawer over Messages: cards without hover show no empty action row.
            d.execute_script("showView('messages'); if (!state.feedOpen) toggleFeed(false)")
            wait.until(lambda _: d.execute_script("return state.feedOpen"))
            d.save_screenshot(str(output / f"notifications{'-dark' if theme == 'dark' else ''}.png"))
            d.execute_script("toggleFeed(false)")
        d.execute_script("delete document.documentElement.dataset.theme")
        d.set_window_size(1200, 780)
    if SHOTS_WANTED:
        check("light and dark screenshots of each page", screenshots)

    def narrow_layouts():
        output = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
        output.mkdir(parents=True, exist_ok=True)
        try:
            for width in [720, 1000]:
                d.set_window_size(width, 780)
                for view, name in [("messages", "narrow"), ("files", "narrow-files"), ("devices", "narrow-devices")]:
                    d.execute_script("showView(arguments[0])", view)
                    wait.until(lambda _: d.execute_script("return state.view !== 'files' || !files.loading"))
                    assert d.execute_script("return document.documentElement.scrollWidth <= innerWidth"), (view, width)
                    if SHOTS_WANTED:
                        d.save_screenshot(str(output / f"{name}-{width}.png"))
        finally:
            d.set_window_size(1200, 780)
    check("narrow windows don't scroll sideways", narrow_layouts)

    def apps_page():
        click("Apps")
        text_shown("phone's apps")
        # The Tether app on the phone comes first; wireless debugging is the advanced way.
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=screen-use-adb]"))).click()
        wait.until(EC.invisibility_of_element_located((By.CSS_SELECTOR, "[data-key=screen-setup]")))
    check("Apps page opens", apps_page)

    def code_form():
        Path(os.environ["FAKE_APPS_DIR"], "codeopen").touch()
        click("Pair with a code instead")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=apps-code]")))
        text_shown("Wi-Fi pairing code")
    check("code pairing form shows", code_form)

    def pair_for_apps():
        wait.until(lambda _: d.execute_script("return apps.status?.pairingAddr"))
        d.find_element(By.CSS_SELECTOR, "[data-key=apps-code]").send_keys("123456")
        click("Pair")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".app-tile")))
    check("pairing reaches the app grid", pair_for_apps)

    def reconnect_without_announcements():
        fake = Path(os.environ["FAKE_APPS_DIR"])
        # The connection port is remembered only after adb reports the phone online.
        saved = Path(os.environ["XDG_DATA_HOME"], "tether/apps-connect-address")
        wait.until(lambda _: saved.exists())
        (fake / "hideconnect").touch()
        (fake / "connected").unlink()
        # Poll now rather than waiting for the app grid's ten-second interval.
        d.execute_script("pollApps()")
        wait.until(lambda _: (fake / "connected").exists())
        wait.until(lambda _: d.execute_script("return !!apps.status?.device"))
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".app-tile")))
    check("paired phone reconnects without mDNS announcements", reconnect_without_announcements)

    def app_window_open_and_close():
        fake = Path(os.environ["FAKE_APPS_DIR"])
        calc = "com.sec.android.app.popupcalculator"
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, f"[data-key='app-{calc}']"))).click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, f"[data-key='close-{calc}']")))
        text_shown("Open now")
        # A second click doesn't start a second window.
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, f"[data-key='app-{calc}']"))).click()
        text_shown("already open")
        assert (fake / "calls.log").read_text().count(f"--start-app={calc}") == 1
        click_key = lambda _: d.find_element(By.CSS_SELECTOR, f"[data-key='close-{calc}']").click() or True
        wait.until(click_key)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "[data-key=apps-open-windows]"))
    check("an app opens once in its own window and closes from the Apps page", app_window_open_and_close)

    def store_screenshots():
        # The pictures in the store listing (docs/screenshots/store/, the metainfo): light theme, 1280x800,
        # the stand-in phone only. Only when $STORE_SHOTS names the folder to write them to.
        out = os.environ.get("STORE_SHOTS")
        if not out:
            return
        out = Path(out)
        before = d.execute_script("return state.view")
        d.set_window_size(1280, 800)
        d.execute_script("document.documentElement.dataset.theme = 'light'; document.querySelectorAll('.toast').forEach((t) => t.remove())")
        try:
            d.execute_script("showView('messages'); if (!state.feedOpen) toggleFeed();"
                             "const m = heads().find((m) => threadTitle(m.addresses) === 'Maya Chen') || heads()[0]; selectThread(m.thread_id);"
                             "document.activeElement.blur()")
            time.sleep(2)  # pictures in the conversation arrive from the phone
            d.save_screenshot(str(out / "messages.png"))
            d.execute_script("showView('apps'); document.activeElement.blur()")
            wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".app-tile")))
            time.sleep(1)
            d.save_screenshot(str(out / "apps.png"))
            d.execute_script("showView('devices')")
            text_shown("Phone features")
            d.save_screenshot(str(out / "devices.png"))
            # A week of calls with the stand-in phone's contacts; real ones come from the phone and Bluetooth.
            d.execute_script("""
              const c = state.contacts, day = 864e5, now = Date.now();
              const at = (daysAgo, h, m) => { const t = new Date(now - daysAgo * day); t.setHours(h, m, 0, 0); return Math.min(t.getTime(), now - 60e3); };
              const rec = (i, kind, a, duration) => ({ kind, number: c[i % c.length].number, name: c[i % c.length].name, at: a, duration });
              onCallLog([rec(0, 'missed', at(0, 17, 2), 0), rec(1, 'outgoing', at(0, 12, 15), 754), rec(2, 'incoming', at(0, 9, 41), 92),
                { kind: 'missed', number: '18005550199', name: null, at: at(1, 19, 5), duration: 0 }, rec(3, 'outgoing', at(2, 14, 30), 1820),
                rec(4, 'incoming', at(3, 10, 2), 301), rec(5, 'declined', at(4, 16, 44), 0), rec(1, 'incoming', at(6, 19, 20), 2410)]);
              showView('calls'); callPage.seen = now; setDial(''); document.activeElement.blur();""")
            d.save_screenshot(str(out / "calls.png"))
        finally:
            # Back where the next check expects to be (the Apps page polls the stand-in adb).
            d.execute_script("delete document.documentElement.dataset.theme; state.callLog = []; showView(arguments[0])", before)
            d.set_window_size(1200, 780)
    check("store screenshots", store_screenshots)

    def old_android_note():
        fake = Path(os.environ["FAKE_APPS_DIR"])
        (fake / "sdk").write_text("28")
        (fake / "connected").unlink()
        d.execute_script("pollApps()")
        wait.until(lambda _: d.execute_script("return !apps.status?.device"))
        wait.until(lambda _: (fake / "connected").exists())
        d.execute_script("pollApps()")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=apps-shared-note]")))
        text_shown("Android 9")
        (fake / "sdk").unlink()
    check("Android 9 phones get a plain note, not app windows", old_android_note)

    def palette():
        d.find_element(By.TAG_NAME, "body").send_keys(Keys.CONTROL, "k")
        wait.until(EC.visibility_of_element_located((By.XPATH, "//*[contains(@class, 'palette')]//*[normalize-space(.)='Check for updates']")))
        # A combobox for screen readers: the highlighted option follows the arrow keys.
        field = d.switch_to.active_element
        assert field.get_attribute("role") == "combobox"
        assert field.get_attribute("aria-activedescendant") == "palette-opt-0"
        field.send_keys(Keys.ARROW_DOWN)
        second = d.find_element(By.ID, "palette-opt-1")
        assert field.get_attribute("aria-activedescendant") == "palette-opt-1"
        assert second.get_attribute("aria-selected") == "true"
        field.send_keys("zzzz no such command")
        wait.until(lambda _: d.find_element(By.CSS_SELECTOR, ".palette [role='status']").get_attribute("textContent") == "No matches")
        assert field.get_attribute("aria-activedescendant") is None
        field.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".palette-backdrop"))
    check("Ctrl+K offers Check for updates, as a combobox", palette)

    def shots_dir():
        output = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
        output.mkdir(parents=True, exist_ok=True)
        return output

    def schedule_text():
        import json
        d.execute_script("showView('messages')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".threads .thread-item"))).click()
        box = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".composer textarea")))
        box.send_keys("Scheduled from the window test")
        d.find_element(By.CSS_SELECTOR, "button[aria-label='Send later']").click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".schedule-dialog .later-choice")))
        if SHOTS_WANTED:
            d.save_screenshot(str(shots_dir() / "schedule-dialog.png"))
        # Two hours ahead by the custom field, set the way the page reads it.
        d.execute_script(
            "const f = document.getElementById('later-at');"
            "f.value = localInputValue(Date.now() + 2 * 3600e3);")
        d.find_element(By.XPATH, "//form[contains(@class,'schedule-dialog')]//button[normalize-space(.)='Schedule']").click()
        row = wait.until(EC.visibility_of_element_located(
            (By.XPATH, "//div[contains(@class,'scheduled')][.//div[text()='Scheduled from the window test']]")))
        assert "Sends today" in row.text or "Sends tomorrow" in row.text, row.text
        assert box.get_attribute("value") == "", "composer not cleared"
        saved = Path(os.environ["XDG_DATA_HOME"], "tether/scheduled.json")
        items = json.loads(saved.read_text())
        assert [i["body"] for i in items] == ["Scheduled from the window test"], items
        if SHOTS_WANTED:
            d.save_screenshot(str(shots_dir() / "schedule-thread.png"))
        # A text due while the phone can't take it shows it is waiting, then Cancel removes it.
        row.find_element(By.XPATH, ".//button[text()='Cancel']").click()
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".bubble-row.scheduled"))
        wait.until(lambda _: json.loads(saved.read_text()) == [])
        # How a due text looks while the phone is away (drawn only, the service isn't asked).
        d.execute_script(
            "scheduled.items = [{ id: 'look', device: state.deviceId, thread_id: state.selected, addresses: [],"
            " body: 'Waiting look', at: Date.now() - 60e3, state: 'scheduled', waiting: true }]; invalidate('thread')")
        text_shown("Waiting for your phone")
        if SHOTS_WANTED:
            d.save_screenshot(str(shots_dir() / "schedule-waiting.png"))
        # Changing a text whose time has passed offers "Now", and the time field doesn't start
        # before its own minimum (Save could never succeed then).
        d.find_element(By.XPATH, "//div[contains(@class,'scheduled')]//button[text()='Edit']").click()
        wait.until(EC.visibility_of_element_located(
            (By.XPATH, "//form[contains(@class,'schedule-dialog')]//button[.//b[text()='Now']]")))
        assert d.execute_script("return document.getElementById('later-at').checkValidity()"), \
            "the time field starts in the past"
        d.find_element(By.XPATH, "//form[contains(@class,'schedule-dialog')]//button[normalize-space(.)='Cancel']").click()
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".schedule-dialog"))
        d.execute_script("scheduled.items = []; invalidate('thread')")
    check("schedule a text, see it in the thread, cancel it", schedule_text)

    def scheduled_text_sends():
        # Due in a moment: the service sends it through the phone, which echoes it into the thread.
        d.execute_script(
            "const t = state.selected; const a = threadMessages(t)[0].addresses.map((x) => x.address);"
            "return api('schedule_add', { device: state.deviceId, thread_id: t, addresses: a,"
            " body: 'Sent later by the window test', at: Date.now() })")
        WebDriverWait(d, 30, ignored_exceptions=(StaleElementReferenceException,)).until(lambda _: d.execute_script(
            "return threadMessages(state.selected).some((m) => m.type === 2 && m.body === 'Sent later by the window test')"
            " && !scheduled.items.length"))
    check("a due scheduled text is sent once", scheduled_text_sends)

    def retry_contacts():
        # Start at a failed request, then use the real service to recover.
        d.execute_script(
            "contactsState = 'error'; contactsError = 'Contacts unavailable'; showView('contacts')")
        try:
            text_shown("Contacts unavailable")
            click("Try again")
            wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".contact-card.person")))
            assert d.execute_script("return contactsState") == "ready"
        finally:
            d.execute_script("showView('messages')")
    check("retry loads contacts without changing conversations", retry_contacts)

    def scheduled_new_recipient():
        # With no thread yet, two texts for the same number must be individually reachable.
        d.execute_script(
            "return Promise.all(['First note', 'Second note'].map((body, i) => api('schedule_add', {"
            " device: state.deviceId, thread_id: null, addresses: ['+12025550172'],"
            " body, at: Date.now() + (i + 2) * 3600e3 })))")
        rows = ".threads .scheduled-item"
        wait.until(lambda _: len(d.find_elements(By.CSS_SELECTOR, rows)) == 2)
        # A matching suffix alone must not move these texts to another recipient's thread.
        assert d.execute_script("""
            const other = [{addresses: [{address: '+13025550172'}]}];
            const contacts = state.contacts;
            try {
                state.contacts = [{number: '13025550172', name: 'Different recipient'}];
                return scheduledNodes(90172, other).length === 0
                    && scheduledRows('')[0].querySelector('.who').textContent === '(202) 555-0172'
                    && !sameAddrs(['Dispatch'], ['Support'])
                    && sameAddrs(['+12025550172'], [{address: '(202) 555-0172'}]);
            } finally {
                state.contacts = contacts;
            }
        """)
        if SHOTS_WANTED:
            d.save_screenshot(str(shots_dir() / "scheduled-new.png"))

        def edit(body):
            wait.until(EC.element_to_be_clickable(
                (By.XPATH, f"//button[contains(@class, 'scheduled-item')][.//div[text()='{body}']]"))).click()
            field = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".schedule-dialog textarea")))
            assert field.get_attribute("value") == body
            return field

        field = edit("First note")
        field.clear()
        field.send_keys("Changed note")
        d.find_element(By.CSS_SELECTOR, ".schedule-dialog [type=submit]").click()
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".schedule-dialog"))
        # The scheduled rows must also survive the inbox's empty/loading state.
        d.execute_script("window.beforeEmptyInbox = state.threads; state.threads = new Map(); headsCache = null; renderList()")
        try:
            for left, body in enumerate(["Changed note", "Second note"]):
                edit(body)
                click("Cancel scheduled text")
                wait.until(lambda _: len(d.find_elements(By.CSS_SELECTOR, rows)) == 1 - left)
            assert d.execute_script("return api('scheduled_list')") == []
        finally:
            d.execute_script("state.threads = window.beforeEmptyInbox; delete window.beforeEmptyInbox; headsCache = null; renderList()")
    check("edit and cancel each scheduled text for a new recipient", scheduled_new_recipient)

    def media_seek():
        d.execute_script(
            "state.media = {example: {name: 'example', title: 'First track', length_ms: 120000,"
            " position_ms: 60000, can_seek: true}}; mediaOpen = true; renderRail()")
        slider = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=media-seek]")))
        try:
            ActionChains(d).click_and_hold(slider).perform()
            # Other updates also rerender the sidebar during a drag.
            assert d.execute_script(
                "const p = {...activePlayer(), title: 'New track'};"
                "onEvent({event:'update', device_id:state.deviceId, update:{kind:'media', players:[p]}});"
                "renderRail(); return arguments[0] === document.querySelector('[data-key=media-seek]')", slider)
            ActionChains(d).release().perform()
            text_shown("New track")
        finally:
            ActionChains(d).reset_actions()
            d.execute_script("mediaOpen = false; state.media = {}; renderRail()")
    check("the media slider stays under the pointer until released", media_seek)

    def picture_message():
        # The native file picker can't be driven, so attach the way a drop or the picker ends:
        # attachFiles(paths). The fake phone echoes the MMS back with the picture.
        photo = Path(__file__).resolve().parents[2] / "testing/fake-art/photo-dog.jpg"
        d.execute_script("showView('messages')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".threads .thread-item"))).click()
        box = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".composer textarea")))
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "button[aria-label='Add a picture']")))
        d.execute_script("attachFiles(arguments[0])", [str(photo)])
        chip = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".file-chip[data-state=ready]")))
        assert chip.find_elements(By.CSS_SELECTOR, "img"), "no preview on the attached picture"
        if SHOTS_WANTED:
            d.save_screenshot(str(shots_dir() / "mms-attached.png"))
        # Removing it by keyboard leaves nothing attached.
        chip.find_element(By.CSS_SELECTOR, "button[aria-label^='Remove']").send_keys(Keys.ENTER)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".file-chip"))
        # Something that can't go in an MMS is refused with the reason, not attached.
        notes = shots_dir() / "notes.txt"
        notes.write_text("plain words")
        d.execute_script("attachFiles(arguments[0])", [str(notes)])
        text_shown("can't go in a picture message")
        assert not d.find_elements(By.CSS_SELECTOR, ".file-chip"), "unsupported file was attached"
        d.execute_script("attachFiles(arguments[0])", [str(photo)])
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".file-chip[data-state=ready]")))
        box.send_keys("Picture from the window test", Keys.ENTER)
        assert not d.find_elements(By.CSS_SELECTOR, ".file-chip"), "attachment not cleared after sending"
        WebDriverWait(d, 30, ignored_exceptions=(StaleElementReferenceException,)).until(lambda _: d.execute_script(
            "return threadMessages(state.selected).some((m) => m.type === 2 && m.body === 'Picture from the window test'"
            " && m.attachments && m.attachments.length) && !state.pending.length"))
        row = wait.until(EC.visibility_of_element_located(
            (By.XPATH, "//div[contains(@class,'bubble-row') and contains(@class,'out')]"
                       "[.//div[text()='Picture from the window test']]")))
        wait.until(lambda _: row.find_elements(By.CSS_SELECTOR, ".attachments .attach img"))
        if SHOTS_WANTED:
            d.save_screenshot(str(shots_dir() / "mms-sent.png"))
    check("send a picture message and see it come back", picture_message)

    def notification_icons():
        # The fake phone sends WhatsApp's and Spotify's icons as payloads; other apps keep a letter.
        # Cards are only drawn while the drawer is open.
        d.execute_script("if (!state.feedOpen) toggleFeed(false);")
        try:
            wait.until(lambda _: d.execute_script(
                "return [...document.querySelectorAll('.note-card .app-row img.app-icon-img')]"
                ".some((i) => i.complete && i.naturalWidth > 0)"))
        except Exception:
            # Say which side lost the icon: the window's copy or the service's.
            print("      window icons:", d.execute_script(
                "return JSON.stringify(Object.values(state.notifications).map((n) => [n.app, n.icon_hash, n.icon_path]))"))
            print("      service icons:", d.execute_async_script(
                "const done = arguments[arguments.length - 1];"
                "api('device_data', { device: state.deviceId }).then((x) => done(JSON.stringify("
                "Object.values(x.notifications).map((n) => [n.app, n.icon_hash, n.icon_path]))));"))
            raise
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".note-card .app-row .app-badge"))
        # An icon file that has gone (pruned cache) turns back into the letter.
        app = d.execute_script(
            "const n = Object.values(state.notifications).find((n) => n.icon_path);"
            "n.icon_path = '/nonexistent/icon.png'; invalidate('feed'); return n.app;")
        wait.until(lambda _: d.find_elements(
            By.XPATH, f"//article[contains(@class,'note-card')][starts-with(@aria-label, \"{app}:\")]"
                      "//span[contains(@class,'app-badge')]"))
        d.execute_script("if (state.feedOpen) toggleFeed(false);")
    check("notifications show app icons, letters otherwise", notification_icons)

    def take_photo():
        import json
        # The stand-in phone answers at once, so the waiting text can be gone before a poll sees it:
        # record it the moment the viewer shows it.
        d.execute_script(
            "window.photoWaitShown = false; const root = document.querySelector('#palette-root');"
            "new MutationObserver((_, o) => { const p = root.querySelector('.viewer-body p');"
            " if (p && p.textContent.startsWith('Take the photo on ')) { window.photoWaitShown = true; o.disconnect(); } })"
            ".observe(root, { childList: true, subtree: true });")
        d.find_element(By.TAG_NAME, "body").send_keys(Keys.CONTROL, "k")
        d.switch_to.active_element.send_keys("photo")
        wait.until(EC.element_to_be_clickable(
            (By.XPATH, "//*[contains(@class, 'palette')]//*[normalize-space(.)='Take a photo']"))).click()
        wait.until(lambda _: d.execute_script("return window.photoWaitShown"))
        wait.until(lambda _: d.execute_script(
            "const i = document.querySelector('.viewer img'); return !!(i && i.complete && i.naturalWidth > 0)"))
        # The drawer's received-files row has the same button; take the viewer's.
        wait.until(EC.element_to_be_clickable((By.XPATH, "//*[contains(@class,'viewer')]//button[normalize-space(.)='Show in folder']")))
        cfg = json.loads(Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json").read_text())
        assert list(Path(cfg["downloads_dir"]).glob("IMG_20261116_101500*.jpg")), "photo not in Downloads"
        # Its download row in the notifications column finishes too.
        wait.until(lambda _: d.execute_script(
            "return state.transfers.some((t) => t.name.startsWith('IMG_20261116_101500') && t.path)"))
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".viewer"))
        d.execute_script("showView('photos')")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=photos-camera]")))
        d.execute_script("showView('messages')")
    check("Take a photo shows the phone's picture and saves it", take_photo)

    def settings_page():
        click("Settings")
        # Tabs: arrow keys move between them, and each shows its own settings.
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=general]"))).click()
        # Picking a tab redraws the page, so find it again before typing.
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=general]"))).send_keys(Keys.ARROW_RIGHT)
        # Devices comes right after General.
        wait.until(lambda _: d.find_element(By.CSS_SELECTOR, "[data-tab=devices]").get_attribute("aria-selected") == "true")
        assert d.find_element(By.CSS_SELECTOR, "[data-tab=devices]") == d.switch_to.active_element
        d.switch_to.active_element.send_keys(Keys.ARROW_RIGHT)
        wait.until(lambda _: d.find_element(By.CSS_SELECTOR, "[data-tab=notifications]").get_attribute("aria-selected") == "true")
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=set-mirror_notifications]")))
        assert d.find_element(By.CSS_SELECTOR, "[data-tab=notifications]") == d.switch_to.active_element
        d.find_element(By.CSS_SELECTOR, "[data-tab=general]").click()
        wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=quit-tether]")))
        box = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=set-auto_update]")))
        was = box.is_selected()
        box.click()
        text_shown("Saved")
        cfg = Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json")
        wait.until(lambda _: f'"auto_update": {str(not was).lower()}' in cfg.read_text())
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=set-auto_update]"))).click()
        wait.until(lambda _: f'"auto_update": {str(was).lower()}' in cfg.read_text())
    check("Settings page saves a switch", settings_page)

    def quiet_mode():
        click("Settings")
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[role=tab][data-tab=notifications]"))).click()
        box = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=set-quiet_mode]")))
        assert not box.is_selected(), "quiet mode is off by default"
        box.click()
        cfg = Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json")
        wait.until(lambda _: '"quiet_mode": true' in cfg.read_text())
        interval = wait.until(EC.element_to_be_clickable((By.ID, "quiet-interval")))
        d.execute_script("arguments[0].value = '120'; arguments[0].dispatchEvent(new Event('change'))", interval)
        wait.until(lambda _: '"quiet_interval": 120' in cfg.read_text())
        if SHOTS_WANTED:
            d.execute_script("document.getElementById('quiet-interval').scrollIntoView({block: 'center'})")
            d.save_screenshot(str(shots_dir() / "settings-quiet-mode.png"))
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=set-quiet_mode]"))).click()
        wait.until(lambda _: '"quiet_mode": false' in cfg.read_text())
        wait.until(lambda _: not d.find_elements(By.ID, "quiet-interval"))
    check("quiet mode switch and summary interval save", quiet_mode)

    def commands_editor():
        import json
        click("Settings")
        click("Phone access")
        form = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=command-new]")))
        form.find_element(By.CSS_SELECTOR, "[aria-label='Command name']").send_keys("Test command")
        form.find_element(By.CSS_SELECTOR, "[aria-label='Shell command']").send_keys("true")
        # The button can sit right on the page's bottom edge, where WebKit counts it as covered.
        d.execute_script("arguments[0].scrollIntoView({block: 'center'})", form.find_element(By.XPATH, ".//button[normalize-space(.)='Add command']"))
        click("Add command")
        cfg = Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json")
        wait.until(lambda _: any(c["name"] == "Test command" for c in json.loads(cfg.read_text()).get("commands", [])))
        saved = wait.until(EC.visibility_of_element_located((By.XPATH, "//form[.//b[text()='Test command']]")))
        shell = saved.find_element(By.CSS_SELECTOR, "[aria-label='Shell command']")
        shell.clear()
        shell.send_keys("printf test")
        saved.find_element(By.XPATH, ".//button[text()='Save command']").click()
        wait.until(lambda _: any(c["command"] == "printf test" for c in json.loads(cfg.read_text()).get("commands", [])))
        # Saving re-renders Settings once the reply arrives, which can replace the form between finding
        # the button and clicking it; find it again then.
        # A click on a form that is being replaced is lost without an error, so click until it lands.
        remove = (By.XPATH, "//form[.//b[text()='Test command']]//button[text()='Remove command']")
        gone = lambda: not any(c["name"] == "Test command" for c in json.loads(cfg.read_text()).get("commands", []))
        for _ in range(5):
            try:
                wait.until(EC.element_to_be_clickable(remove)).click()
            except StaleElementReferenceException:
                pass
            for _ in range(20):
                if gone():
                    break
                time.sleep(0.1)
            if gone():
                break
        assert gone(), "Remove command didn't save"
    check("Commands editor adds, edits and removes", commands_editor)

    def unlock_switch():
        # "Your phone can unlock this computer": on by default (owner's decision, 2026-12-12), and
        # it waits on "Lock the screen". Settings redraws after each save, so look it up each time.
        import json
        click("Settings")
        click("Phone access")
        state = "const e = document.querySelector('[data-key=set-allow_unlock]'); return e && !settings.saving && [e.checked, e.disabled]"
        wait.until(lambda _: d.execute_script(state) == [True, False])
        if SHOTS_WANTED:
            d.execute_script("document.querySelector('[data-key=set-allow_unlock]').scrollIntoView({block: 'center'})")
            d.save_screenshot(str(shots_dir() / "settings-lock.png"))
        cfg = Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json")
        d.execute_script("saveSettings({ allow_lock: false })")
        wait.until(lambda _: json.loads(cfg.read_text()).get("allow_lock") is False)
        wait.until(lambda _: d.execute_script(state) == [True, True])
        d.execute_script("saveSettings({ allow_lock: true })")
        wait.until(lambda _: d.execute_script(state) == [True, False])
    check("Unlock from the phone is on and waits on Lock the screen", unlock_switch)

    def tray_note():
        # wd.sh runs the service as on GNOME with no tray; Settings explains once, until closed.
        import json
        click("Settings")
        click("General")
        d.execute_script("return api('settings_set', { tray_note_dismissed: false }).then(() => loadSettings())")
        note = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "[data-key=tray-note]")))
        assert "extensions.gnome.org/extension/615" in note.text, note.text
        assert note.find_element(By.CSS_SELECTOR, "[data-key=tray-extension]").is_enabled()
        if SHOTS_WANTED:
            output = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
            output.mkdir(parents=True, exist_ok=True)
            d.save_screenshot(str(output / "settings-tray-note.png"))

        # Toasts from earlier steps can sit over the button for a moment; retry until they go.
        def close(_):
            close_button = d.find_element(By.CSS_SELECTOR, "[data-key=tray-note-close]")
            # WebKit can leave Settings at its previous scroll offset after redraw.
            d.execute_script("arguments[0].scrollIntoView({block: 'center'})", close_button)
            close_button.click()
            return True
        WebDriverWait(d, 20, ignored_exceptions=(StaleElementReferenceException, ElementClickInterceptedException)).until(close)
        cfg = Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json")
        wait.until(lambda _: json.loads(cfg.read_text()).get("tray_note_dismissed") is True)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "[data-key=tray-note]"))
    check("Settings explains the missing tray on GNOME, once", tray_note)

    # ---- window polish checks (dialogs, untrusted phone text, copy) ----
    import json

    def phone_sends(name, packet):
        # The fake phone sends every *.json dropped in FAKE_PHONE_CONTROL (wd.sh sets it). Write then
        # rename, so it never reads half a file.
        ctl = Path(os.environ["FAKE_PHONE_CONTROL"])
        tmp = ctl / f".{name}.tmp"
        tmp.write_text(json.dumps(packet))
        tmp.rename(ctl / f"{name}.json")

    def hostile_text_stays_text():
        # Texts, names and notifications come from the phone: they must show as text, never run.
        hostile = '<img src=x onerror="window.__xss=1"><b class=xss>bold</b>'
        now = int(time.time() * 1000)
        phone_sends("10-xss-sms", {"type": "kdeconnect.sms.messages", "body": {"version": 2, "messages": [
            {"_id": 990001, "thread_id": 99001, "body": hostile, "date": now, "type": 1, "read": 0,
             "addresses": [{"address": "+15550109999"}], "sub_id": 1, "event": 1}]}})
        phone_sends("11-xss-note", {"type": "kdeconnect.notification", "body": {
            "id": "xss-test", "appName": "<i class=xss>App</i>", "title": hostile, "text": "\u05e9\u05dc\u05d5\u05dd world",
            "ticker": "", "isClearable": True, "time": now}})
        # textContent: the on-screen text of a one-line preview is cut with an ellipsis.
        d.execute_script("showView('messages'); if (!state.feedOpen) toggleFeed();")
        wait.until(lambda _: any(hostile in (e.get_attribute("textContent") or "") for e in d.find_elements(By.CSS_SELECTOR, ".thread-item .preview")))
        wait.until(lambda _: any(hostile in (e.get_attribute("textContent") or "") for e in d.find_elements(By.CSS_SELECTOR, ".note-card .t")))
        assert not d.find_elements(By.CSS_SELECTOR, ".xss"), "phone text was parsed as HTML"
        assert d.execute_script("return window.__xss") is None, "phone text ran a script"
        # Right-to-left text lays itself out: the element picks its direction from its content.
        assert d.execute_script("return [...document.querySelectorAll('.note-card .b')].every((e) => e.dir === 'auto')")
        phone_sends("12-xss-gone", {"type": "kdeconnect.notification", "body": {"id": "xss-test", "isCancel": True}})
        # The removal redraws the panel; the next check must not start while that is still coming.
        wait.until(lambda _: d.execute_script(
            "return !Object.values(state.notifications).some((n) => n.id === 'xss-test')"))
    check("phone text with HTML in it shows as text", hostile_text_stays_text)

    def reply_box_survives_redraw():
        def open_reply(_):
            # A notification arriving redraws the panel between finding the card and clicking it.
            button = d.find_element(By.XPATH, "//article[contains(@class,'note-card')]//button[normalize-space(.)='Reply']")
            # Hidden actions take no room until the card is hovered, so hover the card, not the button.
            ActionChains(d).move_to_element(button.find_element(By.XPATH, "./ancestor::article[1]")).perform()
            button.click()
            return True
        wait.until(open_reply)
        field = wait.until(lambda _: d.find_element(By.CSS_SELECTOR, ".reply-box input"))
        assert d.switch_to.active_element == field, "the reply box didn't take focus"
        field.send_keys("Half a sentence")
        # Another notification redraws the panel; the typed reply must still be there, with focus.
        phone_sends("13-redraw", {"type": "kdeconnect.notification", "body": {
            "id": "redraw-test", "appName": "Clock", "title": "Timer", "text": "Done", "ticker": "", "isClearable": True,
            "time": int(time.time() * 1000)}})
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, "article.note-card[aria-label^='Clock']"))
        assert d.find_element(By.CSS_SELECTOR, ".reply-box input").get_attribute("value") == "Half a sentence"
        assert (d.switch_to.active_element.get_attribute("data-key") or "").startswith("reply-"), "focus left the reply box"
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".reply-box"))
        # Escape closed only the reply box: the panel stays, and focus is back on Reply.
        assert d.find_element(By.CSS_SELECTOR, ".feed").is_displayed()
        assert d.switch_to.active_element.text.strip() == "Reply"
        phone_sends("14-redraw-gone", {"type": "kdeconnect.notification", "body": {"id": "redraw-test", "isCancel": True}})
        wait.until(lambda _: d.execute_script("return !state.notifications['redraw-test']"))
    check("a reply being typed survives new notifications; Escape closes only it", reply_box_survives_redraw)

    def dialog_keyboard():
        settings_tab("Devices")
        opener = button("Connect by address")
        opener.click()
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".palette-backdrop [role=dialog]"))
        assert d.switch_to.active_element.get_attribute("aria-label") == "Phone address"
        # Tab stays inside the dialog, however many times it is pressed.
        for _ in range(6):
            d.switch_to.active_element.send_keys(Keys.TAB)
            assert d.execute_script("return !!document.activeElement.closest('.palette-backdrop')"), "Tab left the dialog"
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".palette-backdrop"))
        assert d.switch_to.active_element.text.strip() == "Connect by address", "focus didn't return to the opener"
        # The command palette gives focus back too.
        d.switch_to.active_element.send_keys(Keys.CONTROL, "k")
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, ".palette-backdrop"))
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".palette-backdrop"))
        assert d.switch_to.active_element.text.strip() == "Connect by address"
    check("dialogs keep Tab inside, close on Escape and return focus", dialog_keyboard)

    def forget_phone_words():
        settings_tab("Devices")
        click("Forget phone")
        dlg = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "dialog.file-dialog[open]")))
        assert "pair again" in dlg.text and "Folders" not in dlg.text, dlg.text
        assert dlg.find_elements(By.XPATH, ".//button[normalize-space(.)='Forget this phone']")
        dlg.find_element(By.XPATH, ".//button[normalize-space(.)='Cancel']").click()
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, "dialog[open]"))
    check("Forget phone asks in its own words", forget_phone_words)

    def files_panel_heading():
        # A file going to the phone isn't "Received from your phone".
        d.execute_script("showView('messages'); if (!state.feedOpen) toggleFeed();"
                         "transferProgress({ name: 'to-phone.txt', sending: true, bytes: 10, total: 100 }); flushRender();")
        head = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".received-panel h3"))).text
        assert head in ("Sent to your phone", "Files to and from your phone"), head
        d.execute_script("state.transfers = state.transfers.filter((t) => t.name !== 'to-phone.txt'); renderFeed();")
    check("the files panel says which way files went", files_panel_heading)

    def draft_survives_reconnect():
        # The phone dropping out and coming back rebuilds the conversation pane; a half-typed text stays.
        d.execute_script("showView('messages'); selectThread(heads()[0].thread_id);")
        box = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".composer textarea")))
        box.send_keys("Not finished yet")
        d.execute_script("renderThreadPane(true)")
        assert d.find_element(By.CSS_SELECTOR, ".composer textarea").get_attribute("value") == "Not finished yet"
        # Another conversation and back: the text is still there, and the other one's box is empty.
        heads = d.execute_script("return heads().map((m) => m.thread_id)")
        if len(heads) > 1:
            d.execute_script(f"selectThread({heads[1]!r})")
            other = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".composer textarea")))
            assert other.get_attribute("value") == "", "a draft leaked into another conversation"
            d.execute_script(f"selectThread({heads[0]!r})")
            back = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".composer textarea")))
            assert back.get_attribute("value") == "Not finished yet", "the draft was lost"
        d.execute_script("const t = document.querySelector('.composer textarea'); t.value = ''; keepDraft(state.selected, '');")
    check("a half-typed text survives the phone reconnecting and switching conversations", draft_survives_reconnect)

    def unread_until_seen():
        # A text arriving in the open conversation while another page shows stays unread (and so on the
        # tray's count) until Messages is shown again.
        d.execute_script("selectThread(heads()[0].thread_id); showView('settings');"
                         "mergeMessages([{...heads()[0], _id: 999999, date: Date.now(), type: 1, read: 0, body: 'Later'}]);"
                         "onEvent({event: 'update', device_id: state.deviceId, update: {kind: 'messages', messages: []}});")
        try:
            assert d.execute_script("return isUnread(heads()[0])"), "marked read while another page showed"
            d.execute_script("showView('messages')")
            wait.until(lambda _: not d.execute_script("return isUnread(heads()[0])"))
        finally:
            d.execute_script("state.threads.get(heads()[0].thread_id)?.delete(999999); headsCache = null; renderList();")
    check("a text that arrives while another page shows stays unread until seen", unread_until_seen)

    def calls_page():
        # The phone reports a call that rang out: the Calls page lists it as missed, with a count
        # beside Calls until the page is opened.
        d.execute_script("showView('messages')")
        number = "+15550134"
        phone_sends("15-ring", {"type": "kdeconnect.telephony", "body": {"event": "ringing", "phoneNumber": number}})
        phone_sends("16-ring-end", {"type": "kdeconnect.telephony", "body": {"event": "ringing", "phoneNumber": number, "isCancel": True}})
        phone_sends("17-missed", {"type": "kdeconnect.telephony", "body": {"event": "missedCall", "phoneNumber": number}})
        wait.until(lambda _: d.find_elements(By.CSS_SELECTOR, "nav button[aria-label^='Calls,'][aria-label$='missed']"))
        click("Calls")
        row = (By.XPATH, f"//li[contains(@class,'call-row')][.//b[normalize-space(.)='{number}']][.//*[normalize-space(.)='Missed']]")
        wait.until(EC.visibility_of_element_located(row))
        assert len(d.find_elements(*row)) == 1, "one call, listed once"
        assert not d.find_elements(By.CSS_SELECTOR, "nav button[aria-label^='Calls,']"), "the count stays after opening Calls"
        # The dialer finds contacts by name and dials through the computer's Bluetooth; with no
        # Bluetooth calling here, it explains what to set up instead.
        name = d.execute_script("return state.contacts[0].name")
        field = d.find_element(By.ID, "dial-input")
        assert d.switch_to.active_element == field, "the dialer takes focus"
        field.send_keys(name)
        wait.until(EC.element_to_be_clickable((By.XPATH, f"//ul[contains(@class,'dial-matches')]//button[.//b[normalize-space(.)='{name}']]"))).click()
        text_shown("isn't set up yet")
        d.find_element(By.ID, "dial-call").click()
        text_shown("Calls through this computer")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not d.find_elements(By.CSS_SELECTOR, ".call-dialog"))
        # Call back and Text sit on each row of the history, shown on hover and keyboard focus.
        ActionChains(d).move_to_element(d.find_element(*row)).perform()
        wait.until(EC.element_to_be_clickable((By.XPATH, f"//button[@aria-label='Text {number}']"))).click()
        wait.until(lambda _: d.execute_script("return state.selected === 'new' && state.newTo[0] === '15550134'"))
    check("Calls page: a missed call, the count, dialing a contact", calls_page)

    def rename_computer():
        # A new name restarts the background service; the window must come back by itself.
        field = (By.CSS_SELECTOR, "[data-key=set-device_name]")
        d.execute_script("settings.tab = 'general'; showView('settings')")
        old = wait.until(EC.element_to_be_clickable(field)).get_attribute("value")
        new = "Desk" if old != "Desk" else "Workstation"

        def type_name(_):
            name = d.find_element(*field)
            name.clear()
            name.send_keys(new, Keys.ENTER)
            return True
        wait.until(type_name)
        long = WebDriverWait(d, 40, ignored_exceptions=(StaleElementReferenceException,))
        long.until(lambda _: d.execute_script("return state.me && state.me.deviceName") == new)
        long.until(lambda _: d.execute_script("return !!(device() && device().connected)"))
        long.until(lambda _: d.find_element(By.CSS_SELECTOR, "[data-key=set-device_name]").get_attribute("value") == new)
    check("renaming the computer restarts the service and reconnects", rename_computer)
finally:
    d.quit()

print(f"FAILED: {', '.join(failures)}" if failures else "PASSED: all checks")
sys.exit(1 if failures else 0)
