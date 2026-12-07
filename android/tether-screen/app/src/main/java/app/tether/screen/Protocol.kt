// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.net.Uri
import org.json.JSONObject
import java.io.DataInputStream
import java.io.IOException
import java.io.OutputStream
import java.security.MessageDigest
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Tether Screen wire protocol, version 1. Must match crates/tether-core/src/screen.rs on the
 * computer; the whole design is in docs/companion-app.md.
 */
object Protocol {
    const val PORT = 1765
    const val VERSION = 1
    const val KIND_JSON = 1
    const val KIND_FRAME = 2
    const val MAX_LEN = 16 shl 20
    private const val LABEL = "tether-screen-v1"

    fun fingerprint(der: ByteArray): String = hex(MessageDigest.getInstance("SHA-256").digest(der))

    fun hex(b: ByteArray): String = b.joinToString("") { "%02x".format(it) }

    private fun unhex(s: String): ByteArray? {
        if (s.length % 2 != 0) return null
        return ByteArray(s.length / 2) { i ->
            val hi = Character.digit(s[2 * i], 16)
            val lo = Character.digit(s[2 * i + 1], 16)
            if (hi < 0 || lo < 0) return null
            ((hi shl 4) or lo).toByte()
        }
    }

    /** HMAC-SHA256(secret, "tether-screen-v1|<role>|<phone fp>|<desktop fp>"), hex. */
    fun proof(secretHex: String, role: String, phoneFp: String, desktopFp: String): String {
        val key = unhex(secretHex) ?: secretHex.toByteArray()
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return hex(mac.doFinal("$LABEL|$role|$phoneFp|$desktopFp".toByteArray()))
    }

    fun proofMatches(a: String?, b: String): Boolean =
        a != null && MessageDigest.isEqual(a.toByteArray(), b.toByteArray())

    fun writeFrame(out: OutputStream, kind: Int, payload: ByteArray) {
        val head = ByteArray(5)
        head[0] = kind.toByte()
        val n = payload.size
        head[1] = (n ushr 24).toByte()
        head[2] = (n ushr 16).toByte()
        head[3] = (n ushr 8).toByte()
        head[4] = n.toByte()
        out.write(head)
        out.write(payload)
        out.flush()
    }

    /** One frame; a length over [MAX_LEN] is an error, never an allocation. */
    fun readFrame(input: DataInputStream): Pair<Int, ByteArray> {
        val kind = input.readUnsignedByte()
        val len = input.readInt()
        if (len < 0 || len > MAX_LEN) throw IOException("frame of $len bytes")
        val buf = ByteArray(len)
        input.readFully(buf)
        return kind to buf
    }

    fun readJson(input: DataInputStream): JSONObject {
        while (true) {
            val (kind, body) = readFrame(input)
            if (kind == KIND_JSON) return JSONObject(String(body, Charsets.UTF_8))
        }
    }
}

/** A computer that may connect: from the pairing link it sent through KDE Connect. */
data class Desktop(val id: String, val name: String, val fp: String, val secret: String) {
    fun toJson(): JSONObject = JSONObject().put("id", id).put("name", name).put("fp", fp).put("secret", secret)

    companion object {
        fun fromJson(o: JSONObject) = Desktop(o.getString("id"), o.getString("name"), o.getString("fp"), o.getString("secret"))

        private val HEX64 = Regex("^[0-9a-fA-F]{64}$")

        /** tetherscreen://pair?v=1&id=..&name=..&fp=..&s=.. or null when anything is off. */
        fun fromLink(uri: Uri): Desktop? {
            if (uri.scheme != "tetherscreen" || uri.host != "pair") return null
            if (uri.getQueryParameter("v") != Protocol.VERSION.toString()) return null
            val id = uri.getQueryParameter("id")?.takeIf { it.isNotEmpty() && it.length <= 64 } ?: return null
            val name = uri.getQueryParameter("name")?.trim()?.take(64)?.ifEmpty { null } ?: id
            val fp = uri.getQueryParameter("fp")?.takeIf { HEX64.matches(it) } ?: return null
            val secret = uri.getQueryParameter("s")?.takeIf { HEX64.matches(it) } ?: return null
            return Desktop(id, name, fp.lowercase(), secret.lowercase())
        }
    }
}
