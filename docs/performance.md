# Performance: what Tether costs at rest

Tether runs in the background all day, so its idle cost matters more than its peak speed. This page
has the numbers, how to get them again, what runs on a timer and why, and the options for making the
background part lighter still.

## How to measure

```sh
export CARGO_TARGET_DIR=...            # where the builds are
cargo build --release -p tether -p tether-app
cargo build -p tether-core --example fake_phone
testing/perf/measure.py $CARGO_TARGET_DIR/release --window
```

`measure.py` runs everything isolated (its own config and data folders, its own session bus, a virtual
screen on `PERF_DISPLAY`, the service on loopback at `TETHER_PORT`): it starts the service, pairs the fake
phone, waits 15 s, samples for 60 s with the phone connected, stops the phone, waits 20 s, samples again,
then (with `--window`) opens the window. `--config '{"features":{"messages":false}}'` adds settings.

- **Memory**: RSS and PSS (`/proc/<pid>/smaps_rollup`; PSS shares libraries fairly between processes).
- **Wakeups per minute**: context switches of all the service's threads (voluntary and involuntary).
  Each is the CPU leaving the service and coming back, which is what keeps a laptop's CPU out of its
  deep sleep states. No root needed (`perf` is locked down on most machines).
- **CPU**: user + system time of the service, and of the helper programs it ran and waited for.
- **Helper runs**: `pactl`/`loginctl` are stand-ins in `testing/computer/` that log each run.
- **Window**: time from launch until its window is on screen and until the first painted frame (pixels
  in the middle stop being one flat colour), memory of the window and its WebKit helper processes 10 s
  in, and how long after the close button until every window process is gone.

The fake phone is a debug build and runs in the same session; its numbers are not counted. The machine
these ran on is a shared 8-core server under load, so treat the CPU milliseconds as rough; wakeups,
threads, memory and helper runs are steady from run to run.

## Numbers

Measured 2026-12-12 with release builds, the fake phone, an X11 virtual screen and no notification server
or desktop players. "Before" is `main` at 901c971; "after" is this work on top of d3ab46c (which includes
the idle fixes of #28), with the changes listed under "What wakes the service". Each service figure is a
60 s sample.

| Service at rest | Wakeups/min | Threads | PSS / RSS (MB) | Open files | CPU ms/min | Helper programs/min (CPU ms) |
| --- | --- | --- | --- | --- | --- | --- |
| Before, phone connected | 2,149 | 14 | 13.5 / 16.1 | 29 | 60 | 40 (1,640) |
| Before, phone away | 1,990 | 14 | 13.6 / 16.2 | 28 | 70 | 40 (1,380) |
| After, phone connected | 178 | 9 | 13.9 / 16.5 | 32 | 10 | 0 |
| After, phone away | 112 | 9 | 13.9 / 16.5 | 29 | 10 | 0 |
| After, every feature off, phone connected | 163 | 7 | 13.3 / 15.9 | 27 | 10 | 0 |
| After, every feature off, phone away | 105 | 7 | 13.0 / 15.6 | 24 | 10 | 0 |

Wakeups by thread, phone connected:

| Thread | Before | After | What it was |
| --- | --- | --- | --- |
| Async workers (`tokio-rt-worker`) | 724 | 125 | One per CPU core before, 2 now; every D-Bus signal on the bus was parsed by the desktop players watcher |
| Clipboard | 693 | 0 | Read the clipboard every second; now woken by XFixes when something is copied |
| Tray (X11) | 412 | 24 | Woke every 150 ms; now sleeps until an X event or a tray change |
| D-Bus (`zbus` own thread) | 320 | 29 | Fewer, narrower signal subscriptions |

Helper programs: before, the service ran `pactl` twice every 3 s, phone or no phone (40 runs and about
1.5 s of CPU a minute). After, one `pactl subscribe` runs while a paired phone is connected and `pactl` is
read again only when it reports a change; nothing runs while the phone is away.

Memory is the same within a megabyte either way; the gain is in wakeups, CPU and helper programs.
Turning every feature off saves 2 threads and a few more wakeups on top; most of the remaining cost is
the connection to the phone itself, which stays while Tether runs at all (the 5 s maintenance tick that was
also counted here became a minute at rest on 2026-12-22).

| Window (WebKitGTK, X11 virtual screen, software drawing) | Before | After |
| --- | --- | --- |
| Launch to window on screen | 0.13 s | 0.16 s |
| Launch to first painted frame | 1.06 s | 1.26 s |
| Memory 10 s in, window and its two WebKit processes (PSS / RSS) | 278 / 528 MB | 259 / 529 MB |
| Close button to every window process gone | 0.05 s | 0.05 s |
| Service still running after the window closed | yes | yes (or quits, with "Keep running in the background" off) |

The window costs about twenty times the service, so it only runs while open: closing it ends all three of
its processes. The paint and memory figures come from a shared, busy server with software drawing; the
difference between before and after is within the noise there. Take real numbers on a laptop with
`testing/perf/window.py`.

## What wakes the service, and why

| What | When | Notes |
| --- | --- | --- |
| Maintenance tick (`tether-core` `maintenance_loop`) | every 5 s while something is pending (a pair request, a paired phone away, texts to cache, UDP 1716 busy); otherwise once a minute | Was every 5 s always. Network changes and resume now wake it at once: a route netlink socket (links and routes; not addresses, whose lifetime refreshes came 20 times a minute on the test machine) and a wall-clock timerfd with `TFD_TIMER_CANCEL_ON_SET`, which the kernel cancels on resume (`netwatch::Wakeups`). Where either can't be opened, it stays at 5 s |
| Announce (UDP 1716) | every 15 s while a paired phone is away, else every 2 min | So the phone can find us after it changes network |
| mDNS | joins checked every 15 s; query and announcement back off 15 s to 4 min | Was a query and an announcement to the whole network every 15 s, which wakes every device listening, the phone included |
| Clipboard sync | X11: on each copy (XFixes). Wayland: every second | Was every second everywhere; each read is a round trip to the app that copied |
| Computer state for the phone (`computer.rs`) | every 3 s, only while a paired phone is connected | Was every 3 s always, with two `pactl` runs and a new D-Bus connection each time. Volume is now read when `pactl subscribe` reports a change |
| Calls (`calls.rs`) | on PipeWire/BlueZ signals and when either appears; a minute's fallback | Was every 5 s on both buses. Not started with Calls off |
| Desktop players (`desktopmedia.rs`) | on MPRIS signals only, and only read while a phone is connected or a call starts | Was subscribed to every signal on the session bus, rescanning every player for each |
| Sending this computer's notifications | only while that setting is on | A bus monitor that sees every reply on the session bus; it ran even with the setting off (the default) |
| Tray (SNI) | on NameOwnerChanged of the desktop's tray; a minute's tick for the dock badge | Was every 10 s |
| Tray (XEmbed, i3bar/polybar) | X events and tray changes; 5 s while no bar is there, 30 s otherwise | Was a wake every 150 ms |
| Quiet-mode summary | every 20 s, only while notifications are held | Was every 20 s always |
| Scheduled texts | when the next text is due (at most a minute ahead); no timer with none scheduled | Was every 5 s |
| Update check | 90 s after start, then daily | A sleeping timer, no wakeups in between |
| Tether Screen | 15 s pings, only while its link is open | On demand |
| Async runtime | 2 worker threads (1 for command-line calls) | Was one per CPU core |

## Making the background part lighter still

Today: one service process (the protocol, the tray, desktop integration) that runs all day, and the
window (`tether-app` plus WebKitGTK's web and network processes) that exists only while it is open.
Closing the window ends all three (checked: nothing is left 0.1 s after the close button). So the
window is already a separate, on-demand process; what is left is the service.

| Option | Benefit | Cost | Verdict |
| --- | --- | --- | --- |
| **Event-driven everything** (netlink for network changes, a cancel-on-set timerfd for resume, the maintenance tick only while something is pending) | Wakeups at rest drop to what the phone's own traffic causes | netlink and timerfd are plain kernel interfaces (no D-Bus, no logind), so it works the same on every desktop and in the Flatpak; where they can't be opened the 5 s tick stays | Done (2026-12-22): the tick went from 12 wakeups a minute to 1 with the phone connected and nothing pending. Measured with debug builds, two runs each, the old behaviour forced with `TETHER_TEST_TICK_MS=4999`: phone connected 214-215 wakeups a minute before, 195-209 after; phone away unchanged (126-130), since redialing keeps the 5 s tick |
| **Features off means nothing runs** (this change) | People who don't use texts, media or calls pay nothing for them, and the phone stops syncing them | Small: a switch per feature, a restart to apply | Done |
| **Split a tiny always-on core from on-demand helpers** (phone apps, photos and files, updates as separate processes started when used) | Less code mapped in the service | Little real gain: code that isn't run isn't resident, and those parts already start their work (adb, scrcpy, sftp, curl) as child processes on demand. Costs a second IPC layer | Not worth it |
| **Socket activation** (systemd starts the service when the phone or the window first connects) | Zero memory while the phone is away | The phone only reconnects when it hears our announcements, which a stopped service doesn't send; first contact would be slow and unreliable. Needs systemd (not Flatpak, not every distro) | No |
| **Lighter window toolkit** (native GTK or a Rust UI instead of WebKit) | The window's 250 MB or so (PSS) would drop a lot | A rewrite of the whole window | Not now; the window only costs while open |
| **Smaller release binary** (`opt-level = "s"`, `panic = "abort"`, fat LTO) | A few MB on disk | Slower builds; abort loses the "one task's panic doesn't take the service down" safety | No |

Recommendation: keep one small service and the window as an on-demand process (as now), keep moving
timers to events, and keep features switchable. Left: the Wayland clipboard's 1 s check (data-control
protocol where offered).
