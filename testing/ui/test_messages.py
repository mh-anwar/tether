"""Messages over WebDriver: links in texts, link previews, the preview setting, search across
conversations and a text's actions. Run with testing/ui/wd.sh testing/ui/test_messages.py.

A small web server on 127.0.0.1 stands in for the sites the links point at (wd.sh lets the
service fetch previews from loopback; nothing else ever may). Screenshots of a conversation with
previews, light and dark, go to $TETHER_SHOTS.
"""

import http.server
import json
import os
import socketserver
import sys
import threading
import time
from pathlib import Path

from selenium import webdriver
from selenium.common.exceptions import ElementClickInterceptedException, StaleElementReferenceException
from selenium.webdriver.common.action_chains import ActionChains
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support import expected_conditions as EC
from selenium.webdriver.support.ui import WebDriverWait

ROOT = Path(__file__).resolve().parents[2]
SHOTS = Path(os.environ.get("TETHER_SHOTS") or Path(os.environ["XDG_CONFIG_HOME"]).parent / "shots")
SHOTS_WANTED = os.environ.get("WD_SHOTS", "1") != "0"
if SHOTS_WANTED:
    SHOTS.mkdir(parents=True, exist_ok=True)


# ---- the stand-in web server ----
def picture():
    # A 600x315 PNG (the usual preview shape), drawn without any imaging library.
    import struct
    import zlib
    w, h = 600, 315
    raw = b"".join(b"\0" + b"".join(bytes([40 + x * 150 // w, 120 - y * 60 // h, 200 - x * 80 // w]) for x in range(w)) for y in range(h))

    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


PNG = picture()
hits = []


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        hits.append(self.path)
        port = self.server.server_address[1]
        pages = {
            "/trail": ("Lakeside loop trail guide", "Twelve kilometres around the lake, with the best lookout halfway. Parking, maps and what to bring.", f"http://127.0.0.1:{port}/cover.png"),
            "/menu": ("Noodle Bar menu", "Ramen, gyoza and seasonal specials. Open until 11 pm.", None),
            "/stranger": ("Claim your prize now", "You have been selected.", None),
        }
        if self.path == "/cover.png":
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.send_header("Content-Length", str(len(PNG)))
            self.end_headers()
            self.wfile.write(PNG)
            return
        if self.path == "/old":
            self.send_response(301)
            self.send_header("Location", "/menu")
            self.end_headers()
            return
        if self.path not in pages:
            self.send_error(404)
            return
        title, desc, image = pages[self.path]
        body = (f"<!doctype html><html><head><title>{title}</title>"
                f"<meta property='og:title' content='{title}'><meta property='og:description' content='{desc}'>"
                + (f"<meta property='og:image' content='{image}'>" if image else "")
                + "</head><body>page</body></html>").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


socketserver.TCPServer.allow_reuse_address = True
server = socketserver.ThreadingTCPServer(("127.0.0.1", int(os.environ.get("PREVIEW_SITE_PORT", "0"))), Site)
SITE = f"127.0.0.1:{server.server_address[1]}"
threading.Thread(target=server.serve_forever, daemon=True).start()

# ---- the window ----
opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
wait = WebDriverWait(d, 20, ignored_exceptions=(StaleElementReferenceException, ElementClickInterceptedException))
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
            d.save_screenshot(str(SHOTS / f"messages-fail-{len(failures)}.png"))
        except Exception:
            pass


def phone_sends(name, packet):
    ctl = Path(os.environ["FAKE_PHONE_CONTROL"])
    tmp = ctl / f".{name}.tmp"
    tmp.write_text(json.dumps(packet))
    tmp.rename(ctl / f"{name}.json")


def text(thread, mid, address, body, minutes_ago=0, sent=False):
    return {"_id": mid, "thread_id": thread, "body": body, "date": int(time.time() * 1000) - minutes_ago * 60000,
            "type": 2 if sent else 1, "read": 1, "addresses": [{"address": address}], "sub_id": 1, "event": 1}


def css(sel):
    return d.find_elements(By.CSS_SELECTOR, sel)


def open_thread(tid):
    d.execute_script("showView('messages'); selectThread(arguments[0])", tid)
    wait.until(lambda _: d.execute_script("return state.selected") == tid)


try:
    wait.until(lambda _: d.execute_script("return !!(device() && device().connected)"))
    wait.until(lambda _: css(".threads > .thread-item"))
    d.set_window_size(1280, 800)
    # Maya (a saved contact, thread 1) sends two links; a number nobody saved (thread 8) sends one.
    phone_sends("20-links", {"type": "kdeconnect.sms.messages", "body": {"version": 2, "messages": [
        text(1, 880001, "+15555550101", f"This is the one I meant: http://{SITE}/trail (the lake loop).", 6),
        text(1, 880002, "+15555550101", f"Dinner after? http://{SITE}/old or call +1 555 010 2233", 5),
        text(1, 880003, "+15555550101", "Sounds good, see you at 6!", 4, sent=True),
        text(8, 880004, "+15555550199", f"The flyer is here: http://{SITE}/stranger", 3),
    ]}})

    def links_are_links():
        open_thread(1)
        a = wait.until(EC.visibility_of_element_located((By.XPATH, f"//div[contains(@class,'bubble')]//a[contains(., '{SITE}/trail')]")))
        assert a.get_attribute("href") == f"http://{SITE}/trail", a.get_attribute("href")
        # The bracket and full stop after the link stay text.
        assert a.text == f"http://{SITE}/trail", a.text
        phone = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, "a.msg-link[data-kind=phone]")))
        assert phone.text == "+1 555 010 2233" and phone.get_attribute("href") == "tel:+15550102233"
        before = d.current_url
        phone.click()
        menu = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".msg-menu")))
        items = [b.get_attribute("textContent") for b in menu.find_elements(By.CSS_SELECTOR, "[role=menuitem]")]
        assert items == ["Send a text", "Call", "Copy number"], items
        assert d.switch_to.active_element.get_attribute("textContent") == "Send a text", "the menu takes focus"
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not css(".msg-menu"))
        assert d.current_url == before, "a link click navigated the window"
    check("links, emails and numbers in texts are links", links_are_links)

    def previews_from_a_contact():
        card = wait.until(EC.visibility_of_element_located((By.XPATH, "//a[contains(@class,'link-card')][.//*[text()='Lakeside loop trail guide']]")))
        shown = card.get_attribute("textContent")
        assert "127.0.0.1" in shown, shown
        # The card shows title and site; the description is in its tooltip.
        assert "Twelve kilometres" in card.get_attribute("title"), card.get_attribute("title")
        img = card.find_element(By.CSS_SELECTOR, "img")
        wait.until(lambda _: d.execute_script("return arguments[0].complete && arguments[0].naturalWidth", img) > 0)
        # A redirect is followed to the page it points at.
        wait.until(EC.visibility_of_element_located((By.XPATH, "//a[contains(@class,'link-card')][.//*[text()='Noodle Bar menu']]")))
        # Each link is fetched once, however often the conversation is drawn.
        open_thread(2)
        open_thread(1)
        wait.until(lambda _: css(".link-card"))
        assert hits.count("/trail") == 1, hits
    check("links from a saved contact get a preview", previews_from_a_contact)

    def screenshots():
        open_thread(1)
        d.execute_script("document.querySelectorAll('.toast').forEach((t) => t.remove()); const b = document.querySelector('.messages'); b.scrollTop = b.scrollHeight;")
        for theme in ["light", "dark"]:
            d.execute_script("document.documentElement.dataset.theme = arguments[0]", theme)
            time.sleep(0.3)
            d.save_screenshot(str(SHOTS / f"messages-previews{'-dark' if theme == 'dark' else ''}.png"))
        d.execute_script("delete document.documentElement.dataset.theme")
    if os.environ.get("WD_SHOTS", "1") != "0":  # pictures only; CI keeps logs
        check("screenshots of a conversation with previews", screenshots)

    def stranger_gets_a_preview_too():
        # Like Google Messages: every link gets a preview, whoever sent it.
        open_thread(8)
        wait.until(EC.visibility_of_element_located((By.XPATH, "//a[contains(@class,'link-card')][.//*[text()='Claim your prize now']]")))
        assert not d.find_elements(By.XPATH, "//button[normalize-space(.)='Show preview']")
        assert hits.count("/stranger") == 1
    check("a link from an unknown number gets a preview too", stranger_gets_a_preview_too)

    def chats_from_other_apps():
        chat = wait.until(lambda _: d.execute_script("""
          return [...state.chats.values()].find(c => c.app === 'WhatsApp' && c.title === 'Leo Park')?.id
        """))
        row = f".threads .thread-item[data-key='t{chat}']"
        wait.until(lambda _: css(row))
        note = {"id": "0|com.whatsapp|1|leo", "appName": "WhatsApp", "title": "Leo Park", "text": "Bring the tickets", "isClearable": True,
                "time": str(int(time.time() * 1000)), "requestReplyId": "reply-leo",
                "conversation": [{"sender": "Leo Park", "content": "Are you still coming to the game tonight?"}, {"sender": "Leo Park", "content": "Bring the tickets"}]}
        phone_sends("30-chat", {"type": "kdeconnect.notification", "body": note})
        said = lambda el: el.get_attribute("textContent")
        wait.until(lambda _: all(t in said(css(row)[0]) for t in ["Bring the tickets", "WhatsApp"]))
        d.execute_script("arguments[0].click()", css(row)[0])
        bubbles = lambda: [said(b) for b in css(".messages .bubble")]
        wait.until(lambda _: bubbles() == ["Are you still coming to the game tonight?", "Bring the tickets"])
        assert not css("[data-key=attach]") and not css("[data-key=spam-mark]")
        box = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".composer textarea")))
        box.send_keys("Got them", Keys.ENTER)
        wait.until(lambda _: bubbles()[-1] == "Got them")
        if SHOTS_WANTED:
            d.save_screenshot(str(SHOTS / "messages-chat.png"))
        # Only WhatsApp, then everything.
        d.execute_script("document.querySelector('[data-key=app-filter-WhatsApp]').click()")
        wait.until(lambda _: len(css(".threads .thread-item")) == 1)
        d.execute_script("document.querySelector('[data-key=app-filter-all]').click()")
        wait.until(lambda _: len(css(".threads .thread-item")) > 1)
        # Cleared on the phone: the chat stays, answering doesn't.
        phone_sends("31-chat-gone", {"type": "kdeconnect.notification", "body": {"id": "0|com.whatsapp|1|leo", "isCancel": True}})
        wait.until(lambda _: css(".chat-closed") and not css(".composer textarea"))
    check("a WhatsApp chat shows, can be answered, and closes with its notification", chats_from_other_apps)

    def spam_folder():
        phone_sends("20-spam", {"type": "kdeconnect.sms.messages", "body": {"version": 2, "messages": [
            {**text(70, 880070, "+15555550177", f"Canada Post: your parcel is held. Pay within 24 hours: http://{SITE}/bait", 1), "read": 0}]}})
        listed = lambda: css(".threads .thread-item[data-key=t70]")
        opener = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, "[data-key=spam-open]")))
        wait.until(lambda _: not listed())
        d.execute_script("arguments[0].click()", opener)
        wait.until(lambda _: len(css(".threads .thread-item")) == 1 and listed())
        d.execute_script("arguments[0].click()", listed()[0])
        wait.until(EC.visibility_of_element_located((By.XPATH, "//div[contains(@class,'bubble')][contains(., 'parcel is held')]")))
        if SHOTS_WANTED:
            d.save_screenshot(str(SHOTS / "messages-spam.png"))
        time.sleep(1)
        assert "/bait" not in hits, "a spam link was opened for a preview"
        d.execute_script("document.querySelector('[data-key=spam-mark]').click()")  # Not spam
        wait.until(lambda _: listed() and not css("[data-key=spam-open]"))
        d.execute_script("selectThread(70)")
        wait.until(lambda _: [b.get_attribute("textContent") for b in css("[data-key=spam-mark]")] == ["Spam"])
        d.execute_script("document.querySelector('[data-key=spam-mark]').click()")  # Spam
        wait.until(lambda _: not listed() and css("[data-key=spam-open]"))
        # A saved contact has no Spam button.
        open_thread(1)
        assert not css("[data-key=spam-mark]")
    check("spam goes to its own list, and can be moved both ways", spam_folder)

    def preview_setting():
        d.execute_script("showView('settings'); settings.tab = 'general'; renderSettings();")
        # Opening Settings can refresh the switches while the screenshot is being taken.
        selector = "[data-key=set-link_previews]"
        wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, selector)))
        assert d.execute_script("return document.querySelector(arguments[0]).checked", selector), "previews are on by default"
        if SHOTS_WANTED:
            d.execute_script("document.querySelector(arguments[0]).scrollIntoView({block: 'center'})", selector)
            d.save_screenshot(str(SHOTS / "messages-setting.png"))
        wait.until(lambda _: d.find_element(By.CSS_SELECTOR, selector).click() or True)
        cfg = Path(os.environ["XDG_CONFIG_HOME"], "tether/config.json")
        wait.until(lambda _: json.loads(cfg.read_text()).get("link_previews") is False)
        # Off: no cards, and nothing new is fetched.
        phone_sends("21-more-links", {"type": "kdeconnect.sms.messages", "body": {"version": 2, "messages": [
            text(1, 880005, "+15555550101", f"And the menu again: http://{SITE}/menu?again=1", 1)]}})
        open_thread(1)
        wait.until(lambda _: d.execute_script("return [...document.querySelectorAll('.bubble a.msg-link')].some((a) => a.href.includes('again=1'))"))
        time.sleep(1.5)
        assert not css(".link-card"), "previews still shown with the setting off"
        assert "/menu?again=1" not in hits, hits
        d.execute_script("setPreviews(true)")
        wait.until(lambda _: json.loads(cfg.read_text()).get("link_previews") is True)
        wait.until(lambda _: css(".link-card"))
    check("Settings: Show link previews", preview_setting)

    def search_texts():
        d.execute_script("showView('messages')")
        box = wait.until(EC.element_to_be_clickable((By.ID, "filter")))
        box.clear()
        box.send_keys("lake loop")
        hit = wait.until(EC.element_to_be_clickable((By.CSS_SELECTOR, ".search-hit")))
        assert hit.find_element(By.CSS_SELECTOR, "mark").text.lower() == "lake loop"
        if SHOTS_WANTED:
            d.save_screenshot(str(SHOTS / "messages-search.png"))
        # A text that only the service knows about (never drawn in this window) is found too.
        d.execute_script("state.threads.get(1)?.delete(880001)")
        hit.click()
        # The text is brought into view (and marked for a moment).
        wait.until(lambda _: d.execute_script("""
          const row = document.querySelector('.bubble-row[data-id="880001"]'), box = document.querySelector('.messages');
          if (!row || thread.jump !== null) return false;
          const r = row.getBoundingClientRect(), b = box.getBoundingClientRect();
          return r.top >= b.top && r.bottom <= b.bottom;"""))
        box = d.find_element(By.ID, "filter")
        box.clear()
        box.send_keys("zzzz nothing")
        wait.until(lambda _: "Nothing matches" in d.find_element(By.CSS_SELECTOR, ".threads").text)
        box.clear()
        d.execute_script("state.filter = ''; renderList()")
    check("search finds texts in every conversation", search_texts)

    def text_actions():
        open_thread(1)
        bubble = wait.until(EC.visibility_of_element_located((By.XPATH, "//div[contains(@class,'bubble')][contains(., 'Sounds good')]")))
        ActionChains(d).context_click(bubble).perform()
        menu = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".msg-menu")))
        assert "Copy text" in menu.get_attribute("textContent")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not css(".msg-menu"))
        # Keyboard: the newest text takes Tab; arrows move; Enter opens its actions.
        stop = css(".messages .bubble[tabindex='0']")
        assert len(stop) == 1, len(stop)
        d.execute_script("arguments[0].focus()", stop[0])
        for _ in range(6):
            if "Dinner after" in d.switch_to.active_element.get_attribute("textContent"):
                break
            d.switch_to.active_element.send_keys(Keys.ARROW_UP)
        assert "Dinner after" in d.switch_to.active_element.get_attribute("textContent")
        assert len(css(".messages .bubble[tabindex='0']")) == 1, "more than one Tab stop"
        d.switch_to.active_element.send_keys(Keys.ENTER)
        menu = wait.until(EC.visibility_of_element_located((By.CSS_SELECTOR, ".msg-menu")))
        assert any(i.get_attribute("textContent").startswith("Open ") for i in menu.find_elements(By.CSS_SELECTOR, "[role=menuitem]")), menu.get_attribute("textContent")
        d.switch_to.active_element.send_keys(Keys.ESCAPE)
        wait.until(lambda _: not css(".msg-menu"))
    check("a text's actions: right click and keyboard", text_actions)

    def scroll_up_asks_the_phone():
        # With every text drawn, scrolling to the top asks the phone for the ones before the oldest.
        open_thread(1)
        # Earlier checks may have scrolled to the top already; start from a fresh conversation view.
        d.execute_script("thread.asked.clear(); thread.older = null")
        sent_before = Path(os.environ["FAKE_PHONE_CONTROL"], "received.jsonl")
        count = lambda: sum(1 for l in sent_before.read_text().splitlines() if "rangeStartTimestamp" in l) if sent_before.exists() else 0
        start = count()
        d.execute_script("const b = document.querySelector('.messages'); b.scrollTop = 0; b.dispatchEvent(new Event('scroll'))")
        wait.until(lambda _: count() > start)
    check("scrolling to the top asks the phone for older texts", scroll_up_asks_the_phone)
finally:
    d.quit()
    server.shutdown()

print(f"FAILED: {', '.join(failures)}" if failures else "PASSED: all checks")
sys.exit(1 if failures else 0)
