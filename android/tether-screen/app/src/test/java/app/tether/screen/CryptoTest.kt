// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

class CryptoTest {
    @Test
    fun scryptMatchesRfc7914() {
        assertEquals(
            "77d6576238657b203b19ca42c18a0497f16b4844e3074ae8dfdffa3fede21442fcd0069ded0948f8326a753a0fc81f17e8d3e0fb2e0d3628cf35e20c38d18906",
            Crypto.hex(Crypto.scrypt(ByteArray(0), ByteArray(0), 16, 1, 1, 64)),
        )
        assertEquals(
            "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640",
            Crypto.hex(Crypto.scrypt("password".toByteArray(), "NaCl".toByteArray(), 1024, 8, 16, 64)),
        )
    }

    @Test
    fun pbkdf2MatchesRfc6070AndRfc7914() {
        assertEquals("4b007901b765489abead49d926f721d065a429c1", Crypto.hex(Crypto.pbkdf2("HmacSHA1", "password".toByteArray(), "salt".toByteArray(), 4096, 20)))
        assertEquals(
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783",
            Crypto.hex(Crypto.pbkdf2("HmacSHA256", "passwd".toByteArray(), "salt".toByteArray(), 1, 64)),
        )
    }

    @Test
    fun gcmRefusesAWrongKey() {
        val key = ByteArray(32) { 1 }
        val nonce = ByteArray(12)
        val sealed = Crypto.gcmSeal(key, nonce, "hi".toByteArray())
        assertEquals("hi", String(Crypto.gcmOpen(key, nonce, sealed)!!))
        assertNull(Crypto.gcmOpen(ByteArray(32), nonce, sealed))
    }

    @Test
    fun scryptBudgetCountsScratchSpaceWithoutAllocatingIt() {
        Crypto.checkScrypt(32768, 8, 1) // standard Aegis backup
        // The table alone fits in 256 MiB but the other buffers don't.
        assertThrows(ImportException::class.java) { Crypto.checkScrypt(2, 1 shl 19, 4) }
    }
}
