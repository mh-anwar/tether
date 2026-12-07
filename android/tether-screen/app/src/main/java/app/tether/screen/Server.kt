// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import android.os.Build
import android.provider.Settings
import android.util.Log
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.security.cert.X509Certificate
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket

private const val TAG = "TetherScreen"

/** The TLS server on port 1765, run by the accessibility service while it is on. */
class Server(private val service: ScreenService) {
    @Volatile private var socket: SSLServerSocket? = null
    @Volatile var error: String? = null
        private set

    fun start() {
        Thread({ run() }, "tether-screen-server").start()
    }

    fun stop() {
        val ss = socket
        Thread {
            try { ss?.close() } catch (_: IOException) {}
        }.start()
        Hub.sessions.forEach { it.close() }
    }

    private fun run() {
        val ss = try {
            (Tls.context().serverSocketFactory.createServerSocket() as SSLServerSocket).apply {
                reuseAddress = true
                bind(InetSocketAddress(Protocol.PORT))
                needClientAuth = true
            }
        } catch (e: Exception) {
            Log.w(TAG, "can't listen on ${Protocol.PORT}", e)
            error = service.getString(R.string.port_busy)
            Hub.changed()
            return
        }
        socket = ss
        error = null
        val phoneFp = Protocol.fingerprint(Tls.certificate().encoded)
        while (!ss.isClosed) {
            val s = try { ss.accept() as SSLSocket } catch (e: IOException) { break }
            Thread({ Session.serve(service, s, phoneFp) }, "tether-screen-session").start()
        }
    }
}

/** One computer's connection: the handshake, then its requests, and frames while it watches. */
class Session private constructor(
    private val service: ScreenService,
    private val socket: SSLSocket,
    val desktop: Desktop,
) {
    @Volatile var watching = false
        private set
    private val out = LinkedBlockingQueue<Pair<Int, ByteArray>>()
    /** Only the newest frame waits: a slow network drops frames instead of building a delay. */
    private val nextFrame = AtomicReference<ByteArray?>(null)
    private val wake = Object()
    @Volatile private var open = true

    fun sendJson(o: JSONObject) {
        out.add(Protocol.KIND_JSON to o.toString().toByteArray(Charsets.UTF_8))
        synchronized(wake) { wake.notifyAll() }
    }

    fun sendState(state: String) = sendJson(JSONObject().put("type", "state").put("state", state))

    fun sendFrame(jpeg: ByteArray) {
        nextFrame.set(jpeg)
        synchronized(wake) { wake.notifyAll() }
    }

    /** Safe from any thread: closing TLS writes to the network, which Android forbids on the main one. */
    fun close() {
        open = false
        synchronized(wake) { wake.notifyAll() }
        Thread {
            try { socket.close() } catch (_: IOException) {}
        }.start()
    }

    private fun writeLoop() {
        try {
            val stream = BufferedOutputStream(socket.outputStream, 64 * 1024)
            while (open) {
                val msg = out.poll()
                if (msg != null) {
                    Protocol.writeFrame(stream, msg.first, msg.second)
                    continue
                }
                val frame = nextFrame.getAndSet(null)
                if (frame != null) {
                    Protocol.writeFrame(stream, Protocol.KIND_FRAME, frame)
                    continue
                }
                synchronized(wake) {
                    if (out.isEmpty() && nextFrame.get() == null && open) wake.wait(1000)
                }
            }
        } catch (e: Exception) {
            Log.d(TAG, "write ended: $e")
        }
        close()
    }

    private fun readLoop(input: DataInputStream) {
        while (open) {
            val msg = Protocol.readJson(input)
            val id = msg.opt("id")
            fun reply(o: JSONObject) = sendJson(o.put("type", "result").put("id", id))
            fun fail(text: String) = reply(JSONObject().put("ok", false).put("error", text))
            when (msg.optString("type")) {
                "ping" -> reply(JSONObject().put("ok", true))
                "apps" -> reply(JSONObject().put("ok", true).put("apps", Apps.list(service)))
                "icon" -> {
                    val png = Apps.icon(service, msg.optString("package"))
                    if (png != null) reply(JSONObject().put("ok", true).put("png", png)) else fail("No icon")
                }
                "launch" -> {
                    val err = Apps.launch(service, msg.optString("package"))
                    if (err == null) {
                        reply(JSONObject().put("ok", true))
                        Hub.launched(service)
                    } else {
                        fail(err)
                    }
                }
                "stream" -> {
                    val on = msg.optBoolean("on")
                    if (on && !watching) {
                        watching = true
                        Hub.watch(service, this)
                    } else if (!on && watching) {
                        watching = false
                        Hub.unwatch()
                    } else if (on) {
                        // "Share again" after a refusal or a stop.
                        Hub.watch(service, this)
                    }
                }
                "tap", "longpress", "swipe", "key", "text" -> service.input(msg)
                else -> sendJson(JSONObject().put("type", "error").put("code", "unknown").put("message", "unknown message"))
            }
        }
    }

    companion object {
        fun serve(service: ScreenService, socket: SSLSocket, phoneFp: String) {
            try {
                socket.tcpNoDelay = true
                socket.soTimeout = 10_000
                socket.startHandshake()
                val cert = socket.session.peerCertificates.firstOrNull() as? X509Certificate
                    ?: throw IOException("no client certificate")
                val desktopFp = Protocol.fingerprint(cert.encoded)
                val input = DataInputStream(socket.inputStream.buffered())
                val hello = Protocol.readJson(input)
                val desktop = Store.byFingerprint(service, desktopFp)
                val expected = desktop?.let { Protocol.proof(it.secret, "desktop", phoneFp, desktopFp) }
                if (desktop == null || expected == null || !Protocol.proofMatches(hello.optString("proof", ""), expected)) {
                    val o = JSONObject().put("type", "error").put("code", "not-paired")
                    Protocol.writeFrame(socket.outputStream, Protocol.KIND_JSON, o.toString().toByteArray())
                    socket.close()
                    return
                }
                val size = service.displaySize()
                val reply = JSONObject()
                    .put("type", "hello")
                    .put("version", Protocol.VERSION)
                    .put("name", deviceName(service))
                    .put("model", Build.MODEL)
                    .put("sdk", Build.VERSION.SDK_INT)
                    .put("width", size.x)
                    .put("height", size.y)
                    .put("proof", Protocol.proof(desktop.secret, "phone", phoneFp, desktopFp))
                Protocol.writeFrame(socket.outputStream, Protocol.KIND_JSON, reply.toString().toByteArray())
                // The computer pings every 15 s; 45 s of silence means it's gone.
                socket.soTimeout = 45_000
                val session = Session(service, socket, desktop)
                Hub.sessions.add(session)
                Hub.changed()
                Thread({ session.writeLoop() }, "tether-screen-writer").start()
                session.sendState(if (CaptureService.running) "on" else Hub.sharing.takeIf { it != "on" } ?: "off")
                try {
                    session.readLoop(input)
                } finally {
                    Hub.sessions.remove(session)
                    session.close()
                    if (session.watching) Hub.unwatch() else Hub.changed()
                }
            } catch (e: SocketTimeoutException) {
                Log.d(TAG, "connection timed out")
            } catch (e: Exception) {
                Log.d(TAG, "connection ended: $e")
            } finally {
                try { socket.close() } catch (_: IOException) {}
            }
        }

        private fun deviceName(ctx: Context): String =
            Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
                ?: Build.MODEL
    }
}
