// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.InetAddress
import java.net.Socket

class ServerTest {
    @Test
    fun onlyAConnectedViewerMayControlAnActiveShare() {
        val share = Any()
        assertTrue(allowsInput(true, true, "on", share, share))
        assertFalse(allowsInput(false, true, "on", share, share))
        assertFalse(allowsInput(true, false, "on", share, share))
        for (state in listOf("off", "asking", "denied", "stopped")) {
            assertFalse(allowsInput(true, true, state, share, share))
        }
    }

    @Test
    fun waitingInputIsDroppedWhenSharingStopsOrRestarts() {
        val old = Any()
        val next = Any()
        assertFalse(allowsInput(true, true, "on", old, null))
        assertFalse(allowsInput(true, true, "on", old, next))
        assertTrue(allowsInput(true, true, "on", next, next))
    }

    private class From(private val address: String) : Socket() {
        override fun getInetAddress(): InetAddress = InetAddress.getByName(address)
    }

    private fun frame(kind: Int, body: ByteArray): DataInputStream {
        val out = ByteArrayOutputStream()
        Protocol.writeFrame(out, kind, body)
        return DataInputStream(ByteArrayInputStream(out.toByteArray()))
    }

    @Test
    fun oneStrangerCannotKeepOthersOut() {
        val h = Handshakes()
        val stranger = List(Handshakes.MAX_PER_ADDRESS) { h.begin(From("192.0.2.1")) }
        stranger.forEach { assertNotNull(it) }
        assertNull(h.begin(From("192.0.2.1")))
        assertNotNull(h.begin(From("192.0.2.2")))
    }

    @Test
    fun handshakesHaveATotalLimit() {
        val h = Handshakes()
        repeat(Handshakes.MAX_TOTAL) { assertNotNull(h.begin(From("192.0.2.$it"))) }
        assertNull(h.begin(From("198.51.100.1")))
    }

    @Test
    fun endingTwiceFreesOnePlace() {
        val h = Handshakes()
        val open = List(Handshakes.MAX_PER_ADDRESS) { h.begin(From("192.0.2.1")) }
        open[0]!!.end()
        open[0]!!.end()
        assertNotNull(h.begin(From("192.0.2.1")))
        assertNull(h.begin(From("192.0.2.1")))
    }

    @Test
    fun readsAMessage() {
        val msg = Protocol.readJson(frame(Protocol.KIND_JSON, """{"type":"ping"}""".toByteArray()))
        assertEquals("ping", msg.getString("type"))
    }

    @Test
    fun refusesALongHelloWithoutReadingIt() {
        // Only the header: with the length trusted, this would allocate and then wait for the rest.
        val head = DataInputStream(ByteArrayInputStream(byteArrayOf(1, 0, 0x7f, 0, 0)))
        val e = assertThrows(IOException::class.java) { Protocol.readJson(head, Protocol.MAX_HELLO) }
        assertEquals("message of ${0x7f0000} bytes", e.message)
    }

    @Test
    fun refusesAPictureFromTheComputer() {
        val body = JSONObject().toString().toByteArray()
        assertThrows(IOException::class.java) { Protocol.readJson(frame(Protocol.KIND_FRAME, body)) }
    }
}
