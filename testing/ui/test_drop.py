"""Drag-and-drop send (QUEUE Q13): a real XDND drop of a file on the window reaches the fake phone.

Run: FAKE_COMPUTER_DIR=/tmp/tether-ui-$USER/computer testing/ui/wd.sh testing/ui/test_drop.py
(wd.sh's fake phone writes every packet it receives to $FAKE_COMPUTER_DIR/received.jsonl and the last
payload to payload.bin; the drop comes from xdnd_drop.py, a drag source speaking XDND to the window.)
Covers: the overlay while a file hovers, the file arriving at the phone with its name and bytes, and
the "Sending" toast (progress, not a success check). Needs no window manager: XDND is client messages.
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
from selenium.webdriver.support.ui import WebDriverWait

HERE = Path(__file__).parent
computer = Path(os.environ.get("FAKE_COMPUTER_DIR", ""))
if not os.environ.get("FAKE_COMPUTER_DIR"):
    sys.exit("set FAKE_COMPUTER_DIR so the fake phone logs what it receives (see the docstring)")
computer.mkdir(parents=True, exist_ok=True)
(computer / "received.jsonl").unlink(missing_ok=True)

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
wait = WebDriverWait(d, 20, ignored_exceptions=(StaleElementReferenceException,))
failures = []


def check(name, fn):
    try:
        fn()
        print(f"ok    {name}")
    except Exception as e:
        failures.append(name)
        print(f"FAIL  {name}: {type(e).__name__} {str(e).splitlines()[0] if str(e) else ''}")


def drop(*files):
    return subprocess.run(
        ["uv", "run", "-q", "--no-project", "--with", "python-xlib", "python", str(HERE / "xdnd_drop.py"),
         *map(str, files)], capture_output=True, text=True, timeout=60)


def received(kind):
    path = computer / "received.jsonl"
    if not path.exists():
        return []
    return [p for p in (json.loads(line) for line in path.read_text().splitlines() if line.strip())
            if p.get("type") == kind]


try:
    wait.until(lambda _: d.execute_script("return !!(device() && device().connected)"))
    d.execute_script("document.querySelectorAll('.toast').forEach((t) => t.remove())")

    # A name with a space and a non-ASCII letter: the uri-list is percent-encoded and must decode back.
    src = Path(os.environ["XDG_CONFIG_HOME"]).parent / "drop test é.txt"
    body = b"dropped from the desktop\n" * 64
    src.write_bytes(body)

    def drop_reaches_window():
        r = drop(src)
        print(r.stdout.rstrip())
        assert r.returncode == 0, f"xdnd_drop exited {r.returncode}: {r.stderr.strip()[-300:]}"
        # The overlay hides again after the drop.
        wait.until(lambda _: d.find_element(By.ID, "drop").get_attribute("hidden") is not None)
    check("an XDND drop is accepted and finished by the window", drop_reaches_window)

    def toast_is_progress():
        wait.until(lambda _: any("Sending a file" in t.text for t in d.find_elements(By.CSS_SELECTOR, ".toast")))
    check("the window says it started sending", toast_is_progress)

    def phone_gets_file():
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline and not received("kdeconnect.share.request"):
            time.sleep(0.2)
        shares = received("kdeconnect.share.request")
        assert shares, "the phone got no kdeconnect.share.request"
        assert shares[-1]["body"].get("filename") == src.name, shares[-1]["body"]
        payload = computer / "payload.bin"

        def got():
            return payload.exists() and payload.read_bytes() == body
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline and not got():
            time.sleep(0.2)
        assert got(), "the phone's payload differs from the dropped file"
    check("the dropped file reaches the phone with its name and bytes", phone_gets_file)
finally:
    d.quit()

if failures:
    print("FAILED: " + ", ".join(failures))
    sys.exit(1)
print("PASSED: drop accepted, sending toast, file at the phone")
