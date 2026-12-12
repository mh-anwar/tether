// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.json.JSONArray
import org.json.JSONObject
import java.util.Base64
import java.util.UUID

/**
 * The encrypted backup: an Aegis vault (Aegis docs/vault.md, db version 2) protected by a password,
 * so it opens in Aegis as well as in Tether. A random master key encrypts the accounts with
 * AES-256-GCM; the password, through scrypt (N=2^15, r=8, p=1, Aegis's own settings), encrypts the
 * master key in one password slot.
 */
object Backup {
    private const val N = 1 shl 15
    private const val R = 8
    private const val P = 1

    fun export(accounts: List<Account>, password: String, n: Int = N): ByteArray {
        val entries = JSONArray()
        for (a in accounts) {
            val info = JSONObject().put("secret", a.secret).put("algo", a.algo).put("digits", a.digits)
            if (a.kind == "hotp") info.put("counter", a.counter) else info.put("period", a.period)
            entries.put(
                JSONObject().put("type", a.kind).put("uuid", UUID.randomUUID().toString())
                    .put("name", a.name).put("issuer", a.issuer).put("note", "").put("favorite", false)
                    .put("icon", JSONObject.NULL).put("group", JSONObject.NULL).put("info", info),
            )
        }
        val db = JSONObject().put("version", 2).put("entries", entries).toString().toByteArray(Charsets.UTF_8)

        val master = Crypto.randomBytes(32)
        val salt = Crypto.randomBytes(32)
        val keyNonce = Crypto.randomBytes(12)
        val derived = Crypto.scrypt(password.toByteArray(Charsets.UTF_8), salt, n, R, P, 32)
        val sealedKey = Crypto.gcmSeal(derived, keyNonce, master)
        val dbNonce = Crypto.randomBytes(12)
        val sealedDb = Crypto.gcmSeal(master, dbNonce, db)
        fun body(b: ByteArray) = b.copyOfRange(0, b.size - 16)
        fun tag(b: ByteArray) = b.copyOfRange(b.size - 16, b.size)

        val slot = JSONObject()
            .put("type", 1).put("uuid", UUID.randomUUID().toString())
            .put("key", Crypto.hex(body(sealedKey)))
            .put("key_params", JSONObject().put("nonce", Crypto.hex(keyNonce)).put("tag", Crypto.hex(tag(sealedKey))))
            .put("n", n).put("r", R).put("p", P).put("salt", Crypto.hex(salt))
            .put("repaired", true).put("is_backup", false)
        val header = JSONObject()
            .put("slots", JSONArray().put(slot))
            .put("params", JSONObject().put("nonce", Crypto.hex(dbNonce)).put("tag", Crypto.hex(tag(sealedDb))))
        return JSONObject()
            .put("version", 1)
            .put("header", header)
            .put("db", Base64.getEncoder().encodeToString(body(sealedDb)))
            .toString(2).toByteArray(Charsets.UTF_8)
    }
}
