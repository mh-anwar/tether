// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class OtpTest {
    private val sha1Key = "12345678901234567890".toByteArray()
    private val sha256Key = "12345678901234567890123456789012".toByteArray()
    private val sha512Key = "1234567890123456789012345678901234567890123456789012345678901234".toByteArray()

    @Test
    fun hotpMatchesRfc4226() {
        val want = listOf("755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871", "520489")
        want.forEachIndexed { c, w -> assertEquals("counter $c", w, Otp.hotp(sha1Key, c.toLong(), 6, "SHA1")) }
    }

    @Test
    fun totpMatchesRfc6238() {
        val rows = listOf(
            listOf(59L, "94287082", "46119246", "90693936"),
            listOf(1111111109L, "07081804", "68084774", "25091201"),
            listOf(1111111111L, "14050471", "67062674", "99943326"),
            listOf(1234567890L, "89005924", "91819424", "93441116"),
            listOf(2000000000L, "69279037", "90698825", "38618901"),
            listOf(20000000000L, "65353130", "77737706", "47863826"),
        )
        for (r in rows) {
            val t = r[0] as Long
            assertEquals(r[1], Otp.totp(sha1Key, t, 30, 8, "SHA1"))
            assertEquals(r[2], Otp.totp(sha256Key, t, 30, 8, "SHA256"))
            assertEquals(r[3], Otp.totp(sha512Key, t, 30, 8, "SHA512"))
        }
        assertEquals("287082", Otp.totp(sha1Key, 119, 60, 6, "SHA1"))
    }

    @Test
    fun accountCodesCountDownAndHideTheSecret() {
        val a = Otp.parseOtpauth("otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ")
        assertEquals("287082" to 1, a.code(59))
        assertEquals(30, a.code(60).second)
        assertFalse(a.toString().contains("GEZDGNBV"))
        assertFalse(a.publicJson().has("secret"))
    }

    @Test
    fun base32ForgivesTyping() {
        assertEquals("JBSWY3DPEHPK3PXP", Otp.base32Encode("Hello!".toByteArray() + byteArrayOf(0xde.toByte(), 0xad.toByte(), 0xbe.toByte(), 0xef.toByte())))
        assertEquals("JBSWY3DPEHPK3PXP", Otp.base32Encode(Otp.base32Decode("jbsw y3dp-ehpk 3pxp====")!!))
        for (n in 0 until 40) {
            val data = ByteArray(n) { (it * 37).toByte() }
            assertTrue(data.contentEquals(Otp.base32Decode(Otp.base32Encode(data))))
        }
        assertNull(Otp.base32Decode("JBSW0"))
    }

    @Test
    fun otpauthLinksParseAndRoundTrip() {
        val a = Otp.parseOtpauth("otpauth://totp/ACME%20Co:john.doe@email.com?secret=HXDMVJECJJWSRB3HWIZR4IFUGFTMXBOZ&issuer=ACME%20Co&algorithm=SHA256&digits=8&period=60")
        assertEquals(listOf("ACME Co", "john.doe@email.com", "SHA256", 8, 60), listOf(a.issuer, a.name, a.algo, a.digits, a.period))
        val b = Otp.parseOtpauth("OTPAUTH://TOTP/Old:me?secret=jbswy3dpehpk3pxp&issuer=New")
        assertEquals("New" to "me", b.issuer to b.name)
        val h = Otp.parseOtpauth("otpauth://hotp/Bank:me?secret=JBSWY3DPEHPK3PXP&counter=42&algorithm=SHA512")
        assertEquals(listOf("hotp", 42L, "SHA512"), listOf(h.kind, h.counter, h.algo))
        for (x in listOf(a, b, h)) assertEquals(x.copy(id = ""), Otp.parseOtpauth(Otp.toOtpauth(x)).copy(id = ""))
    }

    @Test
    fun otpauthLinksRefuseWhatCantWork() {
        for ((uri, why) in listOf(
            "https://example.com" to "otpauth",
            "otpauth://totp/x?issuer=a" to "no key",
            "otpauth://totp/x?secret=0000" to "isn't valid",
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&algorithm=MD5" to "MD5",
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&digits=4" to "4 digits",
            "otpauth://totp/x?secret=JBSWY3DPEHPK3PXP&period=1" to "every 1 seconds",
            "otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP" to "no counter",
            "otpauth://steam/x?secret=JBSWY3DPEHPK3PXP" to "Steam",
            "otpauth://totp/?secret=JBSWY3DPEHPK3PXP" to "no name",
        )) {
            try {
                Otp.parseOtpauth(uri)
                fail(uri)
            } catch (e: ImportException) {
                assertTrue("$uri: ${e.message}", e.message!!.contains(why))
            }
        }
    }

    @Test
    fun googleMigrationParses() {
        val m = Otp.parseMigration("otpauth-migration://offline?data=CjEKCkhlbGxvId6tvu8SGEV4YW1wbGU6YWxpY2VAZ29vZ2xlLmNvbRoHRXhhbXBsZTAC")
        val a = m.accounts.single()
        assertEquals(listOf("Example", "alice@google.com", "JBSWY3DPEHPK3PXP", "totp"), listOf(a.issuer, a.name, a.secret, a.kind))
        assertEquals(1, m.batchSize)
        try {
            Otp.parseMigration("otpauth-migration://offline?data=CjEK")
            fail("cut short")
        } catch (e: ImportException) {
            assertTrue(e.message!!.contains("damaged"))
        }
    }

    @Test
    fun labelsPreserveLiteralPlusAndEncodedPlus() {
        for (label in listOf("me+work", "me%2Bwork")) {
            assertEquals("me+work", Otp.parseOtpauth("otpauth://totp/$label?secret=MY").name)
        }
    }

    @Test
    fun aBrokenKeyIsNotSilentlyShortened() {
        for (key in listOf("JBSWY3DPX", "MYA", "JBSW=Y3DP")) assertNull(key, Otp.base32Decode(key))
        assertEquals("f", String(Otp.base32Decode("MY======")!!))
    }

    @Test
    fun hotpNeverResetsANegativeCounterToZero() {
        assertThrows(ImportException::class.java) { Otp.parseOtpauth("otpauth://hotp/X?secret=MY&counter=-1") }
    }

    @Test
    fun invalidLinkParametersDoNotFallBackToDefaults() {
        for (param in listOf("digits=4294967302", "period=4294967326", "period=%", "digits=6&digits=8")) {
            assertThrows(param, ImportException::class.java) { Otp.parseOtpauth("otpauth://totp/X?secret=MY&$param") }
        }
    }

    @Test
    fun googlePartMustBelongToItsBatch() {
        // A single exported entry, followed by batch_size=2 and batch_index=2 (zero-based).
        val payload = "CjEKCkhlbGxvId6tvu8SGEV4YW1wbGU6YWxpY2VAZ29vZ2xlLmNvbRoHRXhhbXBsZTACGAIgAg=="
        assertThrows(ImportException::class.java) { Otp.parseMigration("otpauth-migration://offline?data=$payload") }
    }

    @Test
    fun unreadableStoredCounterIsNotReset() {
        val original = Otp.parseOtpauth("otpauth://hotp/X?secret=MY&counter=12")
        assertEquals(original, Account.fromJson(original.toJson()))
        val invalid = original.toJson().put("counter", "unreadable")
        assertThrows(ImportException::class.java) { Account.fromJson(invalid) }
    }
}
