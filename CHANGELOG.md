# Tether 1.6.0

## Let an agent use the phone screen

You can ask Claude Code or Codex to look at a shared screen, for example to explain an
unfamiliar setting. In **Settings → Agents**, choose **View phone screen** for pictures.
**Control phone screen** separately allows taps, swipes, typing, Back and Home. Both start
off, even if you already use an agent. Set up the Android companion on the Apps page and
approve sharing on the phone. Stop sharing on Android to end the session.

Screenshots can expose private messages and sign-in codes to your agent and its provider.
Screen control can send a message or make a purchase without another prompt. The confirmation
for sending texts covers the messaging tools only.

## Approve a sign-in code for Yggdrasil

On native Linux, [connect Yggdrasil](docs/agents.md#approve-a-yggdrasil-sign-in) to use a
text or authenticator code after the password step. This starts off. Check the site and
agent in Tether and approve each request separately. You can leave agent access off.
This feature needs no new Android build and is unavailable in Flatpak.

## What changes when you update from 1.5.0

- **Review your agent permissions.** Ringing the phone, controlling media and listing or opening
  apps now have separate switches. Turn them back on individually if you used them before.
  Existing choices for messages, files and two-factor codes carry over. Turning off agent access
  cancels pending requests. It cannot undo an action already sent to the phone.
- **Messages.** You can edit or cancel a scheduled text even if the recipient has no conversation yet. If Tether cannot save a new
  scheduled text, it no longer leaves a copy queued to send later.
- **Phone apps.** The desktop window follows phone rotation. After installing the Android
  update, open Tether on the phone and review the new control question. Tap **Agree** to
  resume control even if Accessibility is already on. Choose **Not now** for codes alone.
- **Codes.** The Android app checks imported backups more carefully. Turning off requests from
  the computer also cancels pending code requests.
- **Desktop.** Calls and notifications cope better with a slow desktop service. Tether can
  recover from failed updates.

Update in place through your usual Linux installation method. For the Android app, install
the new direct APK over the previous direct APK. Keep the app installed to preserve pairing
and codes. Make an encrypted backup of your codes before switching installation sources.

[Installation and updates](https://github.com/mh-anwar/tether/blob/main/INSTALL.md) · [Three-step agent setup](https://github.com/mh-anwar/tether/tree/main#use-claude-code-or-codex)
