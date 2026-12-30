// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.json.JSONObject
import java.net.URLDecoder
import java.util.Base64
import java.util.UUID
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

// optInt/optLong silently round, wrap or substitute a default for a damaged value.
internal fun JSONObject.number(key: String, default: Int): Int = if (isNull(key)) default else
    get(key).toString().trim().toIntOrNull() ?: throw ImportException("Invalid $key in the export.")

internal fun JSONObject.counter(): Long = if (isNull("counter")) 0L else
    get("counter").toString().trim().toLongOrNull() ?: throw ImportException("Invalid counter in the export.")

/**
 * One two-factor account. The secret is base32 (upper case, no padding) and never leaves the phone:
 * the computer gets the issuer, the name and codes. docs/authenticator.md has the design.
 */
data class Account(
    val id: String,
    /** "totp" (a new code every [period] seconds) or "hotp" (a new code per request). */
    val kind: String,
    val issuer: String,
    val name: String,
    val secret: String,
    /** "SHA1", "SHA256" or "SHA512". */
    val algo: String = "SHA1",
    val digits: Int = 6,
    val period: Int = 30,
    val counter: Long = 0,
) {
    private fun key(): ByteArray = checkNotNull(Otp.base32Decode(secret))

    /** The code now and the seconds it stays valid; HOTP codes use the stored counter (0 seconds). */
    fun code(unixSeconds: Long): Pair<String, Int> =
        if (kind == "hotp") Otp.hotp(key(), counter, digits, algo) to 0
        else Otp.totp(key(), unixSeconds, period, digits, algo) to (period - (unixSeconds % period)).toInt()

    fun title(): String = issuer.ifEmpty { name }

    /** "GitHub (me@example.com)", or whichever of the two there is. */
    fun label(): String = Otp.display(issuer, name)

    /** The same key and kind already stored means the same account, whatever it is called. */
    // make() canonicalises base32 once; no need to decode both keys for every comparison.
    fun identity() = kind to secret

    fun toJson(): JSONObject = JSONObject()
        .put("id", id).put("type", kind).put("issuer", issuer).put("name", name).put("secret", secret)
        .put("algo", algo).put("digits", digits).put("period", period).put("counter", counter)

    /** What the computer may see: no secret, no counter. */
    fun publicJson(): JSONObject = JSONObject()
        .put("id", id).put("type", kind).put("issuer", issuer).put("name", name)
        .put("digits", digits).put("period", period)

    /** Never prints the secret. */
    override fun toString(): String = "Account($kind, $issuer, $name)"

    companion object {
        fun fromJson(o: JSONObject) = Otp.make(
            o.optString("type", "totp"), o.optString("issuer"), o.optString("name"),
            Otp.base32Decode(o.getString("secret")) ?: throw IllegalArgumentException("bad key"),
            o.optString("algo", "SHA1"), o.number("digits", 6), o.number("period", 30), o.counter(),
            o.optString("id").ifEmpty { UUID.randomUUID().toString() },
        )
    }
}

/** A message for the person, when an account or a file can't be read. */
class ImportException(message: String) : Exception(message)

/**
 * TOTP (RFC 6238), HOTP (RFC 4226), base32, `otpauth://` links and Google Authenticator's
 * `otpauth-migration://` export. Must match crates/tether-core/src/otp.rs; both are tested with the
 * RFC vectors. Plain JVM code (no android.*), so it runs in unit tests.
 */
object Otp {
    const val MIN_DIGITS = 6
    const val MAX_DIGITS = 8
    const val MIN_PERIOD = 10
    const val MAX_PERIOD = 300
    private const val MAX_LABEL = 200
    private const val MAX_SECRET = 256
    private const val B32 = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"

    fun hmac(algo: String, key: ByteArray, msg: ByteArray): ByteArray {
        val name = when (algo) {
            "SHA256" -> "HmacSHA256"
            "SHA512" -> "HmacSHA512"
            else -> "HmacSHA1"
        }
        val mac = Mac.getInstance(name)
        // An empty key is legal for HMAC but SecretKeySpec refuses it; one zero byte is the same key.
        mac.init(SecretKeySpec(if (key.isEmpty()) ByteArray(1) else key, name))
        return mac.doFinal(msg)
    }

    fun hotp(key: ByteArray, counter: Long, digits: Int, algo: String): String {
        val msg = ByteArray(8) { i -> (counter ushr (56 - 8 * i)).toByte() }
        val mac = hmac(algo, key, msg)
        val off = mac.last().toInt() and 0x0f
        val bin = ((mac[off].toInt() and 0x7f) shl 24) or
            ((mac[off + 1].toInt() and 0xff) shl 16) or
            ((mac[off + 2].toInt() and 0xff) shl 8) or
            (mac[off + 3].toInt() and 0xff)
        val d = digits.coerceIn(MIN_DIGITS, MAX_DIGITS)
        var mod = 1
        repeat(d) { mod *= 10 }
        return (bin % mod).toString().padStart(d, '0')
    }

    fun totp(key: ByteArray, unixSeconds: Long, period: Int, digits: Int, algo: String): String =
        hotp(key, unixSeconds / period.coerceAtLeast(1), digits, algo)

    /** RFC 4648 base32; case, spaces, dashes and padding ignored, as people type keys with them. */
    fun base32Decode(s: String): ByteArray? {
        val out = java.io.ByteArrayOutputStream(s.length * 5 / 8)
        var acc = 0L
        var bits = 0
        var padded = false
        for (c in s) {
            val v = when (c) {
                ' ', '-', '\t', '\n', '\r' -> continue
                '=' -> { padded = true; continue }
                in 'A'..'Z' -> c - 'A'
                in 'a'..'z' -> c - 'a'
                in '2'..'7' -> c - '2' + 26
                else -> return null
            }
            if (padded) return null
            acc = (acc shl 5) or v.toLong()
            bits += 5
            if (bits >= 8) {
                bits -= 8
                out.write(((acc shr bits) and 0xff).toInt())
                acc = acc and ((1L shl bits) - 1)
            }
        }
        // At most four padding bits. Five or more would discard a whole typed character.
        if (bits >= 5) return null
        return out.toByteArray()
    }

    fun base32Encode(b: ByteArray): String {
        val out = StringBuilder()
        var acc = 0
        var bits = 0
        for (x in b) {
            acc = (acc shl 8) or (x.toInt() and 0xff)
            bits += 8
            while (bits >= 5) {
                bits -= 5
                out.append(B32[(acc shr bits) and 31])
            }
            acc = acc and ((1 shl bits) - 1)
        }
        if (bits > 0) out.append(B32[(acc shl (5 - bits)) and 31])
        return out.toString()
    }

    fun normalAlgo(a: String?): String? = when (a?.trim()?.uppercase()?.replace("-", "")) {
        null, "", "SHA1" -> "SHA1"
        "SHA256" -> "SHA256"
        "SHA512" -> "SHA512"
        else -> null
    }

    private fun clean(s: String): String =
        s.filter { !it.isISOControl() }.trim().take(MAX_LABEL)

    /** Builds a checked account; every importer ends here, so the rules live in one place. */
    fun make(
        kind: String, issuer: String, name: String, key: ByteArray, algo: String,
        digits: Int, period: Int, counter: Long, id: String = UUID.randomUUID().toString(),
    ): Account {
        val k = kind.lowercase()
        if (k != "totp" && k != "hotp") throw ImportException("Only time-based and counter-based codes are supported.")
        val a = normalAlgo(algo) ?: throw ImportException("The $algo algorithm isn't supported.")
        if (key.isEmpty() || key.size > MAX_SECRET) throw ImportException("The key is empty or far too long.")
        if (digits !in MIN_DIGITS..MAX_DIGITS) throw ImportException("Codes of $digits digits aren't supported (6 to 8 are).")
        if (k == "totp" && period !in MIN_PERIOD..MAX_PERIOD) throw ImportException("A new code every $period seconds isn't supported.")
        if (k == "hotp" && counter < 0) throw ImportException("A counter cannot be negative.")
        val i = clean(issuer)
        val n = clean(name)
        if (i.isEmpty() && n.isEmpty()) throw ImportException("The account has no name.")
        return Account(id, k, i, n, base32Encode(key), a, digits, if (k == "totp") period else 30, if (k == "hotp") counter else 0)
    }

    /** Percent-decoding; `+` is literal in a path or base64 payload, a space in a form query. */
    private fun decode(s: String, plusSpace: Boolean): String =
        URLDecoder.decode(if (plusSpace) s else s.replace("+", "%2B"), "UTF-8")

    private val PARAMETERS = setOf("data", "secret", "issuer", "algorithm", "digits", "period", "counter")

    private fun query(q: String, plusSpace: Boolean): Map<String, String> {
        val out = LinkedHashMap<String, String>()
        for (part in q.splitToSequence('&')) {
            if (part.isEmpty()) continue
            val eq = part.indexOf('=')
            val k = (if (eq < 0) part else part.substring(0, eq)).lowercase()
            val v = if (eq < 0) "" else part.substring(eq + 1)
            if (k !in PARAMETERS) continue
            val d = try { decode(v, plusSpace) } catch (_: IllegalArgumentException) {
                throw ImportException("The link has a damaged $k value.")
            }
            if (out.put(k, d)?.let { it != d } == true) throw ImportException("The link has conflicting $k values.")
        }
        return out
    }

    private fun stripScheme(s: String, scheme: String): String? =
        if (s.length >= scheme.length && s.regionMatches(0, scheme, 0, scheme.length, ignoreCase = true)) s.substring(scheme.length) else null

    /** `otpauth://totp/Issuer:account?secret=...&issuer=...` (Google's Key Uri Format). */
    fun parseOtpauth(uri: String): Account {
        val rest = stripScheme(uri.trim(), "otpauth://") ?: throw ImportException("This isn't an otpauth:// link.")
        val slash = rest.indexOf('/')
        val type = (if (slash < 0) rest else rest.substring(0, slash)).lowercase()
        val kind = when (type) {
            "totp", "hotp" -> type
            "steam" -> throw ImportException("Steam Guard codes aren't supported.")
            else -> throw ImportException("This link is for a kind of code that isn't supported.")
        }
        val tail = if (slash < 0) "" else rest.substring(slash + 1)
        val q = tail.indexOf('?')
        val rawLabel = if (q < 0) tail else tail.substring(0, q)
        val label = try { decode(rawLabel, false) } catch (e: IllegalArgumentException) { rawLabel }
        var issuer = ""
        var name = label.trim()
        val colon = label.indexOf(':')
        if (colon >= 0) {
            issuer = label.substring(0, colon).trim()
            name = label.substring(colon + 1).trim()
        }
        val params = query(if (q < 0) "" else tail.substring(q + 1), true)
        params["issuer"]?.trim()?.takeIf { it.isNotEmpty() }?.let { issuer = it }
        val secret = params["secret"]?.takeIf { it.isNotBlank() } ?: throw ImportException("The link has no key in it.")
        val key = base32Decode(secret) ?: throw ImportException("The key in this link isn't valid.")
        val algo = params["algorithm"] ?: "SHA1"
        fun number(k: String, default: Int) = params[k]?.let {
            it.trim().toIntOrNull() ?: throw ImportException("The link's $k isn't a valid number.")
        } ?: default
        val counter = if (kind == "hotp") {
            val value = params["counter"] ?: throw ImportException("This counter-based link has no counter.")
            value.trim().toLongOrNull() ?: throw ImportException("The link's counter isn't a valid number.")
        } else 0L
        return make(kind, issuer, name, key, algo, number("digits", 6), number("period", 30), counter)
    }

    fun toOtpauth(a: Account): String {
        fun enc(s: String) = java.net.URLEncoder.encode(s, "UTF-8").replace("+", "%20")
        val label = if (a.issuer.isEmpty()) enc(a.name) else "${enc(a.issuer)}:${enc(a.name)}"
        val tail = if (a.kind == "hotp") "counter=${a.counter}" else "period=${a.period}"
        return "otpauth://${a.kind}/$label?secret=${a.secret}&issuer=${enc(a.issuer)}&algorithm=${a.algo}&digits=${a.digits}&$tail"
    }

    // ---------- otpauth-migration:// ----------

    /** One part of a Google Authenticator export; big exports come as several QR codes. */
    class Migration(val accounts: List<Account>, val skipped: List<String>, val batchId: Long, val batchIndex: Int, val batchSize: Int)

    private class Reader(val b: ByteArray, var i: Int = 0, val end: Int = b.size) {
        fun varint(): Long {
            var v = 0L
            var shift = 0
            while (shift < 64) {
                if (i >= end) throw ImportException(BAD_MIGRATION)
                val x = b[i++].toInt() and 0xff
                v = v or ((x and 0x7f).toLong() shl shift)
                if (x and 0x80 == 0) return v
                shift += 7
            }
            throw ImportException(BAD_MIGRATION)
        }

        /** Calls [f] with (field, varint value or -1, bytes or null) for each field. */
        fun each(f: (Int, Long, ByteArray?) -> Unit) {
            while (i < end) {
                val tag = varint()
                val field = (tag ushr 3).toInt()
                when ((tag and 7).toInt()) {
                    0 -> f(field, varint(), null)
                    1 -> i += 8
                    2 -> {
                        val len = varint()
                        if (len < 0 || len > end - i) throw ImportException(BAD_MIGRATION)
                        f(field, -1, b.copyOfRange(i, i + len.toInt()))
                        i += len.toInt()
                    }
                    5 -> i += 4
                    else -> throw ImportException(BAD_MIGRATION)
                }
            }
            if (i != end) throw ImportException(BAD_MIGRATION)
        }
    }

    private fun batchNumber(n: Long): Int {
        if (n !in 0L..Int.MAX_VALUE.toLong()) throw ImportException(BAD_MIGRATION)
        return n.toInt()
    }

    private const val BAD_MIGRATION = "This Google Authenticator export link is damaged."

    fun display(issuer: String, name: String): String = when {
        issuer.isBlank() -> name.trim()
        name.isBlank() -> issuer.trim()
        else -> "${issuer.trim()} (${name.trim()})"
    }

    /**
     * `otpauth-migration://offline?data=<base64 protobuf>`: `MigrationPayload { repeated OtpParameters
     * otp_parameters = 1; int32 version = 2; int32 batch_size = 3; int32 batch_index = 4; int32
     * batch_id = 5; }`, `OtpParameters { bytes secret = 1; string name = 2; string issuer = 3;
     * Algorithm algorithm = 4 (1 SHA1, 2 SHA256, 3 SHA512, 4 MD5); DigitCount digits = 5 (1 six, 2
     * eight); OtpType type = 6 (1 HOTP, 2 TOTP); int64 counter = 7; }`. Periods are always 30 s.
     */
    fun parseMigration(uri: String): Migration {
        val rest = stripScheme(uri.trim(), "otpauth-migration://") ?: throw ImportException(BAD_MIGRATION)
        val q = rest.indexOf('?')
        val data = query(if (q < 0) "" else rest.substring(q + 1), false)["data"] ?: throw ImportException(BAD_MIGRATION)
        val raw = try {
            Base64.getDecoder().decode(data.replace(' ', '+').replace('-', '+').replace('_', '/').trimEnd('=').let {
                it + "=".repeat((4 - it.length % 4) % 4)
            })
        } catch (e: IllegalArgumentException) {
            throw ImportException(BAD_MIGRATION)
        }
        val accounts = ArrayList<Account>()
        val skipped = ArrayList<String>()
        var batchId = 0L
        var batchIndex = 0
        var batchSize = 1
        Reader(raw).each { field, n, bytes ->
            when {
                field == 1 && bytes != null -> {
                    var secret = ByteArray(0)
                    var name = ""
                    var issuer = ""
                    var algo = 1L
                    var digits = 1L
                    var type = 2L
                    var counter = 0L
                    Reader(bytes).each { f, v, b ->
                        when {
                            f == 1 && b != null -> secret = b
                            f == 2 && b != null -> name = String(b, Charsets.UTF_8)
                            f == 3 && b != null -> issuer = String(b, Charsets.UTF_8)
                            f == 4 && b == null -> algo = v
                            f == 5 && b == null -> digits = v
                            f == 6 && b == null -> type = v
                            f == 7 && b == null -> counter = v
                        }
                    }
                    // Google writes "Issuer:account" in the name as well as the issuer field.
                    val colon = name.indexOf(':')
                    if (colon >= 0 && (issuer.isEmpty() || name.substring(0, colon).trim() == issuer)) {
                        issuer = name.substring(0, colon).trim()
                        name = name.substring(colon + 1).trim()
                    }
                    val algoName = when (algo) { 0L, 1L -> "SHA1"; 2L -> "SHA256"; 3L -> "SHA512"; else -> null }
                    val kind = when (type) { 1L -> "hotp"; 0L, 2L -> "totp"; else -> null }
                    val a = if (algoName == null || kind == null || digits !in 0L..2L) null else try {
                        make(kind, issuer, name, secret, algoName, if (digits == 2L) 8 else 6, 30, counter)
                    } catch (e: ImportException) {
                        null
                    }
                    if (a != null) accounts.add(a) else skipped.add(display(issuer, name))
                }
                field == 3 && bytes == null -> batchSize = batchNumber(n).coerceAtLeast(1)
                field == 4 && bytes == null -> batchIndex = batchNumber(n)
                field == 5 && bytes == null -> batchId = n
            }
        }
        if (accounts.isEmpty() && skipped.isEmpty()) throw ImportException("This Google Authenticator export has no accounts in it.")
        if (batchIndex >= batchSize) throw ImportException(BAD_MIGRATION)
        return Migration(accounts, skipped, batchId, batchIndex, batchSize)
    }
}
