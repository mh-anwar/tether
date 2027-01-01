"""Finds a filled, coloured button in a screenshot and prints its centre ("x y"), or nothing.

Used by test_screen_emulator.py to tap the phone app's main button (and the Phone screen window's
"Share again") without uiautomator, which turns accessibility services off while it runs
(docs/gotchas.md). A filled button is the only wide band of saturated pixels on those screens.
Usage: python button.py shot.png [top] [bottom] [nth] [left] [right]
"""
import colorsys
import sys

from PIL import Image

im = Image.open(sys.argv[1]).convert("RGB")
top = int(sys.argv[2]) if len(sys.argv) > 2 else 0
bottom = int(sys.argv[3]) if len(sys.argv) > 3 else im.height
nth = int(sys.argv[4]) if len(sys.argv) > 4 else 0
left = max(0, int(sys.argv[5])) if len(sys.argv) > 5 else 0
right = min(im.width, int(sys.argv[6])) if len(sys.argv) > 6 else im.width
w = right - left
px = im.load()
min_run = max(48, w // 7)  # the label's own pixels don't count: leave room for a long one
bands, start, xs = [], None, []
for y in range(top, min(bottom, im.height)):
    row = [x for x in range(left, right, 2) if (lambda c: colorsys.rgb_to_hsv(*(v / 255 for v in c))[1] > 0.35
                                         and colorsys.rgb_to_hsv(*(v / 255 for v in c))[2] > 0.25)(px[x, y])]
    wide = len(row) * 2 >= min_run
    if wide and start is None:
        start, xs = y, row
    elif not wide and start is not None:
        if y - start >= 20:
            bands.append(((min(xs) + max(xs)) // 2, (start + y) // 2))
        start = None
if len(bands) > nth:
    print(*bands[nth])
