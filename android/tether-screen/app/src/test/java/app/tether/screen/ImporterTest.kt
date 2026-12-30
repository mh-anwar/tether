// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/** Against the sample exports in src/test/resources/import, made by testing/codes/make_fixtures.py. */
class ImporterTest {
    private fun file(name: String): ByteArray =
        javaClass.getResourceAsStream("/import/$name")!!.use { it.readBytes() }

    private fun accounts(name: String, password: String? = null): Importer.Result.Accounts {
        val r = Importer.read(file(name), password)
        assertTrue("$name: $r", r is Importer.Result.Accounts)
        return r as Importer.Result.Accounts
    }

    private fun labels(r: Importer.Result.Accounts) = r.accounts.map { it.label() }

    private fun needsPassword(name: String, password: String?, wrong: Boolean, format: String) {
        val r = Importer.read(file(name), password)
        assertTrue("$name: $r", r is Importer.Result.NeedsPassword)
        r as Importer.Result.NeedsPassword
        assertEquals(wrong, r.wrong)
        assertEquals(format, r.format)
    }

    @Test
    fun aegisPlain() {
        val r = accounts("aegis-plain.json")
        assertEquals("Aegis", r.format)
        assertEquals(listOf("GitHub (me@example.com)", "Bank (card)", "Shop"), labels(r))
        assertEquals(listOf("Steam (gamer)"), r.skipped)
        val bank = r.accounts[1]
        assertEquals(listOf("hotp", "SHA256", 8, 5L), listOf(bank.kind, bank.algo, bank.digits, bank.counter))
        val shop = r.accounts[2]
        assertEquals(listOf("SHA512", 7, 60), listOf(shop.algo, shop.digits, shop.period))
    }

    @Test
    fun aegisEncrypted() {
        needsPassword("aegis-encrypted.json", null, false, "Aegis")
        needsPassword("aegis-encrypted.json", "wrong", true, "Aegis")
        val r = accounts("aegis-encrypted.json", "correct horse")
        assertEquals("Aegis (encrypted)", r.format)
        assertEquals(listOf("GitHub (me@example.com)", "Bank (card)", "Shop"), labels(r))
        assertEquals("JBSWY3DPEHPK3PXP", r.accounts[0].secret)
    }

    @Test
    fun twoFas() {
        val plain = accounts("2fas-plain.2fas")
        assertEquals(listOf("GitLab (me)", "Shop (buyer)", "Counter (c)"), labels(plain))
        assertEquals(listOf("Valve (gamer)"), plain.skipped)
        assertEquals(3L, plain.accounts[2].counter)
        needsPassword("2fas-encrypted.2fas", null, false, "2FAS")
        needsPassword("2fas-encrypted.2fas", "nope", true, "2FAS")
        val enc = accounts("2fas-encrypted.2fas", "pass1234")
        assertEquals("2FAS (encrypted)", enc.format)
        assertEquals(labels(plain), labels(enc))
    }

    @Test
    fun andOtp() {
        val plain = accounts("andotp-plain.json")
        assertEquals(listOf("GitHub (me)", "Bank (card)"), labels(plain))
        assertEquals(listOf("Steam (gamer)"), plain.skipped)
        needsPassword("andotp-encrypted.json.aes", null, false, "andOTP")
        needsPassword("andotp-encrypted.json.aes", "nope", true, "andOTP")
        val enc = accounts("andotp-encrypted.json.aes", "andpass")
        assertEquals("andOTP (encrypted)", enc.format)
        assertEquals(labels(plain), labels(enc))
    }

    @Test
    fun freeOtpPlusProtonBitwardenEnte() {
        val f = accounts("freeotp-plus.json")
        assertEquals(listOf("GitHub (me)", "Bank (card)"), labels(f))
        assertEquals("JBSWY3DPEHPK3PXP", f.accounts[0].secret)
        assertEquals("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ", f.accounts[1].secret)

        val p = accounts("proton.json")
        assertEquals("Proton Authenticator", p.format)
        assertEquals(listOf("GitHub (me)", "Shop (shopper)"), labels(p))
        assertEquals(listOf("Steam"), p.skipped)

        val b = accounts("bitwarden.json")
        assertEquals(listOf("GitHub (me)", "Mail (you@example.com)"), labels(b))
        assertEquals(listOf("Game (g)"), b.skipped)
        assertEquals("KRSXG5CTMVRXEZLUKN2HE2LOM4", b.accounts[1].secret)

        val e = accounts("ente-plain.txt")
        assertEquals(listOf("GitHub (me)", "Bank (card)"), labels(e))
        assertEquals(7L, e.accounts[1].counter)
    }

    @Test
    fun googleBatchesSayWhichPartTheyAre() {
        val one = accounts("google-batch-1.txt")
        assertEquals("Google Authenticator", one.format)
        assertEquals(listOf("GitHub (me)", "Bank (card)"), labels(one))
        assertEquals(0, one.migration!!.batchIndex)
        assertEquals(2, one.migration!!.batchSize)
        assertEquals(1234567L, one.migration!!.batchId)
        val two = accounts("google-batch-2.txt")
        assertEquals(listOf("Shop (buyer)"), labels(two))
        assertEquals(listOf("Old (legacy)"), two.skipped)
        assertEquals(1, two.migration!!.batchIndex)
    }

    @Test
    fun repeatsInsideAFileAreDroppedAndErrorsNameTheProblem() {
        val twice = "otpauth://totp/A:a?secret=JBSWY3DPEHPK3PXP\notpauth://totp/B:b?secret=jbsw y3dp ehpk 3pxp\n"
        assertEquals(1, (Importer.read(twice.toByteArray(), null) as Importer.Result.Accounts).accounts.size)
        for ((text, why) in listOf(
            "hello" to "Aegis, 2FAS",
            "{\"x\": 1}" to "isn't an export",
            "{broken" to "damaged",
            "{\"kdfParams\":{},\"encryptedData\":\"x\"}" to "Ente Auth",
            "{\"encrypted\":true,\"items\":[]}" to "Bitwarden",
        )) {
            try {
                Importer.read(text.toByteArray(), null)
                fail(text)
            } catch (e: ImportException) {
                assertTrue("$text: ${e.message}", e.message!!.contains(why))
            }
        }
    }

    @Test
    fun backupRoundTripsThroughTheAegisFormat() {
        val mine = accounts("aegis-plain.json").accounts
        // A small N keeps the test quick; real backups use Aegis's 2^15.
        val file = Backup.export(mine, "s3cret", n = 1024)
        assertTrue(Importer.read(file, null) is Importer.Result.NeedsPassword)
        val back = Importer.read(file, "s3cret") as Importer.Result.Accounts
        assertEquals("Aegis (encrypted)", back.format)
        assertEquals(mine.map { it.copy(id = "") }, back.accounts.map { it.copy(id = "") })
        assertTrue(Importer.read(file, "other") is Importer.Result.NeedsPassword)
    }

    @Test
    fun damagedSettingsAreSkippedRatherThanChangingTheCode() {
        val entries = """[
            {"label":"Good","secret":"MY"},
            {"label":"Digits","secret":"ME","digits":"six"},
            {"label":"Fraction","secret":"MI","period":30.5},
            {"label":"Counter","secret":"MM","type":"HOTP","counter":"bad"},
            {"label":"Overflow","secret":"MQ","type":"HOTP","counter":9223372036854775808}
        ]"""
        val result = Importer.read(entries.toByteArray(), null) as Importer.Result.Accounts
        assertEquals(listOf("Good"), labels(result))
        assertEquals(listOf("Digits", "Fraction", "Counter", "Overflow"), result.skipped)
    }

    @Test
    fun freeOtpBytesNeverWrapAround() {
        val text = """{"tokens":[{"label":"Bad","secret":[256]}]}"""
        val result = Importer.read(text.toByteArray(), null) as Importer.Result.Accounts
        assertEquals(listOf("Bad"), result.skipped)
        assertTrue(result.accounts.isEmpty())
    }

    @Test
    fun rejectPartialOrUnreasonablyNestedJson() {
        val text = String(file("aegis-plain.json"))
        for (bad in listOf(text + "{}", text.replaceFirst("{", "{\"extra\":" + "[".repeat(64) + "]".repeat(64) + ","))) {
            assertThrows(ImportException::class.java) { Importer.read(bad.toByteArray(), null) }
        }
    }

    @Test
    fun malformedEncryptedHeaderIsAnImportError() {
        val text = """{"header":{},"db":"abc"}"""
        val bad = text.replace("{}", "null")
        assertThrows(ImportException::class.java) { Importer.read(bad.toByteArray(), "test") }
    }
}
