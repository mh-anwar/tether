// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Point
import android.os.Build
import android.provider.Settings
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.security.cert.X509Certificate
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket

private const val TAG = "TetherScreen"

/**
 * The TLS server on port 1765. It runs while something needs it: the accessibility service (screen
 * sharing) or LinkService (two-factor codes, which don't need the accessibility service).
 */
class Server private constructor(private val ctx: Context) {
    @Volatile private var socket: SSLServerSocket? = null
    @Volatile private var stopped = false
    @Volatile var error: String? = null
        private set
    /** Connections still in the handshake: strangers on the network can't tie up every thread. */
    private val handshakes = AtomicInteger(0)

    fun start() {
        Thread({ run() }, "tether-screen-server").start()
    }

    fun stop() {
        stopped = true
        val ss = socket
        Thread {
            try { ss?.close() } catch (_: IOException) {}
        }.start()
        Hub.sessions.forEach { it.close() }
    }

    private fun run() {
        // The port can be busy for a moment (the previous process's socket after Android restarted
        // the app) or for good (another app): keep trying rather than stay off until a restart.
        while (!stopped) {
            val ss = try {
                (Tls.context().serverSocketFactory.createServerSocket() as SSLServerSocket).apply {
                    reuseAddress = true
                    bind(InetSocketAddress(Protocol.PORT))
                    needClientAuth = true
                }
            } catch (e: Exception) {
                Log.w(TAG, "can't listen on ${Protocol.PORT}", e)
                if (error == null) {
                    error = ctx.getString(R.string.port_busy)
                    Hub.changed()
                }
                try { Thread.sleep(5_000) } catch (_: InterruptedException) { return }
                continue
            }
            socket = ss
            if (stopped) {
                try { ss.close() } catch (_: IOException) {}
                return
            }
            if (error != null) {
                error = null
                Hub.changed()
            }
            val phoneFp = Protocol.fingerprint(Tls.certificate().encoded)
            while (!ss.isClosed) {
                val s = try { ss.accept() as SSLSocket } catch (e: IOException) { break }
                if (handshakes.incrementAndGet() > MAX_HANDSHAKES) {
                    handshakes.decrementAndGet()
                    try { s.close() } catch (_: IOException) {}
                    continue
                }
                Thread({ Session.serve(ctx, s, phoneFp) { handshakes.decrementAndGet() } }, "tether-screen-session").start()
            }
            try { ss.close() } catch (_: IOException) {}
        }
    }

    companion object {
        private const val MAX_HANDSHAKES = 4
        private val owners = HashSet<String>()
        // Holds the application context only, which lives as long as the process anyway.
        @SuppressLint("StaticFieldLeak")
        private var current: Server? = null

        /** `owner` ("screen", "codes") needs the server; the first one starts it. */
        @Synchronized
        fun acquire(owner: String, ctx: Context) {
            owners.add(owner)
            if (current == null) current = Server(ctx.applicationContext).also { it.start() }
        }

        /** The last owner to let go stops it. */
        @Synchronized
        fun release(owner: String) {
            owners.remove(owner)
            if (owners.isEmpty()) {
                current?.stop()
                current = null
            }
        }

        val error: String? get() = current?.error
    }
}

/** One computer's connection: the handshake, then its requests, and frames while it watches. */
class Session private constructor(
    private val ctx: Context,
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
                "debugging" -> {
                    val err = Debugging.turnOn(ctx)
                    if (err == null) reply(JSONObject().put("ok", true)) else fail(err)
                }
                in Codes.TYPES -> Codes.handle(ctx, desktop, msg) { reply(it) }
                "apps" -> reply(JSONObject().put("ok", true).put("apps", Apps.list(ctx)))
                "icon" -> {
                    val png = Apps.icon(ctx, msg.optString("package"))
                    if (png != null) reply(JSONObject().put("ok", true).put("png", png)) else fail("No icon")
                }
                "launch" -> {
                    val service = ScreenService.instance
                    val err = if (service == null) ctx.getString(R.string.screen_off) else Apps.launch(service, msg.optString("package"))
                    if (err == null) {
                        reply(JSONObject().put("ok", true))
                        Hub.launched(ctx)
                    } else {
                        fail(err)
                    }
                }
                "stream" -> {
                    val service = ScreenService.instance ?: continue
                    val on = msg.optBoolean("on")
                    if (on && !watching) {
                        watching = true
                        Hub.watch(service, this)
                    } else if (!on && watching) {
                        watching = false
                        Hub.unwatch(this)
                    } else if (on) {
                        // "Share again" after a refusal or a stop.
                        Hub.watch(service, this, again = true)
                    }
                }
                "tap", "longpress", "swipe", "key", "text" -> ScreenService.instance?.input(msg)
                else -> sendJson(JSONObject().put("type", "error").put("code", "unknown").put("message", "unknown message"))
            }
        }
    }

    companion object {
        fun serve(service: Context, socket: SSLSocket, phoneFp: String, handshakeDone: () -> Unit) {
            var counted = true
            fun endHandshake() {
                if (counted) handshakeDone()
                counted = false
            }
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
                val size = ScreenService.instance?.displaySize()
                    ?: service.resources.displayMetrics.let { Point(it.widthPixels, it.heightPixels) }
                // What this side offers: screen sharing needs the accessibility service to be on.
                val features = JSONArray().put("codes").put("debugging")
                if (ScreenService.instance != null) features.put("screen")
                val reply = JSONObject()
                    .put("type", "hello")
                    .put("version", Protocol.VERSION)
                    .put("name", deviceName(service))
                    .put("model", Build.MODEL)
                    .put("sdk", Build.VERSION.SDK_INT)
                    .put("width", size.x)
                    .put("height", size.y)
                    .put("proof", Protocol.proof(desktop.secret, "phone", phoneFp, desktopFp))
                    .put("features", features)
                Protocol.writeFrame(socket.outputStream, Protocol.KIND_JSON, reply.toString().toByteArray())
                endHandshake()
                // The computer pings every 5 s (15 s in older versions); 45 s of silence means it's gone.
                socket.soTimeout = 45_000
                val session = Session(service, socket, desktop)
                // The same computer again (after a network change or sleep): its old connection is
                // dead but may not know yet, and would keep counting as a window watching.
                Hub.sessions.filter { it.desktop.fp == desktop.fp }.forEach {
                    Hub.sessions.remove(it)
                    it.close()
                }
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
                endHandshake()
                try { socket.close() } catch (_: IOException) {}
            }
        }

        private fun deviceName(ctx: Context): String =
            Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
                ?: Build.MODEL
    }
}
