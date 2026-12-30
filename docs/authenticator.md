# Two-factor codes: the phone's authenticator on the computer

The Tether app for Android (the phone app, [companion-app.md](companion-app.md)) also keeps two-factor
accounts (TOTP and HOTP). The computer shows their codes on the Codes page, in Ctrl+K and with
`tether code <search>`, but never holds a secret: it asks the phone for a code and gets back the code and
the seconds it has left. This works without the accessibility service; only phone apps need that.

## What the user does

1. Install the Tether app on the phone (the Codes page sends the download page over KDE Connect).
2. On the Codes page, "Send pairing link", then tap the notification on the phone and Allow. This is the
   same pairing as phone apps; one pairing covers both.
3. Add accounts, either place:
   - On the phone: Codes > Scan (camera), Enter key, or Import (a file, or Share from another app's
     export straight to the Tether app).
   - On the computer: Codes > Add accounts: paste `otpauth://` links, "Import an export file", or "Scan
     a QR code on this screen" (a QR code shown on a website's 2FA setup page). The accounts go to the
     phone; nothing is kept on the computer.
4. On the phone, follow Tether's setup steps: allow notifications (the phone asks there before sending
   an agent a code) and background use (see Battery). The screen-sharing step is optional for codes:
   Skip leaves it off, and the overview offers it later.
5. Click a code (or Enter) to copy it. It leaves the clipboard after 30 seconds.

Settings > Features > Two-factor codes turns the whole thing off on the computer: the Codes page, its
Ctrl+K entries, `tether code` and the agents' tool go. Phone apps off leaves codes (and pairing the phone
app from the Codes page) working.

Moving from Aegis: in Aegis, Settings > Import & Export > Export, choose encrypted or not, then Share to
Tether (or save the file and use Import). The app asks for the vault password if there is one,
shows the accounts, marks the ones it already has, and adds the rest.

## Import formats

One importer on the phone (`Importer.kt`) sniffs the format; the computer sends file bytes to it as they
are, so both places read the same formats. Every import shows a preview first; accounts whose secret and
type are already on the phone are marked and skipped. Errors name the format and what is wrong.

| App | Plain | Encrypted | How |
| --- | --- | --- | --- |
| Aegis | yes | yes | Vault JSON (`docs/vault.md` upstream): password slots (scrypt) unwrap the master key, AES-256-GCM over the db. Biometric slots are skipped. Icons and groups are ignored; HOTP is kept; Steam entries are left out and named in the preview |
| 2FAS | yes | yes | `.2fas` JSON; encrypted `servicesEncrypted` is `data:salt:iv`, PBKDF2-SHA256 10 000 rounds, AES-256-GCM |
| andOTP | yes | yes | Plain JSON array; `.json.aes`: iterations, salt, IV, AES-256-GCM with PBKDF2-SHA1; the old format (key = SHA-256 of the password) too |
| Google Authenticator | yes | n/a | "Transfer accounts" QR codes (`otpauth-migration://`): several QR codes in a batch are collected until all parts are in |
| FreeOTP+ | yes | n/a | JSON with byte-array secrets |
| Ente Auth | yes | no | Plain text export (one `otpauth://` per line). Encrypted export: a clear error asking for the plain one |
| Proton Authenticator | yes | no | JSON, `entries[].content.uri` |
| Bitwarden | yes | no | JSON, `items[].login.totp` (`otpauth://`, a bare base32 key, or `steam://`, which is left out). Password-protected export: a clear error |
| Anything else | yes | n/a | Any text with `otpauth://` lines (many apps export this) |

Not supported: Steam Guard codes (a different code alphabet), apps with no export (Microsoft
Authenticator, for one), and encrypted Ente and Bitwarden exports (the error asks for the plain export).

Supported codes: SHA1, SHA256, SHA512; 6 to 8 digits; any period (30 and 60 s in practice); HOTP counters
(the phone advances the counter on each request).

**Backup.** Codes > "Save an encrypted backup" writes an encrypted Aegis vault (scrypt N=2^15 r=8 p=1, a random master key,
AES-256-GCM), so the accounts can always go back to Aegis or come back to Tether. A password of at
least 8 characters is required.

## Design

- **Secrets stay on the phone.** The vault is a JSON list encrypted with an AES-256-GCM key in the Android
  Keystore, in `noBackupFilesDir/codes.vault`, excluded from cloud backup and device transfer
  (`data_extraction_rules.xml` and `fullBackupContent="false"`). The screens that show codes are `FLAG_SECURE`
  (no screenshots, blank in Recents; a debug build skips it when `files/allow-screenshots` exists, for
  tests). Copy on the phone marks the clip sensitive.
- **Codes only cross.** `codes` returns accounts without secrets (and current codes when allowed); `code`
  returns one code, its seconds left, period and the next code (so the page doesn't stall at the turn).
- **Who asks.** Every request carries `from`: `window`, `cli` or `agent`, which the phone shows when it
  asks. Missing or unknown means `agent`. AI agents reach codes only through `tether mcp`'s
  `get_two_factor_code`, behind "Let agents use my phone" (off by default) and "Two-factor codes" (on by
  default) in Settings > Agents, which always asks as `agent` (docs/agents.md).
- **When the phone asks.** When the request has `confirm: true` or the phone's "Confirm on this phone
  before sending a code" is on (off by default). The computer sets `confirm` for agents when "Ask on my
  phone before an agent gets a code" is on (off by default; owner's decision, 2026-12-12: agents get codes
  without asking, like the window). A phone app from before `confirm` still asks for every agent request,
  whatever the computer says; a computer from before it never sets it. Asking is a notification with Send
  (needs the phone unlocked, `setAuthenticationRequired` on Android 12+) and Don't send; no answer in 60 s
  is no. With the app's notifications off it can't ask, so it answers at once with that reason. When
  confirming is needed, `codes` leaves out current codes.
- **Always reachable.** A foreground service (type `connectedDevice`, a quiet notification) runs the
  connection while codes are on and a computer is paired; it starts again after a reboot or app update.
  While the accessibility service is on it doesn't run, so there is no notification: that service keeps the
  same listener (port 1765) open, and hands back when it is turned off.
- **Computer side.** `crates/tether/src/codes/`: API methods `codes_status`, `codes_list`, `code_get`,
  `code_copy`, `codes_import`, `codes_scan_screen`. Copy puts the code on the clipboard, marked to stay
  out of clipboard history (KDE/GNOME managers honour `x-kde-passwordManagerHint`), clears it after 30 s if
  it is still the code, and clipboard sync never sends it to the phone (compared by hash). With no
  clipboard (a terminal over SSH) the code still comes back, marked not copied, rather than asking the
  phone a second time. Screen scanning
  uses the desktop portal on Wayland and X11 directly, decodes with `rqrr`, and keeps the found links in
  memory for 5 minutes for the "Add" step.
- **Phone lock.** "Unlock to see codes on this phone" (off by default) asks for the
  phone's biometric or PIN when the Codes screen opens, with a 30 s grace period.

## Wire protocol

Over the phone app's link (pinned TLS, HMAC handshake: companion-app.md). The phone's hello has
a `features` list. `codes` means the app understands code requests. The phone checks the switch on
each request because the screen session may stay open across a settings change. Switching it off also
cancels pending confirmations. `screen` requires consent and a running accessibility service. For old
apps that omit the list the computer assumes `["screen"]`.

| Request | Answer |
| --- | --- |
| `{"type":"codes","id","current":bool,"from","confirm":bool}` | `{accounts:[{id,type,issuer,name,digits,period,code?,left?,next?}],confirm}` |
| `{"type":"code","id","account","from","confirm":bool}` | `{kind:"totp"\|"hotp",code,digits,left?,period?,next?}`, or `{ok:false,denied:true}` |
| `{"type":"codes-import","id","data":base64,"password"?,"save":bool}` | `{format,accounts:[{issuer,name,type,duplicate}],skipped,new,part?,parts?,added?}`, or `{ok:false,needsPassword,wrongPassword,format,error}` |

The account kind in `code` answers is `kind`, not `type`: the phone's reply helper sets `type` to `result`.
The phone limits code requests to 30 a minute per computer.

## Threat model

| Who | What they can do | What stops worse |
| --- | --- | --- |
| Someone on the same Wi-Fi | See that two devices talk on 1765 | TLS with both certificates pinned; without the computer's key and the pairing secret they can't connect or answer as the phone |
| A recorded request replayed | Nothing | TLS sessions don't replay; the handshake proof is bound to both certificates |
| A program on the computer, as the user | Ask the daemon for codes, like the user can | Same trust as the user's own session (the daemon's socket is the user's). Agents are confirmed on the phone only with "Ask on my phone before an agent gets a code"; turn on "Confirm on this phone" to confirm everything |
| A stolen computer | Ask for codes while the phone is near and connected | No secrets on disk to copy; Remove the computer on the phone, or turn on confirming |
| A stolen phone | Open the Tether app | The phone's lock screen; turn on the app lock for a second gate. The vault key can't leave the Keystore |
| Cloud backup, device transfer | Nothing | The vault is excluded from both |
| Logs, notification history, caches | Nothing | Codes and secrets are never logged above debug, never in notification text (the confirm notification names the account only, private on the lock screen), never in the window's storage |

## Battery

Android stops background apps; a stopped app can't answer the computer. Codes walks the user through
the same battery settings as screen control. Samsung One UI also has "Sleeping apps"
and "Deep sleeping apps" (Settings > Battery > Background usage limits); Tether must not be in
either, and Codes says so. Notifications must be allowed on Android 13+, or the confirm request can't
show; Codes asks for that too.

## Tests

- Rust: `cargo test -p tether-core otp` (RFC 4226 and 6238 vectors, otpauth and migration parsing),
  `cargo test -p tether --test screen_e2e two_factor` (daemon against the stand-in app: pairing, list
  without secrets, codes, confirming, import preview and duplicates, HOTP counter),
  `cargo test -p tether --bin tether codes` (QR decode from a synthetic screenshot, clipboard hash).
- Android: `./gradlew testDebugUnitTest` (Otp, Crypto with RFC 7914 scrypt and RFC 6070 PBKDF2 vectors,
  Importer for every format above). Fixtures in `app/src/test/resources/import/` come from
  `testing/codes/make_fixtures.py` (made-up secrets).
- Window: `testing/ui/wd.sh testing/ui/test_codes.py`.
- Fake phone: `FAKE_SCREEN_CODES` (otpauth links to start with), `FAKE_SCREEN_CONFIRM=deny`,
  `FAKE_SCREEN_CONTROL` file (`confirm-all deny|allow`).
