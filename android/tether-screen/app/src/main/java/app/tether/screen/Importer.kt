// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.security.MessageDigest
import java.util.Base64

/**
 * The one importer for two-factor accounts, used by the phone's own screens and by the computer
 * (which sends the file it was given over the Tether Screen link). It recognises the format by its
 * content, not its name. Supported, with where each format is described:
 *
 * - Aegis vault, plain and encrypted (Aegis docs/vault.md: scrypt key slots, AES-256-GCM over the db)
 * - 2FAS backup, plain and encrypted (2fas-android: PBKDF2-SHA256, 10000 rounds, AES-GCM)
 * - andOTP backup, plain JSON and encrypted .json.aes (andOTP EncryptionHelper: PBKDF2-SHA1, AES-GCM)
 * - FreeOTP+ JSON export, Proton Authenticator export, Bitwarden unencrypted JSON export
 * - Google Authenticator "Transfer accounts" (otpauth-migration://), Ente Auth plain export, and any
 *   text with otpauth:// links, one per line
 *
 * Plain JVM code apart from org.json, so the unit tests run it on the computer.
 */
object Importer {
    sealed class Result {
        /** Read: what would be added, and the names of entries left out. */
        class Accounts(
            val format: String,
            val accounts: List<Account>,
            val skipped: List<String>,
            /** A Google Authenticator QR code that is one of several. */
            val migration: Otp.Migration? = null,
        ) : Result()

        /** The file is encrypted; ask for its password (`wrong`: the one given didn't open it). */
        class NeedsPassword(val format: String, val wrong: Boolean) : Result()
    }

    const val SUPPORTED = "Tether reads exports from Aegis, 2FAS, andOTP, FreeOTP+, Ente Auth, Proton Authenticator, " +
        "Bitwarden and Google Authenticator, and otpauth:// links."

    /** Files bigger than this aren't authenticator exports (an Aegis vault with icons is a few MB). */
    const val MAX_BYTES = 12 shl 20

    fun read(bytes: ByteArray, password: String?): Result = try {
        parse(bytes, password)
    } catch (_: JSONException) {
        // Android's exception messages can include the entire export.
        throw ImportException("This file looks like JSON but is damaged. $SUPPORTED")
    }

    private fun parse(bytes: ByteArray, password: String?): Result {
        if (bytes.size > MAX_BYTES) throw ImportException("This file is too big to be an authenticator export.")
        val text = utf8(bytes)?.trim()?.removePrefix("\uFEFF")?.trim()
        if (text == null) return andOtpEncrypted(bytes, password)
        if (text.startsWith("{") || text.startsWith("[")) {
            return when (val v = parseJson(text)) {
                is JSONArray -> andOtp(v, "andOTP")
                is JSONObject -> json(v, password)
                else -> throw ImportException("This file isn't an export Tether can read. $SUPPORTED")
            }
        }
        if (text.lineSequence().any { it.trim().startsWith("otpauth", ignoreCase = true) }) return links(text)
        throw ImportException("This file isn't an export Tether can read. $SUPPORTED")
    }

    // Android's JSONTokener recurses without a depth limit and accepts trailing data.
    // Check before it builds the object tree, including for decrypted backups.
    private const val MAX_DEPTH = 32
    private const val MAX_CONTAINERS = 50_000

    private fun parseJson(text: String): Any {
        var quoted = false
        var escape = false
        var depth = 0
        var containers = 0
        for (c in text) {
            if (quoted) {
                if (!escape && c == '"') quoted = false
                escape = !escape && c == '\\'
            } else when (c) {
                '"' -> quoted = true
                // Disallow JSONTokener's non-JSON comments and single-quoted strings.
                '/', '#', '\'' -> throw ImportException("This JSON file is damaged.")
                '{', '[' -> if (++depth > MAX_DEPTH || ++containers > MAX_CONTAINERS) {
                    throw ImportException("This JSON file is too large or nested too deeply.")
                }
                '}', ']' -> if (--depth < 0) throw ImportException("This JSON file is damaged.")
            }
        }
        val parser = JSONTokener(text)
        val value = parser.nextValue()
        if (parser.nextClean() != '\u0000') throw ImportException("There is extra data after the JSON export.")
        return value
    }

    private fun decrypted(bytes: ByteArray): Any =
        parseJson(utf8(bytes) ?: throw ImportException("The decrypted export isn't valid text."))

    private fun utf8(b: ByteArray): String? = try {
        Charsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(b)).toString()
            // Control characters other than line breaks and tabs mean a binary file.
            .takeIf { s -> s.none { it.isISOControl() && it != '\n' && it != '\r' && it != '\t' } }
    } catch (e: CharacterCodingException) {
        null
    }

    private fun json(v: JSONObject, password: String?): Result = when {
        v.has("header") && v.has("db") -> aegis(v, password)
        v.has("servicesEncrypted") || v.has("services") -> twoFas(v, password)
        v.has("tokens") -> freeOtpPlus(v)
        v.has("kdfParams") && v.has("encryptedData") ->
            throw ImportException("This Ente Auth export is encrypted, which Tether can't open. In Ente Auth, export again as plain text.")
        v.optBoolean("encrypted") || v.optBoolean("passwordProtected") ->
            throw ImportException("This Bitwarden export is encrypted, which Tether can't open. In Bitwarden, export again as unencrypted .json.")
        v.has("items") -> bitwarden(v)
        v.has("entries") -> proton(v)
        else -> throw ImportException("This JSON file isn't an export Tether can read. $SUPPORTED")
    }

    /** Collects accounts, dropping repeats inside the file itself. */
    private class Collect {
        val accounts = ArrayList<Account>()
        val skipped = ArrayList<String>()

        private val seen = HashSet<Pair<String, String>>()

        fun add(a: Account) {
            if (seen.add(a.identity())) accounts.add(a)
        }

        fun tryAdd(label: String, make: () -> Account) {
            try {
                add(make())
            } catch (e: ImportException) {
                skipped.add(label.ifBlank { "An account without a name" })
            } catch (e: JSONException) {
                skipped.add(label.ifBlank { "An account without a name" })
            }
        }

        fun result(format: String): Result.Accounts {
            if (accounts.isEmpty() && skipped.isEmpty()) throw ImportException("This $format export has no accounts in it.")
            return Result.Accounts(format, accounts, skipped)
        }
    }

    private fun secretOf(s: String, what: String): ByteArray =
        Otp.base32Decode(s)?.takeIf { it.isNotEmpty() } ?: throw ImportException("$what has a key that isn't valid.")

    private fun JSONObject.text(key: String): String = opt(key) as? String ?: ""

    // ---------- Aegis ----------

    private fun aegis(v: JSONObject, password: String?): Result {
        val db = v.opt("db")
        val dbJson: JSONObject = when (db) {
            is JSONObject -> db
            is String -> {
                val pw = password ?: return Result.NeedsPassword("Aegis", false)
                val plain = aegisOpen(v.getJSONObject("header"), db, pw) ?: return Result.NeedsPassword("Aegis", true)
                decrypted(plain) as? JSONObject ?: throw ImportException("This Aegis file is damaged.")
            }
            else -> throw ImportException("This Aegis file is damaged.")
        }
        val c = Collect()
        val entries = dbJson.optJSONArray("entries") ?: throw ImportException("This Aegis file has no accounts in it.")
        for (i in 0 until entries.length()) {
            val e = entries.optJSONObject(i) ?: continue
            val issuer = e.text("issuer")
            val name = e.text("name")
            val info = e.optJSONObject("info") ?: JSONObject()
            c.tryAdd(Otp.display(issuer, name)) {
                Otp.make(
                    e.text("type"), issuer, name, secretOf(info.text("secret"), "An account"),
                    info.optString("algo", "SHA1"), info.number("digits", 6),
                    info.number("period", 30), info.counter(),
                )
            }
        }
        return c.result(if (db is String) "Aegis (encrypted)" else "Aegis")
    }

    /** The master key from the first password slot the password opens, then the db with it. */
    private fun aegisOpen(header: JSONObject, db: String, password: String): ByteArray? {
        val slots = header.optJSONArray("slots") ?: throw ImportException("This Aegis file is damaged.")
        val params = header.optJSONObject("params") ?: throw ImportException("This Aegis file is damaged.")
        var tried = false
        for (i in 0 until slots.length()) {
            val s = slots.optJSONObject(i) ?: continue
            // Type 1 is a password slot; 2 is the phone's fingerprint, which can't leave the phone.
            if (s.optInt("type") != 1) continue
            tried = true
            val kp = s.getJSONObject("key_params")
            val derived = Crypto.scrypt(
                password.toByteArray(Charsets.UTF_8), Crypto.unhex(s.getString("salt")),
                s.number("n", 0), s.number("r", 0), s.number("p", 0), 32,
            )
            val master = Crypto.gcmOpen(derived, Crypto.unhex(kp.getString("nonce")), Crypto.unhex(s.getString("key")) + Crypto.unhex(kp.getString("tag")))
                ?: continue
            val body = try { Base64.getMimeDecoder().decode(db) } catch (e: IllegalArgumentException) { throw ImportException("This Aegis file is damaged.") }
            return Crypto.gcmOpen(master, Crypto.unhex(params.getString("nonce")), body + Crypto.unhex(params.getString("tag")))
                ?: throw ImportException("This Aegis file is damaged.")
        }
        if (!tried) throw ImportException("This Aegis vault can only be opened with a fingerprint on the phone that made it. In Aegis, export it with a password.")
        return null
    }

    // ---------- 2FAS ----------

    private fun twoFas(v: JSONObject, password: String?): Result {
        val enc = v.text("servicesEncrypted")
        val services: JSONArray
        val format: String
        if (enc.isNotEmpty() && (v.optJSONArray("services")?.length() ?: 0) == 0) {
            val pw = password ?: return Result.NeedsPassword("2FAS", false)
            val parts = enc.split(':', limit = 4)
            if (parts.size != 3) throw ImportException("This 2FAS backup is damaged.")
            val dec = Base64.getDecoder()
            val (data, salt, iv) = try {
                Triple(dec.decode(parts[0]), dec.decode(parts[1]), dec.decode(parts[2]))
            } catch (e: IllegalArgumentException) {
                throw ImportException("This 2FAS backup is damaged.")
            }
            val key = Crypto.pbkdf2("HmacSHA256", pw.toByteArray(Charsets.UTF_8), salt, 10_000, 32)
            val plain = Crypto.gcmOpen(key, iv, data) ?: return Result.NeedsPassword("2FAS", true)
            services = decrypted(plain) as? JSONArray ?: throw ImportException("This 2FAS backup is damaged.")
            format = "2FAS (encrypted)"
        } else {
            services = v.optJSONArray("services") ?: JSONArray()
            format = "2FAS"
        }
        val c = Collect()
        for (i in 0 until services.length()) {
            val s = services.optJSONObject(i) ?: continue
            val otp = s.optJSONObject("otp") ?: JSONObject()
            val issuer = otp.text("issuer").ifBlank { s.text("name") }
            val name = otp.text("account").ifBlank { otp.text("label") }
            c.tryAdd(Otp.display(issuer, name)) {
                Otp.make(
                    otp.text("tokenType").ifBlank { "totp" }, issuer, name, secretOf(s.text("secret"), "An account"),
                    otp.optString("algorithm", "SHA1"), otp.number("digits", 6), otp.number("period", 30), otp.counter(),
                )
            }
        }
        return c.result(format)
    }

    // ---------- andOTP ----------

    private fun andOtp(a: JSONArray, format: String): Result {
        val c = Collect()
        for (i in 0 until a.length()) {
            val e = a.optJSONObject(i) ?: continue
            var issuer = e.text("issuer")
            var name = e.text("label")
            // Older andOTP kept "Issuer - account" or "Issuer:account" in the label.
            if (issuer.isEmpty()) {
                val sep = listOf(":", " - ").firstOrNull { name.contains(it) }
                if (sep != null) {
                    issuer = name.substringBefore(sep).trim()
                    name = name.substringAfter(sep).trim()
                }
            }
            c.tryAdd(Otp.display(issuer, name)) {
                Otp.make(
                    e.optString("type", "TOTP"), issuer, name, secretOf(e.text("secret"), "An account"),
                    e.optString("algorithm", "SHA1"), e.number("digits", 6), e.number("period", 30), e.counter(),
                )
            }
        }
        return c.result(format)
    }

    /** andOTP's .json.aes: [iterations, 4 bytes][salt, 12][nonce, 12][AES-GCM], key PBKDF2-SHA1.
     *  Backups from before andOTP 0.6 used SHA-256 of the password as the key: [nonce, 12][AES-GCM]. */
    private fun andOtpEncrypted(b: ByteArray, password: String?): Result {
        if (b.size < 4 + 12 + 12 + 16) throw ImportException("This file isn't an export Tether can read. $SUPPORTED")
        val pw = password ?: return Result.NeedsPassword("andOTP", false)
        val pwBytes = pw.toByteArray(Charsets.UTF_8)
        val iterations = ByteBuffer.wrap(b, 0, 4).int
        var plain: ByteArray? = null
        if (iterations in 1..10_000_000) {
            val salt = b.copyOfRange(4, 16)
            val key = Crypto.pbkdf2("HmacSHA1", pwBytes, salt, iterations, 32)
            plain = Crypto.gcmOpen(key, b.copyOfRange(16, 28), b.copyOfRange(28, b.size))
        }
        if (plain == null) {
            val key = MessageDigest.getInstance("SHA-256").digest(pwBytes)
            plain = Crypto.gcmOpen(key, b.copyOfRange(0, 12), b.copyOfRange(12, b.size))
        }
        plain ?: return Result.NeedsPassword("andOTP", true)
        val arr = decrypted(plain) as? JSONArray ?: throw ImportException("This andOTP backup opened but is damaged.")
        return andOtp(arr, "andOTP (encrypted)")
    }

    // ---------- FreeOTP+, Proton Authenticator, Bitwarden ----------

    private fun freeOtpPlus(v: JSONObject): Result {
        val tokens = v.optJSONArray("tokens") ?: JSONArray()
        val c = Collect()
        for (i in 0 until tokens.length()) {
            val t = tokens.optJSONObject(i) ?: continue
            val issuer = t.text("issuerExt").ifBlank { t.text("issuerInt") }
            val name = t.text("label")
            c.tryAdd(Otp.display(issuer, name)) {
                // The key is a list of signed bytes.
                val raw = t.getJSONArray("secret")
                val key = ByteArray(raw.length()) { index ->
                    val byte = raw.get(index).toString().toIntOrNull()
                    if (byte == null || byte !in -128..255) throw ImportException("Invalid byte in the key.")
                    byte.toByte()
                }
                Otp.make(
                    t.optString("type", "TOTP"), issuer, name, key, t.optString("algo", "SHA1"),
                    t.number("digits", 6), t.number("period", 30), t.counter(),
                )
            }
        }
        return c.result("FreeOTP+")
    }

    private fun proton(v: JSONObject): Result {
        val entries = v.optJSONArray("entries") ?: JSONArray()
        val c = Collect()
        for (i in 0 until entries.length()) {
            val e = entries.optJSONObject(i) ?: continue
            val content = e.optJSONObject("content") ?: e
            val uri = content.text("uri")
            val label = content.text("name")
            c.tryAdd(label) {
                val a = Otp.parseOtpauth(uri)
                if (a.issuer.isEmpty() && label.isNotBlank()) a.copy(issuer = label.trim().take(200)) else a
            }
        }
        return c.result("Proton Authenticator")
    }

    private fun bitwarden(v: JSONObject): Result {
        val items = v.optJSONArray("items") ?: JSONArray()
        val c = Collect()
        for (i in 0 until items.length()) {
            val item = items.optJSONObject(i) ?: continue
            // Only the two-factor field is read; the rest of a password manager export is left alone.
            val login = item.optJSONObject("login") ?: continue
            val totp = login.text("totp").trim()
            if (totp.isEmpty()) continue
            val issuer = item.text("name")
            val name = login.text("username")
            c.tryAdd(Otp.display(issuer, name)) {
                when {
                    totp.startsWith("otpauth://", ignoreCase = true) -> Otp.parseOtpauth(totp).let {
                        if (it.issuer.isEmpty()) it.copy(issuer = issuer.trim().take(200)) else it
                    }
                    totp.startsWith("steam://", ignoreCase = true) -> throw ImportException("Steam")
                    else -> Otp.make("totp", issuer, name, secretOf(totp, "An account"), "SHA1", 6, 30, 0)
                }
            }
        }
        if (c.accounts.isEmpty() && c.skipped.isEmpty()) throw ImportException("This Bitwarden export has no two-factor codes in it.")
        return c.result("Bitwarden")
    }

    // ---------- links ----------

    private fun links(text: String): Result {
        val c = Collect()
        var migration: Otp.Migration? = null
        var firstError: ImportException? = null
        var google = false
        for (line in text.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }) {
            try {
                if (line.startsWith("otpauth-migration:", ignoreCase = true)) {
                    val m = Otp.parseMigration(line)
                    google = true
                    migration = m
                    m.accounts.forEach { c.add(it) }
                    c.skipped.addAll(m.skipped)
                } else if (line.startsWith("otpauth:", ignoreCase = true)) {
                    c.add(Otp.parseOtpauth(line))
                }
            } catch (e: ImportException) {
                if (firstError == null) firstError = e
                if (line.startsWith("otpauth:", ignoreCase = true)) c.skipped.add(line.substringAfter("//").substringBefore('?').substringAfter('/').let {
                    try { java.net.URLDecoder.decode(it, "UTF-8") } catch (x: IllegalArgumentException) { it }
                }.take(80))
            }
        }
        if (c.accounts.isEmpty()) throw firstError ?: ImportException("Paste an otpauth:// or otpauth-migration:// link.")
        return Result.Accounts(if (google) "Google Authenticator" else "Links", c.accounts, c.skipped, migration)
    }
}
