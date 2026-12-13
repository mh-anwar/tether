# GPUI test: the Messages screen without WebKit (2026-12-13)

The owner asked whether the window should move from Tauri/WebKit to GPUI (Zed's GPU UI toolkit), screen
by screen, and to move fully only if it is clearly faster. The test, `spikes/gpui-messages`, draws the
Messages screen in GPUI against the running service, over the same socket API as today's window.

## Why not one screen at a time inside the window

GPUI draws the whole window itself and can't be placed inside a WebKit page, nor a page inside GPUI. A
half-moved app would be two windows built two ways. So the test is a separate window, and a move means a
new GPUI window that replaces the WebKit one once it covers every screen.

## What the test covers

Conversation list (search, avatars, unread dot, times), one conversation (bubbles, links underlined,
times under each run), a compose box that sends with Enter, new texts as they arrive, and a sidebar
drawn to look like the real one. Not built: previews, pictures, menus, the other pages. GPUI has no text
field; the compose box is GPUI's own example input (`src/input.rs`, Apache-2.0).

## Results (this server: Xvfb, software drawing on the CPU, medians of 3)

`spikes/gpui-messages/compare.py` runs both windows against one service and the fake phone, alternating.
Speed steps: `testing/ui/perf_messages.py` for the web window, `TETHER_BENCH=1` for GPUI (the same 600
texts, a third with links). The web numbers stop after layout; the GPUI numbers include painting, so
they favour the web side.

| | WebKit window | GPUI test | |
| --- | --- | --- | --- |
| Launch to first painted frame | 1.07 s | 0.20 s | 5x sooner |
| Memory 10 s in (PSS / RSS) | 350 / 554 MB | 116 / 163 MB | a third |
| Processes | 3 (app, WebKit web, WebKit network) | 1 | |
| Open a 600-text conversation | 48 ms | 3.4 ms | 14x |
| Open it again from another one | 40 ms | 1.3 ms | 30x |
| One incoming text | 11 ms | 1.2 ms | 9x |
| Scroll to the top | 50 ms | 2.3 ms | 20x |
| Memory with the 600 texts open (PSS) | n/a | 122 MB | |

Caveats:
- The web window is the whole app (every page's code and state), the test is one screen. Most of
  WebKit's cost is the engine itself (two helper processes), which every page shares, so the full GPUI
  window should stay well below the web one, but expect it to grow from 116 MB.
- Drawing here is software Vulkan (lavapipe), which keeps its buffers in ordinary memory. On a laptop's
  GPU some of that moves to the graphics driver. Laptop numbers decide; run `compare.py` there.
- Release binary: 29 MB for the test alone (GPUI is statically linked) against 9.5 MB for `tether-app`
  (WebKit is a system library). First build of GPUI's ~570 crates: about 6 minutes with 4 jobs here.

## What a full move costs

- Every screen rewritten in Rust (about 4,000 lines of JS and 1,100 of CSS today), and the WebDriver
  window tests (`testing/ui/test_*.py`) replaced: GPUI has no WebDriver; its `TestAppContext` drives views
  in-process.
- Text fields, menus, dialogs and scroll bars are ours to build or borrow (gpui-component exists).
- GPUI 0.3 is young: it needs Rust 1.100 (`std::mem::DropGuard`; the test pins it in
  `rust-toolchain.toml`) and its API changes between releases.
- Gained for free: screen readers (accesskit over AT-SPI), input methods (XIM, Wayland text input),
  Vulkan with an OpenGL fallback, X11 and Wayland.
- Flatpak: GPUI needs `--device=dri` (already granted) and no WebKit, which also drops the
  WebKitGTK/libsoup runtime questions in flathub-submission.md.

## Verdict

Every measure clears the bar agreed with the owner (memory at least halved, start-up or scrolling
clearly faster, nothing slower). Next: confirm on the owner's laptop, then the move (QUEUE Q64).
