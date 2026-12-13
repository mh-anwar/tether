"""Writes sample authenticator exports, built from each app's published format, for the importer's
unit tests (android/tether-screen/app/src/test/resources/import). Every key is a made-up test key.

Run: uv run --no-project --with cryptography python testing/codes/make_fixtures.py
Formats and where they are described:
  Aegis      github.com/beemdevelopment/Aegis docs/vault.md (scrypt slots, AES-256-GCM)
  2FAS       github.com/twofas/2fas-android, backup "servicesEncrypted" = data:salt:iv (PBKDF2-SHA256 x10000)
  andOTP     github.com/andOTP/andOTP EncryptionHelper / BackupHelper (.json.aes: iterations|salt|iv|GCM)
  FreeOTP+   github.com/helloworld1/FreeOTPPlus (tokens with signed-byte secrets)
  Proton     Proton Authenticator export (entries[].content.uri)
  Bitwarden  unencrypted JSON export (items[].login.totp)
  Ente Auth  plain text export, one otpauth:// link per line
  Google     otpauth-migration:// protobuf, split into a batch of two QR codes
"""

import base64
import hashlib
import json
import os
import struct
import sys
import uuid
from pathlib import Path

from cryptography.hazmat.primitives.ciphers.aead import AESGCM

OUT = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parents[2] / "android/tether-screen/app/src/test/resources/import")
OUT.mkdir(parents=True, exist_ok=True)
RFC = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"  # "12345678901234567890", RFC 4226/6238
HELLO = "JBSWY3DPEHPK3PXP"
SHOP = "KRSXG5CTMVRXEZLUKN2HE2LOM4"
ICON = base64.b64encode(bytes.fromhex("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d4944415478da63f8cfc0f01f0005000201a1a3a7a50000000049454e44ae426082")).decode()
# Fixed randomness, so the files don't change on every run.
rnd = iter(hashlib.sha256(b"tether fixtures %d" % i).digest() for i in range(1000))
def fixed(n):
    return next(rnd)[:n]
def write(name, data):
    (OUT / name).write_bytes(data if isinstance(data, bytes) else data.encode())

# ---------- Aegis ----------
group = "0f6c5a3e-2b7d-4c3a-9e57-6a1f0d2b9c11"
aegis_db = {
    "version": 3,
    "entries": [
        {"type": "totp", "uuid": "3ae6f1ad-3c4d-4b83-8f66-2d3f2a7a5e01", "name": "me@example.com", "issuer": "GitHub", "note": "work",
         "favorite": True, "icon": ICON, "icon_mime": "image/png", "icon_hash": "x", "groups": [group],
         "info": {"secret": HELLO, "algo": "SHA1", "digits": 6, "period": 30}},
        {"type": "hotp", "uuid": "3ae6f1ad-3c4d-4b83-8f66-2d3f2a7a5e02", "name": "card", "issuer": "Bank", "note": "",
         "favorite": False, "icon": None, "groups": [],
         "info": {"secret": RFC, "algo": "SHA256", "digits": 8, "counter": 5}},
        {"type": "steam", "uuid": "3ae6f1ad-3c4d-4b83-8f66-2d3f2a7a5e03", "name": "gamer", "issuer": "Steam", "note": "",
         "favorite": False, "icon": None, "groups": [], "info": {"secret": SHOP, "algo": "SHA1", "digits": 5, "period": 30}},
        {"type": "totp", "uuid": "3ae6f1ad-3c4d-4b83-8f66-2d3f2a7a5e04", "name": "", "issuer": "Shop", "note": "",
         "favorite": False, "icon": None, "groups": [group], "info": {"secret": SHOP, "algo": "SHA512", "digits": 7, "period": 60}},
    ],
    "groups": [{"uuid": group, "name": "Work"}],
}
write("aegis-plain.json", json.dumps({"version": 1, "header": {"slots": None, "params": None}, "db": aegis_db}, indent=4))

def aegis_encrypted(db, password, n=32768):
    master = fixed(32)
    salt = fixed(32)
    key_nonce = fixed(12)
    derived = hashlib.scrypt(password.encode(), salt=salt, n=n, r=8, p=1, dklen=32, maxmem=128 * 8 * n * 2)
    sealed_key = AESGCM(derived).encrypt(key_nonce, master, None)
    db_nonce = fixed(12)
    sealed_db = AESGCM(master).encrypt(db_nonce, json.dumps(db).encode(), None)
    slots = [
        # A fingerprint slot (Aegis type 2) first: it can't be opened off the phone and must be passed over.
        {"type": 2, "uuid": str(uuid.UUID(bytes=fixed(16))), "key": fixed(32).hex(), "key_params": {"nonce": fixed(12).hex(), "tag": fixed(16).hex()}},
        {"type": 1, "uuid": str(uuid.UUID(bytes=fixed(16))), "key": sealed_key[:-16].hex(),
         "key_params": {"nonce": key_nonce.hex(), "tag": sealed_key[-16:].hex()},
         "n": n, "r": 8, "p": 1, "salt": salt.hex(), "repaired": True, "is_backup": False},
    ]
    return json.dumps({"version": 1, "header": {"slots": slots, "params": {"nonce": db_nonce.hex(), "tag": sealed_db[-16:].hex()}},
                       "db": base64.b64encode(sealed_db[:-16]).decode()}, indent=4)

write("aegis-encrypted.json", aegis_encrypted(aegis_db, "correct horse"))

# ---------- 2FAS ----------
services = [
    {"name": "GitLab", "secret": HELLO, "updatedAt": 1700000000000, "serviceTypeID": "x",
     "otp": {"label": "GitLab:me", "account": "me", "issuer": "GitLab", "digits": 6, "period": 30, "algorithm": "SHA1", "tokenType": "TOTP", "source": "Link"},
     "order": {"position": 0}, "icon": {"selected": "Label", "label": {"text": "GL", "backgroundColor": "Orange"}}},
    {"name": "Shop", "secret": SHOP,
     "otp": {"account": "", "label": "buyer", "digits": 8, "period": 60, "algorithm": "SHA512", "tokenType": "TOTP"}, "order": {"position": 1}},
    {"name": "Valve", "secret": SHOP, "otp": {"account": "gamer", "tokenType": "STEAM", "digits": 5, "period": 30, "algorithm": "SHA1"}, "order": {"position": 2}},
    {"name": "Counter", "secret": RFC, "otp": {"account": "c", "tokenType": "HOTP", "digits": 6, "counter": 3, "algorithm": "SHA1"}, "order": {"position": 3}},
]
write("2fas-plain.2fas", json.dumps({"services": services, "groups": [], "updatedAt": 1700000000000, "schemaVersion": 4, "appVersionCode": 5000000, "appOrigin": "android"}, indent=2))
def twofas_seal(plain, password):
    salt, iv = fixed(256), fixed(12)
    key = hashlib.pbkdf2_hmac("sha256", password.encode(), salt, 10000, 32)
    ct = AESGCM(key).encrypt(iv, plain, None)
    return ":".join(base64.b64encode(x).decode() for x in (ct, salt, iv))
write("2fas-encrypted.2fas", json.dumps({
    "services": [], "groups": [], "updatedAt": 1700000000000, "schemaVersion": 4, "appVersionCode": 5000000, "appOrigin": "android",
    "servicesEncrypted": twofas_seal(json.dumps(services).encode(), "pass1234"),
    "reference": twofas_seal(b"tRViSsLKzd86Hprh4ceC2OP7xazn4rrt4xhfEUbOjxLX8Rc3mkISXE0lWbmnWfggogbBJhtYgpK6fMl1D6mtsy92R3HkdGfwuXbzLebqVFJsR7IZ2w58t938iymwG4824igYy1wi6n2WDpO1Q1P69zwJGs2F5a1qP4MyIiDSD7NCV2OvidXQCBnDlGfmz0J1BAh0qNWKGsXDHFQLk2c1LAiSy3Wjt5WAa8jNcZ0lhafFKIJeDKdQTuHtJLHwrk5rGsxUUTodClV7XFi6LEr3aBhlmvtSB", "pass1234"),
}, indent=2))

# ---------- andOTP ----------
andotp = [
    {"secret": HELLO, "issuer": "GitHub", "label": "me", "digits": 6, "type": "TOTP", "algorithm": "SHA1", "thumbnail": "Github", "last_used": 1, "used_frequency": 0, "period": 30, "tags": ["work"]},
    {"secret": RFC, "issuer": "", "label": "Bank - card", "digits": 6, "type": "HOTP", "algorithm": "SHA1", "thumbnail": "Default", "last_used": 1, "used_frequency": 0, "counter": 2, "tags": []},
    {"secret": SHOP, "issuer": "Steam", "label": "gamer", "digits": 5, "type": "STEAM", "algorithm": "SHA1", "thumbnail": "Steam", "last_used": 1, "used_frequency": 0, "period": 30, "tags": []},
]
write("andotp-plain.json", json.dumps(andotp))
iterations, salt, iv = 140000, fixed(12), fixed(12)
key = hashlib.pbkdf2_hmac("sha1", b"andpass", salt, iterations, 32)
write("andotp-encrypted.json.aes", struct.pack(">i", iterations) + salt + iv + AESGCM(key).encrypt(iv, json.dumps(andotp).encode(), None))

# ---------- FreeOTP+ ----------
def signed(b):
    return [x - 256 if x > 127 else x for x in b]
write("freeotp-plus.json", json.dumps({
    "tokenOrder": ["GitHub:me", "Bank:card"],
    "tokens": [
        {"algo": "SHA1", "counter": 0, "digits": 6, "issuerExt": "GitHub", "issuerInt": "GitHub", "label": "me", "period": 30, "secret": signed(base64.b32decode(HELLO)), "type": "TOTP"},
        {"algo": "SHA256", "counter": 9, "digits": 8, "issuerExt": "Bank", "label": "card", "period": 30, "secret": signed(b"12345678901234567890"), "type": "HOTP"},
    ],
}))

# ---------- Proton Authenticator ----------
write("proton.json", json.dumps({"version": 1, "entries": [
    {"id": "e1", "content": {"id": "c1", "uri": f"otpauth://totp/GitHub:me?secret={HELLO}&issuer=GitHub&algorithm=SHA1&digits=6&period=30", "entry_type": "Totp", "name": "GitHub"}, "note": None},
    {"id": "e2", "content": {"id": "c2", "uri": f"otpauth://totp/shopper?secret={SHOP}&algorithm=SHA256&digits=6&period=30", "entry_type": "Totp", "name": "Shop"}, "note": "x"},
    {"id": "e3", "content": {"id": "c3", "uri": "steam://ABCDEF", "entry_type": "Steam", "name": "Steam"}, "note": None},
]}))

# ---------- Bitwarden ----------
write("bitwarden.json", json.dumps({"encrypted": False, "folders": [], "items": [
    {"id": "i1", "type": 1, "name": "GitHub", "favorite": False, "login": {"username": "me", "password": "not-read", "totp": f"otpauth://totp/GitHub:me?secret={HELLO}&issuer=GitHub"}},
    {"id": "i2", "type": 1, "name": "Mail", "favorite": False, "login": {"username": "you@example.com", "password": "not-read", "totp": "krsx g5ct mvrx ezlu kn2h e2lo m4"}},
    {"id": "i3", "type": 1, "name": "Game", "login": {"username": "g", "totp": "steam://ABCDEF"}},
    {"id": "i4", "type": 1, "name": "No 2FA", "login": {"username": "x", "password": "y", "totp": None}},
    {"id": "i5", "type": 2, "name": "A note", "secureNote": {"type": 0}},
]}))

# ---------- Ente Auth (plain text) ----------
write("ente-plain.txt", "\n".join([
    f"otpauth://totp/GitHub:me?secret={HELLO}&issuer=GitHub&algorithm=SHA1&digits=6&period=30&codeDisplay=%7B%22pinned%22%3Afalse%2C%22trashed%22%3Afalse%7D",
    f"otpauth://hotp/Bank:card?secret={RFC}&issuer=Bank&counter=7&algorithm=SHA1&digits=6",
    "",
]) + "\n")

# ---------- Google Authenticator: one export in two QR codes ----------
def varint(n):
    out = b""
    while True:
        b = n & 0x7f
        n >>= 7
        if n:
            out += bytes([b | 0x80])
        else:
            return out + bytes([b])
def field_bytes(f, b):
    return varint(f << 3 | 2) + varint(len(b)) + b
def field_int(f, n):
    return varint(f << 3) + varint(n)
def otp(secret, name, issuer, algo=1, digits=1, kind=2, counter=0):
    return field_bytes(1, secret) + field_bytes(2, name.encode()) + field_bytes(3, issuer.encode()) + field_int(4, algo) + field_int(5, digits) + field_int(6, kind) + field_int(7, counter)
def migration(params, index, size, batch):
    payload = b"".join(field_bytes(1, p) for p in params) + field_int(2, 1) + field_int(3, size) + field_int(4, index) + field_int(5, batch)
    from urllib.parse import quote
    return "otpauth-migration://offline?data=" + quote(base64.b64encode(payload).decode(), safe="")
write("google-batch-1.txt", migration([otp(base64.b32decode(HELLO), "GitHub:me", "GitHub"), otp(b"12345678901234567890", "card", "Bank", algo=2, digits=2, kind=1, counter=4)], 0, 2, 1234567) + "\n")
write("google-batch-2.txt", migration([otp(base64.b32decode(SHOP + "======"), "buyer", "Shop"), otp(b"abcdefghij", "legacy", "Old", algo=4)], 1, 2, 1234567) + "\n")
print(f"wrote {len(list(OUT.iterdir()))} files to {OUT}")
