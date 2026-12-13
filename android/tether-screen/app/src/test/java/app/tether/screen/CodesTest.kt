// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.json.JSONObject
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CodesTest {
    private fun req(from: String?, confirm: Boolean?) = JSONObject().put("type", "code").apply {
        if (from != null) put("from", from)
        if (confirm != null) put("confirm", confirm)
    }

    @Test
    fun agentsAreAskedOnlyWhenTheComputerSaysSo() {
        // Owner's decision, 2026-12-12: an agent gets codes without a question by default.
        assertFalse(Codes.mustConfirm(req("agent", false), confirmAll = false))
        assertFalse(Codes.mustConfirm(req("agent", null), confirmAll = false))
        assertFalse(Codes.mustConfirm(req(null, null), confirmAll = false))
        assertTrue(Codes.mustConfirm(req("agent", true), confirmAll = false))
    }

    @Test
    fun thePhoneSwitchAsksForEveryone() {
        for (from in listOf("window", "cli", "agent", null)) {
            assertTrue(from.toString(), Codes.mustConfirm(req(from, false), confirmAll = true))
        }
        assertFalse(Codes.mustConfirm(req("window", false), confirmAll = false))
        assertTrue(Codes.mustConfirm(req("window", true), confirmAll = false))
    }
}
