# Real-phone checklist

The test script for everything the simulator, the fakes and the window tests can't prove: a real Android
phone running the stock KDE Connect app from Google Play or F-Droid, and a real Linux laptop. Go from top
to bottom. Each step is one action and says what you should see. Note each result in the
[results table](#results) at the end.

Button and page names are quoted exactly as Tether shows them. Names inside the KDE Connect app on the
phone change a little between app versions; the closest match is fine.

## Before you start

1. On the laptop, quit KDE Connect or Valent if either runs (they use the same ports as Tether).
2. Check which Tether you are testing: run `tether --version` in a terminal and note it in the results table.
3. Have a second phone or a friend ready to send you a text, a picture message and (for Calls) a phone call.
4. Have one music player on the laptop (a browser tab playing music is enough).

## When something fails: what to capture

Each feature below ends with "If it fails, capture:". It names these sets, plus anything specific.

- **A. Quick facts** (always): in a terminal, run each and save the output.
  ```sh
  tether --version
  tether devices
  tether status
  ```
  Also take a screenshot of the Tether window and note the time it went wrong.
- **B. Service log.** Tether's background service runs in one of two ways. Check which:
  ```sh
  systemctl --user status tether --no-pager
  ```
  If it says `active (running)`, it was started at login, and its log is in the journal:
  ```sh
  journalctl --user -u tether --since "30 min ago" --no-pager > ~/tether-journal.txt
  ```
  If it says `inactive` or `could not be found`, the window started it and its output went nowhere. Use C.
- **C. Detailed log** (the most useful one). This reruns the service in a terminal with extra detail.
  1. Quit Tether: right-click the tray icon, then "Quit Tether" (or Settings, General, Quit).
  2. In a terminal, run:
     ```sh
     RUST_LOG=info,tether=debug,tether_core=debug tether daemon 2>&1 | tee ~/tether-debug.log
     ```
     AppImage: `RUST_LOG=info,tether=debug,tether_core=debug ./Tether_*.AppImage --tether daemon 2>&1 | tee ~/tether-debug.log`.
     Flatpak: `flatpak run --env=RUST_LOG=info,tether=debug,tether_core=debug --command=tether io.github.mh_anwar.Tether daemon 2>&1 | tee ~/tether-debug.log`.
  3. Open Tether from the app menu. The window uses the service in the terminal.
  4. Repeat the step that failed.
  5. Press Ctrl+C in the terminal. The log is `~/tether-debug.log`.

  This log can contain message text and phone numbers. Share it only with whoever fixes the bug, not in
  a public issue.
- **D. Window log** (for anything in the window or after an update): quit Tether as in C, then run
  `tether-app 2>&1 | tee ~/tether-window.log` and repeat the step.
- **E. Phone-apps details**: `tether apps doctor > ~/tether-apps-doctor.txt`, or on the Apps page click
  "Show details", then "Copy details".

Tether keeps its settings in `~/.config/tether/config.json` and its data (pairing, texts, received files'
history) in `~/.local/share/tether/`. The Flatpak keeps both under `~/.var/app/io.github.mh_anwar.Tether/`.

## Smoke test (5 minutes)

The most important things first. If one of these fails, stop and capture it before going on.

1. Open Tether from the app menu. Expected: the window opens past "Starting Tether" within a few seconds.
2. On the phone, open KDE Connect. Expected: the window shows "Connected" under your phone's name, top left.
   (First time: do [2. Pairing](#2-pairing) first.)
3. Ask someone to text your phone. Expected: a desktop pop-up, and the conversation at the top of
   "Messages" with an unread count.
4. Open that conversation, type a reply, press Enter. Expected: it shows "Sending", then a time stamp,
   and the other person gets it.
5. On the laptop, copy a word. On the phone, paste it in any text field. Expected: the same word.
6. Drag a small file from the laptop's file manager onto the Tether window. Expected: "Drop to send to
   your phone" while dragging, then progress in the notifications panel, then the phone says it
   received the file.
7. Click "Ring" under your phone's name. Expected: the phone rings at full volume. Stop it on the phone.
8. Lock the phone and leave it for 10 minutes, then send a test text to it. Expected: it still arrives
   on the laptop (if not, check the Samsung battery setting in [3](#3-samsung-battery-setting)).

If it fails, capture: A, then C while repeating the failing step.

## Full checklist

### 1. Install

1. Download the package for your system from the project's Releases page.
2. Install it: `sudo apt install ./Tether_*.deb`, `sudo dnf install ./Tether-*.rpm`, or `chmod +x
   Tether_*.AppImage` and run it.
3. Open Tether from the app menu. Expected: "Connect your phone" with three steps and "Looking for phones
   on this network".
4. Log out and back in. Expected: the tray icon is back without opening the window, and
   `systemctl --user status tether --no-pager` says `active (running)` (or `tether autostart` says "On").

If it fails, capture: A, the install command's output, and D.

### 2. Pairing

1. On the phone, install KDE Connect and open it. Phone and laptop on the same Wi-Fi.
2. In Tether, click "Pair" next to your phone. Expected: a code next to the phone and "Accept on the
   phone. It shows the same code."
3. On the phone, accept. Expected: both show the same code, and Tether opens on "Messages".
4. Pair the other way: in Settings > Devices, click "Forget phone" and confirm, then in KDE Connect on the phone
   tap this computer and "Request pairing". Expected: a desktop pop-up "<phone> wants to pair" and, in
   the window, the code with "Accept" and "Decline". Click "Accept".
5. If the phone never shows up: on the pairing page click "Phone not showing up?" and type the phone's
   address (in KDE Connect on the phone, About, or the phone's Wi-Fi network details). Expected: the
   phone appears with "Pair".

If it fails, capture: A, C, and whether the laptop's firewall allows ports 1714-1764 (TCP and UDP).

### 3. Samsung battery setting

1. On the phone, open Settings, Apps, KDE Connect, Battery, and pick "Unrestricted".
2. On the laptop, open Settings > Devices and expand "Show all ... features and their switches". Expected:
   the Samsung note about Unrestricted battery is at the bottom.
3. Lock the phone for 30 minutes, then send it a text. Expected: it reaches the laptop within a few
   seconds.

If it fails, capture: A, and the time the phone went to sleep and the time the text came.

### 4. Texts

1. Click "Messages". Expected: your conversations with names from the phone's contacts.
2. Type in "Search conversations". Expected: the list narrows as you type.
3. Click the + button ("New message", or Ctrl+N), pick a contact, type, press Enter. Expected: the text
   is sent from the phone and shows in the phone's messaging app.
4. Reply to a group conversation. Expected: everyone in the group gets it as one group message.
5. Turn the phone's mobile data and Wi-Fi off (airplane mode), send a text from Tether. Expected: no
   false success; after 45 seconds it says "Your phone hasn't confirmed this yet." with "Send again".
6. Have someone text you a sign-in code (or text yourself "Your code is 482913"). Expected: a "Copy
   482913" chip under it and a code card at the top of the notifications panel.

If it fails, capture: A, C, and `tether threads`.

### 5. Picture messages

1. Have someone send your phone a picture message.
2. Open that conversation. Expected: a thumbnail in the conversation.
3. Click it. Expected: "Picture message" opens, shows "Getting it from your phone", then the picture.
4. Click "Save to Downloads". Expected: "Saved to Downloads/..." and the file is there.
5. Repeat with a short video if you can. Expected: it plays in the viewer.

If it fails, capture: A, C. If it says "Your phone didn't send it", note whether the phone was locked.

Sending a picture (needs mobile data on the phone; Wi-Fi alone can't send MMS):

6. Open a conversation with a friend. Click the paperclip next to the message box, pick a photo taken
   with a phone camera (a few MB). Expected: a chip with a preview, its size and "made smaller to fit".
7. Type "Photo test" and press Enter. Expected: the bubble shows the picture and "Sending" until the phone
   reports it sent (can take up to a minute), then the time. Ask the friend: it arrives as one picture
   message with the text, upright.
8. Drag a picture from the file manager onto the open conversation. Expected: "Drop to add to the
   message", then a chip, not a file sent to the phone.
9. In a terminal: `tether sms --to <friend's number> --attach ~/Pictures/<photo>.jpg "From the terminal"`.
   Expected: "Handed to the phone for sending." and it arrives as in step 7.
10. Try a group conversation, and a HEIC picture if you have one.

If a picture never arrives: capture A, C, the photo's size, and whether the phone's own messages app can
send the same picture.

### 6. Notifications

1. Click "Notifications" in the sidebar. Expected: the panel opens on the right with the phone's
   notifications and app icons (or letters until an icon arrives).
2. Have a messaging app (WhatsApp, Signal, Google Messages) get a message. Expected: a desktop pop-up
   with the app's name and icon, and a card in the panel.
3. On that card, click "Reply", type, press Enter. Expected: "Reply handed to <app> on your phone", and
   the other person gets it.
4. Find a notification with buttons (for example "Mark as read"). Click one. Expected: `"<button>"
   passed to your phone`, and the phone does it.
5. Click the x on a card ("Dismiss on phone"). Expected: it disappears from the phone too.
6. Swipe a notification away on the phone. Expected: its card leaves the panel within a few seconds.
7. Click "Clear all". Expected: every dismissable notification leaves both the panel and the phone.
8. Tray menu: tick "Pause notification pop-ups", trigger a notification. Expected: no pop-up, card still
   in the panel. Untick it.
9. Settings, Notifications: turn off "Show phone notifications on this computer". Expected: no pop-ups,
   cards still in the window. Turn it back on.

If it fails, capture: A, C, and a screenshot of the phone's notification.

### 7. Clipboard

1. Settings, Sharing: check "Share the clipboard" is on.
2. Copy text on the laptop. Paste on the phone. Expected: the same text.
3. Copy text on the phone. Paste on the laptop. Expected: the same text. On Android 10 and newer the
   phone only sends it from KDE Connect's "Send clipboard" (its persistent notification or the device
   screen); try that if plain copying does nothing.
4. Run `tether clip "clipboard test"`. Paste on the phone. Expected: "clipboard test".
5. Close the Tether window (the service keeps running) and repeat 2 and 3. Expected: same results.

GNOME on Wayland can't read the clipboard in the background, so laptop-to-phone may only work while the
window is focused there. Note your desktop and session (X11 or Wayland) in the results.

If it fails, capture: A, C, your desktop and session type (`echo $XDG_SESSION_TYPE`).

### 8. Files and links: laptop to phone

1. Click "Notifications" to open the panel. Drag one file onto the Tether window. Expected: a row under
   "Received from your phone" with "Sending" and a progress bar, then "Sent"; the phone notifies that
   it received the file.
2. Drag three files at once. Expected: all three arrive.
3. Tray menu, "Send files...". Pick a file. Expected: it arrives.
4. Ctrl+K, "Send text or link", paste a web link, "Send". Expected: "Sent to your phone" and the phone
   opens or offers the link.
5. Run `tether share ~/some-file.pdf`. Expected: it arrives.
6. Send a file of 500 MB or more. Expected: progress moves the whole way and the file arrives whole.

If it fails, capture: A, C, the file's size and name.

### 9. Files and links: phone to laptop

1. On the phone, share a photo from the gallery to KDE Connect, then this computer. Expected: a desktop
   pop-up "Received <name>" with "Open" and "Show in folder"; the file is in Downloads.
2. Share four photos at once. Expected: all four arrive; the notifications panel shows "Received from
   your phone" with each one.
3. Share a web link from the phone's browser to this computer. Expected: it opens in the laptop's browser.
4. Share some text (not a link). Expected: it lands in the laptop's clipboard.
5. Settings, Sharing: change "Save files from the phone in" to another folder, "Save", share a file.
   Expected: it lands in the new folder. Set it back.

If it fails, capture: A, C.

### 10. Reconnecting without help

For each one, the expected result is: within about 30 seconds the sidebar shows "Connected" again, and
a text sent to the phone shows up on the laptop. Note how long each took.

1. Phone asleep: lock the phone for 15 minutes, then send it a text.
2. Laptop suspend: suspend the laptop for 5 minutes, wake it.
3. Laptop suspend for longer: suspend overnight, wake it.
4. Wi-Fi change on the laptop: switch the laptop to another network (or a phone hotspot) and back.
5. Wi-Fi off and on on the phone.
6. Phone restart: restart the phone and unlock it.
7. Laptop restart: restart the laptop and log in, without opening the window. Then open it.
8. Out of range: walk away until it shows "Last seen ... Reconnecting", come back.

If it fails, capture: A, and C running across the whole test (start it before the step), with the time
of each step.

### 11. Scheduled texts and quiet mode (Q2)

1. Open a conversation, type a text, click the clock button ("Send later").
2. Under "Or pick a date and time", pick a time 3 minutes ahead, click "Schedule". Expected: "It will
   send today at ..." and the text under "Scheduled" in the conversation with "Edit" and "Cancel".
3. Close the Tether window. Wait until the time. Expected: the text goes out from the phone at that time.
4. Schedule another for 3 minutes ahead. Put the phone in airplane mode until 2 minutes after that time.
   Expected: the conversation says "Waiting for your phone. It sends once your phone is back.", and it
   goes out once the phone is back.
5. Schedule one more, click "Edit", change the text, "Save". Then "Cancel" it. Expected: "Scheduled
   text cancelled" and nothing is sent.
6. Settings, Notifications: turn on "Quiet mode"; leave "Summary" at "At most every 30 minutes".
7. Get a few notifications on the phone from two apps. Expected: no pop-up for each.
8. Wait 30 minutes from the first one. Expected: one pop-up like "3 notifications from WhatsApp and
   Gmail", "Open Tether to read them."
9. Click the pop-up (or its "Open Tether"). Expected: the window opens with the notifications panel open.
10. While quiet mode is on, get a text with a sign-in code. Expected: it pops up at once.
11. Turn off quiet mode (Ctrl+K, "Turn off quiet mode").

If it fails, capture: A, C running across the wait.

### 12. Screenshots and Photos (Q32/Q33)

First, on the phone: KDE Connect, this computer, Plugin settings, "Filesystem expose" on, and add a
storage location (Internal storage) when it asks.

1. Take a screenshot on the phone. Expected: a desktop pop-up with "Copy" and "Save", and the same
   buttons on its card in the notifications panel.
2. Click "Copy". Expected: "Copying the screenshot", then "Screenshot copied". Paste into an image
   editor or chat: the screenshot appears.
3. Take another, click "Save". Expected: "Screenshot saved"; the file is in Downloads.
4. Click "Photos" in the sidebar. Expected: "Getting your pictures from the phone", then tabs "Camera"
   and "Screenshots" with counts and thumbnails.
5. Open a photo. Click "Copy". Expected: "Picture copied"; it pastes as an image.
6. Click "Save to Downloads". Expected: "Saved to Downloads/...".
7. Take a new photo on the phone, click "Refresh". Expected: it is first in "Camera".

If it fails, capture: A, C. If it says "Your phone didn't share its files", screenshot the phone's
Filesystem expose settings.

### 13. Files, Contacts and Keyboard pages (Q35)

1. Click "Files". Click "Internal storage". Expected: the phone's folders, sortable by Name, Size, Date.
2. Open a folder, click "Upload files", pick a file. Expected: it appears in the folder (also on the phone).
3. "New folder", "Rename" and "Delete" on a test item. Expected: each shows on the phone.
4. Click a file's "Save". Expected: "Saved to ...".
5. Click "Calls", then "Contacts" at the top (or the + for a new message, then "All contacts"). Type a name in "Search names or numbers". Expected: matches with "Text", "Call",
   "Copy number". Click "Text": a new message to that person opens.
6. On the phone: KDE Connect, this computer, Plugin settings, turn on "Remote keyboard"; in Android's
   keyboard settings enable "KDE Connect Remote Keyboard"; open a text field on the phone and switch to
   that keyboard.
7. Click "Settings", then the "Keyboard" tab in Tether. Expected: "Your phone is ready. Select a text field on it, then type below."
8. Click the box and type a sentence, then "Send Enter". Expected: the text appears on the phone.

If it fails, capture: A, C.

### 14. The phone controls this computer (Q35)

Settings, Phone access: turn on "Run commands", "Control the mouse and keyboard", "Lock the screen",
"Change the volume" and "Ring this computer". Each also needs its plugin on in KDE Connect on the phone.

1. Remote input: on the phone, open this computer, "Remote input". Move a finger. Expected: the laptop's
   pointer moves; a tap clicks; two fingers scroll; the keyboard button types on the laptop. On Wayland
   this needs `ydotool`, `wtype` or `dotool` installed.
2. Presentation remote: open a slideshow on the laptop. On the phone, "Presentation remote", tap next
   and previous. Expected: the slides change.
3. Run commands: in Settings, Phone access, "Commands your phone can run", add Name `Say hi` and Shell
   command `notify-send "Hello from the phone"`, click "Add command". On the phone, "Run command".
   Expected: "Say hi" is listed; tapping it shows the pop-up on the laptop.
4. Lock: on the phone, the lock action for this computer (some app versions don't have it). Expected:
   the laptop's screen locks.
5. Volume: on the phone, the volume control for this computer (in "Multimedia control" or "System
   volume"). Expected: moving it changes the laptop's volume; mute works.
6. Ring this computer: on the phone, "Ring" for this computer. Expected: the laptop plays a sound, a pop-up
   "Find this computer" with "Found it", and "Your phone is finding this computer" with "Stop" in the
   window. Click "Found it": the sound stops.
7. Turn one switch off in Settings, Phone access (for example "Lock the screen") and try it again.
   Expected: nothing happens on the laptop.

If it fails, capture: A, C, `echo $XDG_SESSION_TYPE`, and for volume `which wpctl pactl`.

### 15. Music both ways (Q35)

1. Play music on the phone. Expected: a player card in Tether's sidebar with the song and its art.
   Play, pause and next work from the card, from Ctrl+K and from the laptop's media keys.
2. Run `tether media toggle`. Expected: the phone's music pauses or plays.
3. Play music on the laptop. On the phone, "Multimedia control", pick the laptop's player. Expected:
   title and album art show on the phone; play, pause, next and seek control the laptop.
4. Settings, Calls, "During phone calls": "Desktop players" set to "Pause when the phone rings". With
   music on the laptop, call the phone from another phone. Expected: the music pauses when it rings and
   plays again after the call ends.
5. Turn on "Mute instead of pausing" and repeat. Expected: the music goes silent and comes back at its
   old volume.

If it fails, capture: A, C, and the player's name (`playerctl -l` if installed).

### 16. Battery and signal

1. Expected in the sidebar: the phone's battery percentage and "Charging" when plugged in, and its
   network type (for example "LTE") with signal bars.
2. Let the phone drop under 15% (or check next time it is low). Expected: "Low battery".
3. On the phone, look at this computer in KDE Connect. Expected: the laptop's battery shows, and it
   changes when you plug or unplug the laptop.

If it fails, capture: A, C.

### 17. This computer's notifications on the phone (Q35)

1. Settings, Notifications, "To your phone": turn on "Send this computer's notifications to the phone".
2. Run `notify-send "Test" "From the laptop"`. Expected: it appears on the phone.
3. Dismiss it on the phone. Expected: nothing breaks on the laptop.
4. Add `notify-send` to "Apps that stay on this computer" (or any app name), "Save", trigger one from it.
   Expected: it doesn't reach the phone. Clear the list.
5. Tether's own pop-ups (for example a received file). Expected: never sent to the phone.

If it fails, capture: A, C.

### 18. Devices page checklist (Q35)

1. Click "Settings", then the "Devices" tab. Expected: your phone with "Connected", its battery and signal, and "Phone features"
   with "N working · M to set up".
2. Turn off "Contacts Synchronizer" in KDE Connect's Plugin settings on the phone. Reopen the Devices
   page. Expected: Contacts is not in the working list, and "How to turn it on" names the right switch.
   Turn it back on.
3. Click "Show all ... features and their switches". Expected: every line matches what the phone has on.

If it fails, capture: A and a screenshot of the Devices page and the phone's Plugin settings.

### 19. Finding the phone on networks that block discovery (Q35)

This needs a network that blocks broadcast (some office, hotel or guest Wi-Fi). Skip if you have none.

1. Settings, Connection: check "Find phones with mDNS" is on.
2. Join both devices to that network. Expected: the phone connects without typing an address.
3. If it doesn't: under "Phone's address", type the phone's IP address and click "Add address". Expected:
   the phone connects within 30 seconds.

If it fails, capture: A, C, and whether the network has client isolation.

### 20. Phone apps: pairing (Q25/Q26b/Q34)

1. Click "Apps". If it asks for the helper, click "Download helper (18 MB)" (or run the install command it
   shows, then "Check again").
2. Follow the steps on screen: Developer options, then Wireless debugging, then on the phone "Pair device
   with QR code", and scan the code in Tether. Expected: "Pairing with your phone", "Connecting to your
   phone", then the app grid under "Apps".
3. Pair by code instead: "Set up again", then "Pair with a code instead". On the phone tap "Pair device
   with pairing code", type the 6 digits in "Wi-Fi pairing code", click "Pair". Expected: the app grid.
4. If it can't find the phone: "Enter the address yourself" and type the IP address and port shown on the
   phone's pairing screen.
5. Reconnect: turn Wireless debugging off and on (or restart the phone and turn it on again). Expected:
   "Reconnecting to your phone", then the grid, without pairing again.

If it fails, capture: A, E, C, and a photo of the phone's Wireless debugging screen (hide the codes).

### 21. Phone apps: windows (Q38)

1. Click an app tile. Expected: "Opening <app>", then the app in its own window on the laptop, with sound.
2. Click the same tile again. Expected: "<app> is already open in its own window"; no second window.
3. Open a second app. Expected: both windows side by side, both listed under "Open now".
4. Click the x next to one under "Open now". Expected: that window closes.
5. Click "Phone screen". Expected: the whole phone screen in a window.
6. Click the pin on a tile. Expected: "<app> is in your app menu"; it opens from the laptop's app menu.
   Click the pin again to remove it.
7. Run `tether apps` and `tether apps <app name>`. Expected: a list, then that app opens.

Android 9 and older share one "Phone screen" window; only check that with such a phone. On Arch, Fedora
and openSUSE without scrcpy, the Apps page shows a `sudo pacman`, `dnf` or `zypper` command with "Copy".

If it fails, capture: A, E, D.

### 22. Tray icon (Q10)

Do the steps on every desktop you use: i3 (i3bar), KDE Plasma, and GNOME with the "AppIndicator and
KStatusNotifierItem Support" extension.

1. Expected: the Tether icon in the tray or panel, one colour on GNOME and KDE.
2. Hover it. Expected: "<phone>: <N>% battery", the unread count, and "Right-click for more, including
   Quit Tether" (KDE and GNOME).
3. Left-click. Expected: the window opens.
4. Right-click. Expected: "Open Tether", "Ring my phone", "Send files...", "Pause notification pop-ups",
   "Quiet mode", "Quit Tether". Try each.
5. Get an unread text. Expected: a badge with the count on the icon, and on the dock icon where the dock
   supports it.
6. GNOME without the extension: Settings, General shows "Tray icon" with "Get the extension" and "Close
   this note".

If it fails, capture: A, a screenshot of the bar and the open menu, and the desktop's name and version.

### 23. Upgrading over a running older version (Q31)

1. Install the previous release and open it. Pair if needed. Leave it running.
2. Install the new package over it, without logging out.
3. Open Tether from the app menu. Expected: within a few seconds the window shows the new version's
   screens and behaviour; Settings, General shows "Tether <new version>".
4. Run `tether --version` and compare with Settings, General. Expected: the same version.
5. Log out and in. Expected: still the new version, and the phone reconnects.

If it fails, capture: A, D (it prints "background service is version ..." when it replaces an old one).

### 24. The window as a whole (Q41)

Use it for a day and note anything that feels off.

1. Settings has tabs "General", "Devices", "Notifications", "Calls", "Phone access", "Keyboard", "Sharing",
   "Connection", "Features", "Agents"; Left and Right arrow keys move between them.
2. The notifications panel is closed when the window opens. The bell next to the phone's name opens it over
   any page, with the count on the bell; Escape, its close button or a click outside closes it.
3. Drag the edges between columns. Expected: they resize and keep their width after a restart.
   Double-click an edge, or Settings, General, "Column widths", "Reset", to go back.
4. Ctrl+K opens commands; "Quit Tether" is there and in Settings, General.
5. Everything works with the keyboard alone (Tab, arrows, Enter, Escape).

If it fails, capture: a screenshot and a sentence on what felt wrong.

## Calls

Calls go through the laptop over Bluetooth hands-free, handled by PipeWire (1.4 or newer). KDE Connect
alone only reports calls. You need a second phone (or a friend) to call you and to be called. Have the
laptop's speakers or a headset on so you can hear the call.

**Calls capture set** (use it with A and C whenever a call step fails). Run these in a terminal on the
laptop while the problem is showing (during the call if it's about a call):

```sh
tether call > ~/calls-status.txt
tether status >> ~/calls-status.txt
busctl --user tree org.pipewire.Telephony > ~/calls-tree.txt 2>&1
busctl --user call org.pipewire.Telephony /org/pipewire/Telephony org.freedesktop.DBus.ObjectManager GetManagedObjects > ~/calls-objects.txt 2>&1
for p in $(busctl --user tree --list org.pipewire.Telephony | grep -E '/ag[0-9]+$'); do busctl --user call org.pipewire.Telephony "$p" org.freedesktop.DBus.ObjectManager GetManagedObjects; done >> ~/calls-objects.txt 2>&1
pipewire --version > ~/calls-pipewire.txt; wpctl status >> ~/calls-pipewire.txt 2>&1
journalctl --user -u pipewire -u wireplumber --since "30 min ago" --no-pager > ~/calls-pipewire-log.txt
bluetoothctl info > ~/calls-bluetooth.txt
```

For anything that changes over time (a call that doesn't show up, a button that does nothing), also
record what PipeWire said on the bus while you repeat the step, then press Ctrl+C:

```sh
dbus-monitor --session "sender='org.pipewire.Telephony'" > ~/calls-monitor.txt
```

These files hold phone numbers. Share them only with whoever fixes the bug.

### C1. Set up Bluetooth for calls

1. In Tether, open Settings, Calls. Expected: "Calls through this computer" says "Not set up yet" with
   "Show the steps" (or "Ready" if the phone is already connected for calls).
2. Click "Show the steps" and note which steps it shows.
3. On the laptop, open Bluetooth settings and pair the phone. On the phone, accept the pairing and allow
   "Phone calls" (and Contacts if asked).
4. On the phone, open Settings, Connections, Bluetooth, tap the gear next to the laptop, and check that
   "Calls" is on.
5. Back in Tether, Settings, Calls. Expected: "Ready" within 5 seconds, without restarting anything.
6. In a terminal, run `tether call`. Expected: "No call right now."

If it fails, capture: A, the calls capture set, and which steps Tether showed in step 2.

### C2. Answer from the window

1. From the second phone, call your phone. Expected: Tether shows the caller (name from your contacts,
   or the number) with "Incoming call", "Answer", "Decline" and "Text"; a desktop pop-up "Incoming call"
   shows too; KDE Connect's own plain "Incoming call" pop-up does not.
2. Click "Answer" in the window. Expected: the phone stops ringing, the card shows a running timer and
   "Sound on your phone" or "Sound on this computer".
3. If it says "Sound on your phone", click "Use this computer". Expected: "Sound on this computer", and you
   hear the caller on the laptop and they hear you through the laptop's microphone.
4. Click "Hang up". Expected: both phones end the call; the card goes.

If it fails, capture: A, C, the calls capture set (with `dbus-monitor` running during step 2).

### C3. Decline, and decline with a text

1. Call your phone again, click "Decline". Expected: the caller hears it end (or goes to voicemail); the
   card and pop-up go.
2. Call again, click "Text", then "On my way." Expected: the call is declined, Tether shows "Sending
   your text to ...", and the second phone gets the text.
3. Call again, click "Text" and type your own reply. Expected: same, with your words.

If it fails, capture: A, C, the calls capture set.

### C4. Dial and hang up

1. Press Ctrl+K, type "Call a number", Enter, type the second phone's number with spaces or dashes (for
   example `(555) 010-9999`), Enter. Expected: your phone dials it, the card shows "Calling" then the
   timer once answered.
2. Answer on the second phone, talk for a few seconds, then click "Hang up" in Tether.
3. Repeat from a contact: open a conversation and use its Call button.
4. Try a number with a leading `+` and country code. Expected: it dials.
5. Type letters ("call me") as the number. Expected: Tether says "That isn't a phone number" and nothing
   is dialled.

If it fails, capture: A, C, the calls capture set.

### C5. Mute

1. During a call with the sound on the laptop, click "Mute". Expected: the button turns to "Unmute",
   "Microphone off" shows, and the other person can no longer hear you.
2. Click "Unmute". Expected: they hear you again.
3. Click "Mute" again, then let the other side hang up. Expected: after the call, the laptop's
   microphone is on again (check in the system's sound settings or `wpctl status`).
4. Mute the microphone from the system's sound settings before a call, then take a call and hang up.
   Expected: Tether shows "Microphone off" during the call, and the microphone stays muted afterwards.

If it fails, capture: A, C, the calls capture set, and `wpctl get-volume @DEFAULT_AUDIO_SOURCE@` before
and after.

### C6. Keypad tones

1. Call your own voicemail (or any number with a menu, like a bank's line) from Tether.
2. When the menu speaks, click "Keypad" and press the keys it asks for (for example your PIN, then `#`).
   Expected: the menu reacts to each key.
3. Close the keypad, open it again and type the keys on the laptop's keyboard instead. Expected: same.
4. Run `tether call keys 1` during the call. Expected: "Sent 1." and the menu reacts.

If it fails, capture: A, C (keys are logged at debug level), the calls capture set, and which keys the
menu missed.

### C7. Second call: waiting and switching

1. Start a call with the second phone and answer it.
2. From a third phone (or ask a friend), call you. Expected: a "Call waiting" card and pop-up with
   "Answer".
3. Click "Answer". Expected: the first call shows "On hold", the new one is live.
4. On the held call, click "Switch to this call". Expected: the calls swap; each caller only hears you when
   theirs is the live one.
5. Hang up one call, then the other.

If it fails, capture: A, C, the calls capture set (with `dbus-monitor` running).

### C8. Desktop pop-up buttons (GNOME and KDE)

Do this on each desktop you have. Close the Tether window first.

1. Call your phone. Expected: a pop-up "Incoming call" with "Answer", "Decline", "Text" (GNOME may show
   only some buttons, the rest under the pop-up's arrow).
2. Click "Answer" on the pop-up. Expected: the call is answered; the pop-up goes.
3. Call again, click "Decline" on the pop-up. Expected: the call is declined.
4. Call again, click "Text". Expected: the call is declined and Tether opens a new message to the caller.
5. Call again and answer on the phone itself. Expected: the pop-up goes away on its own.
6. Call again and let the caller hang up before you answer. Expected: the pop-up goes away, then a
   "Missed call" pop-up shows (see C10).

If it fails, capture: A, C, the desktop's name and version, and a photo of the pop-up.

### C9. Tray and `tether call`

1. Call your phone. Right-click the tray icon. Expected: "Answer <caller>" and "Decline" rows after
   "Open Tether", and the tooltip's first line names the call.
2. Click "Answer <caller>". Expected: answered; the rows become "Hang up on <caller>" and "Mute the
   microphone".
3. Click "Mute the microphone" (it gets a check), then "Hang up on <caller>".
4. In a terminal, while a call rings: `tether call` (expected: `incoming: <caller>`), then
   `tether call pickup` (answers), `tether call mute` ("Microphone off."), `tether call mute` again
   ("Microphone on."), `tether call here` (sound to the laptop), `tether call pickup` (hangs up).
5. `tether call <the second phone's number>`. Expected: "Calling ..." and the phone dials.
6. While a call rings: `tether call decline`. Expected: declined.

If it fails, capture: A, C, the calls capture set, and the command's exact output.

### C10. Missed calls

1. With Bluetooth calls "Ready", let a call ring out. Expected: a "Missed call" pop-up with "Call back" and
   "Send a text".
2. Click "Call back". Expected: the phone dials the caller.
3. Miss another call, click "Send a text". Expected: Tether opens a new message to that number.
4. Turn Bluetooth off on the laptop and miss a call. Expected: the pop-up has only "Send a text".

If it fails, capture: A, C.

### C11. Bluetooth or PipeWire going away

1. During a call, turn off Bluetooth on the phone. Expected: the call card goes from Tether (the call
   carries on on the phone), Settings, Calls says it's not ready, and if Tether had muted the microphone,
   it's back on.
2. Turn Bluetooth back on and let the phone reconnect. Expected: "Ready" again within a few seconds.
3. Run `systemctl --user restart pipewire wireplumber`. Expected: "Ready" again within 10 seconds, and a
   new call rings in Tether.
4. During a call muted from Tether, quit Tether (tray, "Quit Tether"), open it again, and hang up.
   Expected: the microphone comes back on after the call.
5. If you have two phones that can pair over Bluetooth: connect both for calls and call the one that is
   not paired with KDE Connect. Expected: the call still shows in Tether and can be answered.

If it fails, capture: A, C, the calls capture set (before and after).

## Results

Copy this table, fill it in, and send it back with the captured files.

| # | Feature | Pass / fail | Note |
| --- | --- | --- | --- |
| - | Tether version, laptop desktop and session (X11 or Wayland) | | |
| S | Smoke test | | |
| 1 | Install and start at login | | |
| 2 | Pairing both ways, by address | | |
| 3 | Samsung battery setting | | |
| 4 | Texts | | |
| 5 | Picture messages | | |
| 6 | Notifications, reply, actions, dismiss both ways | | |
| 7 | Clipboard both ways | | |
| 8 | Files and links, laptop to phone | | |
| 9 | Files and links, phone to laptop | | |
| 10 | Reconnect: phone asleep, suspend, Wi-Fi change, restarts | | |
| 11 | Scheduled texts and quiet mode | | |
| 12 | Screenshots and Photos | | |
| 13 | Files, Contacts, Keyboard pages | | |
| 14 | Remote input, presentation, commands, lock, volume, ring this computer | | |
| 15 | Music both ways, pause on calls | | |
| 16 | Battery and signal, laptop battery on the phone | | |
| 17 | Laptop notifications on the phone | | |
| 18 | Devices page checklist | | |
| 19 | Networks that block discovery | | |
| 20 | Phone apps pairing: QR, code, reconnect | | |
| 21 | Phone app windows | | |
| 22 | Tray: i3, KDE, GNOME | | |
| 23 | Upgrade over a running older version | | |
| 24 | Window as a whole | | |
| C | Calls (see the Calls section) | | |
