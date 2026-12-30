// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * The password-based crypto that authenticator exports use: PBKDF2 (2FAS, andOTP), scrypt (Aegis,
 * RFC 7914) and AES-256-GCM (all three). Android has no scrypt, so it is here, in plain JVM code that
 * the unit tests check against the RFC's vectors.
 */
object Crypto {
    private val random = SecureRandom()

    fun randomBytes(n: Int): ByteArray = ByteArray(n).also { random.nextBytes(it) }

    fun hex(b: ByteArray): String = b.joinToString("") { "%02x".format(it) }

    fun unhex(s: String): ByteArray {
        val t = s.trim()
        if (t.length % 2 != 0) throw ImportException("The file is damaged.")
        return ByteArray(t.length / 2) { i ->
            val hi = Character.digit(t[2 * i], 16)
            val lo = Character.digit(t[2 * i + 1], 16)
            if (hi < 0 || lo < 0) throw ImportException("The file is damaged.")
            ((hi shl 4) or lo).toByte()
        }
    }

    /** PBKDF2 (RFC 8018) over raw password bytes; `mac` is HmacSHA1 or HmacSHA256. */
    fun pbkdf2(mac: String, password: ByteArray, salt: ByteArray, iterations: Int, length: Int): ByteArray {
        val m = Mac.getInstance(mac)
        // HMAC pads keys with zeros, so an empty password is the same key as one zero byte, which
        // SecretKeySpec accepts.
        m.init(SecretKeySpec(if (password.isEmpty()) ByteArray(1) else password, mac))
        val out = ByteArray(length)
        var block = 1
        var pos = 0
        while (pos < length) {
            m.update(salt)
            m.update(byteArrayOf((block ushr 24).toByte(), (block ushr 16).toByte(), (block ushr 8).toByte(), block.toByte()))
            var u = m.doFinal()
            val t = u.copyOf()
            for (i in 1 until iterations) {
                u = m.doFinal(u)
                for (j in t.indices) t[j] = (t[j].toInt() xor u[j].toInt()).toByte()
            }
            val n = minOf(t.size, length - pos)
            System.arraycopy(t, 0, out, pos, n)
            pos += n
            block++
        }
        return out
    }

    /** Decrypts AES-GCM with a 128-bit tag at the end; null when the key is wrong or data changed. */
    fun gcmOpen(key: ByteArray, nonce: ByteArray, cipherAndTag: ByteArray): ByteArray? = try {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
        c.doFinal(cipherAndTag)
    } catch (_: java.security.GeneralSecurityException) {
        null
    }

    /** AES-GCM; returns ciphertext with the 16-byte tag at the end. */
    fun gcmSeal(key: ByteArray, nonce: ByteArray, plain: ByteArray): ByteArray {
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key, "AES"), GCMParameterSpec(128, nonce))
        return c.doFinal(plain)
    }

    private const val MAX_SCRYPT_BYTES = 256L shl 20

    internal fun checkScrypt(n: Int, r: Int, p: Int) {
        // Each of V (n), B (p), X and Y holds blocks of 128*r bytes. Reserve room for
        // the export and the rest of the app. Divide first so the budget can't overflow.
        val budget = minOf(MAX_SCRYPT_BYTES, Runtime.getRuntime().maxMemory() / 2)
        if (n < 2 || n and (n - 1) != 0 || r < 1 || p !in 1..16 ||
            128L * r > budget / (n.toLong() + p + 2)
        ) {
            throw ImportException("The file asks for settings Tether won't use.")
        }
    }

    /** scrypt (RFC 7914). */
    @Synchronized // A backup and an import share the same memory budget.
    fun scrypt(password: ByteArray, salt: ByteArray, n: Int, r: Int, p: Int, length: Int): ByteArray {
        checkScrypt(n, r, p)
        val blockInts = 32 * r
        val b = pbkdf2("HmacSHA256", password, salt, 1, p * 128 * r)
        val x = IntArray(blockInts)
        val y = IntArray(blockInts)
        val v = IntArray(blockInts * n)
        val t = IntArray(16)
        for (i in 0 until p) {
            val off = i * 128 * r
            for (k in 0 until blockInts) {
                val o = off + 4 * k
                x[k] = (b[o].toInt() and 0xff) or ((b[o + 1].toInt() and 0xff) shl 8) or
                    ((b[o + 2].toInt() and 0xff) shl 16) or ((b[o + 3].toInt() and 0xff) shl 24)
            }
            for (j in 0 until n) {
                System.arraycopy(x, 0, v, j * blockInts, blockInts)
                blockMix(x, y, r, t)
            }
            for (j in 0 until n) {
                val idx = x[(2 * r - 1) * 16] and (n - 1)
                val base = idx * blockInts
                for (k in 0 until blockInts) x[k] = x[k] xor v[base + k]
                blockMix(x, y, r, t)
            }
            for (k in 0 until blockInts) {
                val o = off + 4 * k
                b[o] = x[k].toByte()
                b[o + 1] = (x[k] ushr 8).toByte()
                b[o + 2] = (x[k] ushr 16).toByte()
                b[o + 3] = (x[k] ushr 24).toByte()
            }
        }
        return pbkdf2("HmacSHA256", password, b, 1, length)
    }

    /** BlockMix with Salsa20/8; the result replaces `b`. */
    private fun blockMix(b: IntArray, y: IntArray, r: Int, t: IntArray) {
        System.arraycopy(b, (2 * r - 1) * 16, t, 0, 16)
        for (i in 0 until 2 * r) {
            for (k in 0 until 16) t[k] = t[k] xor b[i * 16 + k]
            salsa8(t)
            // Even blocks to the first half, odd ones to the second.
            val dest = (if (i % 2 == 0) i / 2 else r + i / 2) * 16
            System.arraycopy(t, 0, y, dest, 16)
        }
        System.arraycopy(y, 0, b, 0, 32 * r)
    }

    private fun salsa8(b: IntArray) {
        val x = b.copyOf()
        repeat(4) {
            x[4] = x[4] xor (x[0] + x[12]).rotateLeft(7); x[8] = x[8] xor (x[4] + x[0]).rotateLeft(9)
            x[12] = x[12] xor (x[8] + x[4]).rotateLeft(13); x[0] = x[0] xor (x[12] + x[8]).rotateLeft(18)
            x[9] = x[9] xor (x[5] + x[1]).rotateLeft(7); x[13] = x[13] xor (x[9] + x[5]).rotateLeft(9)
            x[1] = x[1] xor (x[13] + x[9]).rotateLeft(13); x[5] = x[5] xor (x[1] + x[13]).rotateLeft(18)
            x[14] = x[14] xor (x[10] + x[6]).rotateLeft(7); x[2] = x[2] xor (x[14] + x[10]).rotateLeft(9)
            x[6] = x[6] xor (x[2] + x[14]).rotateLeft(13); x[10] = x[10] xor (x[6] + x[2]).rotateLeft(18)
            x[3] = x[3] xor (x[15] + x[11]).rotateLeft(7); x[7] = x[7] xor (x[3] + x[15]).rotateLeft(9)
            x[11] = x[11] xor (x[7] + x[3]).rotateLeft(13); x[15] = x[15] xor (x[11] + x[7]).rotateLeft(18)
            x[1] = x[1] xor (x[0] + x[3]).rotateLeft(7); x[2] = x[2] xor (x[1] + x[0]).rotateLeft(9)
            x[3] = x[3] xor (x[2] + x[1]).rotateLeft(13); x[0] = x[0] xor (x[3] + x[2]).rotateLeft(18)
            x[6] = x[6] xor (x[5] + x[4]).rotateLeft(7); x[7] = x[7] xor (x[6] + x[5]).rotateLeft(9)
            x[4] = x[4] xor (x[7] + x[6]).rotateLeft(13); x[5] = x[5] xor (x[4] + x[7]).rotateLeft(18)
            x[11] = x[11] xor (x[10] + x[9]).rotateLeft(7); x[8] = x[8] xor (x[11] + x[10]).rotateLeft(9)
            x[9] = x[9] xor (x[8] + x[11]).rotateLeft(13); x[10] = x[10] xor (x[9] + x[8]).rotateLeft(18)
            x[12] = x[12] xor (x[15] + x[14]).rotateLeft(7); x[13] = x[13] xor (x[12] + x[15]).rotateLeft(9)
            x[14] = x[14] xor (x[13] + x[12]).rotateLeft(13); x[15] = x[15] xor (x[14] + x[13]).rotateLeft(18)
        }
        for (i in 0 until 16) b[i] += x[i]
    }
}
