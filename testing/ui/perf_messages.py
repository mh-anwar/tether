"""Times one big conversation: 600 texts, a third with links. Run: testing/ui/wd.sh testing/ui/perf_messages.py

Fills the window's own state (no phone needs that much data) and reports how long opening the
conversation, an incoming text and scrolling take, layout included. Fails when opening it or one
incoming text takes longer than its budget.
"""

import os
import sys

from selenium import webdriver
from selenium.webdriver.common.options import ArgOptions
from selenium.webdriver.support.ui import WebDriverWait

opts = ArgOptions()
opts.set_capability("browserName", "wry")
opts.set_capability("tauri:options", {"application": os.environ["TETHER_APP"]})
d = webdriver.Remote(command_executor=os.environ["WD_URL"], options=opts)
OPEN_BUDGET_MS = 120
TEXT_BUDGET_MS = 50
try:
    WebDriverWait(d, 20).until(lambda _: d.execute_script("return !!document.querySelector('.threads > *')"))
    r = d.execute_script("""
      const now = Date.now();
      const T = 777001;
      const msgs = [];
      for (let k = 0; k < 600; k++) {
        const body = k % 3 === 0 ? `Look at https://news.example.org/story/${k}?ref=sms (page ${k}), or mail team${k}@example.com`
          : k % 7 === 0 ? `Call me on +1 555 010 ${String(1000 + k).slice(-4)} when you're free. ${'Long words. '.repeat(k % 5)}`
          : `Message ${k} in a long conversation about the weekend plans`;
        msgs.push({_id: T * 1000 + k, thread_id: T, body, date: now - (600 - k) * 90000, type: k % 2 ? 2 : 1, read: 1,
          addresses: [{address: '+15555550199'}], attachments: []});
      }
      mergeMessages(msgs);
      flushRender();
      const time = (fn) => { const t0 = performance.now(); fn(); flushRender(); document.body.offsetHeight; return Math.round((performance.now() - t0) * 10) / 10; };
      const out = {};
      out['open a 600-text conversation'] = time(() => selectThread(T));
      out['bubbles drawn'] = document.querySelectorAll('.messages .bubble-row').length;
      out['open it again (from another one)'] = time(() => { selectThread(1); flushRender(); selectThread(T); });
      out['one incoming text'] = time(() => onEvent({event: 'update', device_id: state.deviceId, update: {kind: 'messages', messages: [
        {_id: T * 1000 + 999, thread_id: T, body: 'New text with https://example.net/x', date: Date.now(), type: 1, read: 0,
         addresses: [{address: '+15555550199'}], attachments: []}]}}));
      const box = document.querySelector('.messages');
      out['scroll to the top'] = time(() => { box.scrollTop = 0; box.dispatchEvent(new Event('scroll')); });
      out['bubbles drawn after scrolling up'] = document.querySelectorAll('.messages .bubble-row').length;
      out['DOM nodes in the conversation'] = box.getElementsByTagName('*').length;
      return out;
    """)
finally:
    d.quit()
for k, v in r.items():
    print(f"{v:>8}  {k}")
slow = r["open a 600-text conversation"] > OPEN_BUDGET_MS or r["one incoming text"] > TEXT_BUDGET_MS
print("FAILED: over budget" if slow else "PASSED")
sys.exit(1 if slow else 0)
