// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Point
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.BindException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.cert.X509Certificate
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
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
    private val handshakes = Handshakes()

    fun start() {
        Thread({ run() }, "tether-screen-server").start()
    }

    fun stop() {
        stopped = true
        // Closed right here, so a server started next (screen control off, codes still on) finds the port free.
        try { socket?.close() } catch (_: IOException) {}
        Hub.sessions.forEach { it.close() }
    }

    private fun run() {
        // The port can be busy for a moment (the previous process's socket after Android restarted
        // the app) or for good (another app): keep trying rather than stay off until a restart, and
        // only say so once it has lasted.
        var failures = 0
        while (!stopped) {
            val phoneFp: String
            val ss = try {
                phoneFp = Protocol.fingerprint(Tls.certificate().encoded)
                (Tls.context().serverSocketFactory.createServerSocket() as SSLServerSocket).apply {
                    reuseAddress = true
                    needClientAuth = true
                    bind(InetSocketAddress(Protocol.PORT))
                }
            } catch (e: Exception) {
                Log.w(TAG, "can't listen on ${Protocol.PORT}", e)
                failures++
                if (failures == QUICK_RETRIES) {
                    error = ctx.getString(if (e is BindException) R.string.port_busy else R.string.key_broken)
                    Hub.changed()
                }
                Thread.sleep(if (failures < QUICK_RETRIES) 500 else 5_000)
                continue
            }
            failures = 0
            socket = ss
            if (stopped) {
                try { ss.close() } catch (_: IOException) {}
                return
            }
            if (error != null) {
                error = null
                Hub.changed()
            }
            while (!ss.isClosed) {
                val s = try { ss.accept() as SSLSocket } catch (e: IOException) { break }
                val handshake = handshakes.begin(s)
                if (handshake == null) {
                    try { s.close() } catch (_: IOException) {}
                    continue
                }
                Thread({ Session.serve(ctx, s, phoneFp, handshake) }, "tether-screen-session").start()
            }
            try { ss.close() } catch (_: IOException) {}
        }
    }

    companion object {
        private const val QUICK_RETRIES = 6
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

/**
 * Connections that haven't proved who they are yet. Each has [DEADLINE_MS] in all, however slowly it
 * talks, and each address only a few at once, so a stranger on the network can't keep a paired
 * computer out by holding connections open.
 */
class Handshakes {
    private val open = HashMap<InetAddress, Int>()
    private val timer = ScheduledThreadPoolExecutor(1) { r -> Thread(r, "tether-screen-deadline").apply { isDaemon = true } }
        .apply { removeOnCancelPolicy = true }

    /** Null when there are too many already; otherwise call [Handshake.end] when it is over. */
    @Synchronized
    fun begin(socket: Socket): Handshake? {
        val from = socket.inetAddress
        val same = open[from] ?: 0
        if (same >= MAX_PER_ADDRESS || open.values.sum() >= MAX_TOTAL) return null
        open[from] = same + 1
        val deadline = timer.schedule({ try { socket.close() } catch (_: IOException) {} }, DEADLINE_MS, TimeUnit.MILLISECONDS)
        return Handshake(from, deadline)
    }

    @Synchronized
    private fun release(from: InetAddress) {
        val left = (open[from] ?: return) - 1
        if (left == 0) open.remove(from) else open[from] = left
    }

    inner class Handshake(private val from: InetAddress, private val deadline: ScheduledFuture<*>) {
        private var over = false

        /** Safe to call twice. */
        fun end() {
            if (over) return
            over = true
            deadline.cancel(false)
            release(from)
        }
    }

    companion object {
        const val MAX_PER_ADDRESS = 3
        const val MAX_TOTAL = 24
        private const val DEADLINE_MS = 10_000L
    }
}

/** A projection may linger after the last viewer leaves. Only its current viewers can send input. */
internal fun allowsInput(
    connected: Boolean,
    watching: Boolean,
    sharing: String,
    requestedShare: Any,
    activeShare: Any?,
): Boolean = connected && watching && sharing == "on" && requestedShare === activeShare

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
    /** When the computer last sent anything. Picture frames reset a socket timeout, so this is what
     *  decides that it has gone. */
    @Volatile private var heard = SystemClock.elapsedRealtime()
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
            var lastCheck = SystemClock.elapsedRealtime()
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
                val now = SystemClock.elapsedRealtime()
                if (now - lastCheck > 5_000) {
                    lastCheck = now
                    if (now - heard > GONE_MS) break
                }
            }
        } catch (e: Exception) {
            Log.d(TAG, "write ended: $e")
        }
        close()
    }

    fun mayControl(share: CaptureService): Boolean = allowsInput(
        open && this in Hub.sessions, watching, Hub.sharing, share, CaptureService.inputToken,
    )

    private fun readLoop(input: DataInputStream) {
        while (open) {
            heard = SystemClock.elapsedRealtime()
            val msg = Protocol.readJson(input)
            if (!open) return // the computer may have been forgotten or replaced while reading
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
                "tap", "longpress", "swipe", "key", "text" -> {
                    val share = CaptureService.inputToken ?: continue
                    if (mayControl(share)) ScreenService.instance?.input(msg, this, share)
                }
                else -> sendJson(JSONObject().put("type", "error").put("code", "unknown").put("message", "unknown message"))
            }
        }
    }

    companion object {
        /** 45 s without a message from the computer. */
        private const val GONE_MS = 45_000L

        fun serve(service: Context, socket: SSLSocket, phoneFp: String, handshake: Handshakes.Handshake) {
            try {
                socket.tcpNoDelay = true
                socket.startHandshake()
                val cert = socket.session.peerCertificates.firstOrNull() as? X509Certificate
                    ?: throw IOException("no client certificate")
                val desktopFp = Protocol.fingerprint(cert.encoded)
                val input = DataInputStream(socket.inputStream.buffered())
                val hello = Protocol.readJson(input, Protocol.MAX_HELLO)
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
                // What this app can do. Codes are listed even while switched off here: the computer takes
                // their absence for an old app, and Codes answers with the real reason. Screen control
                // depends on the accessibility service; Hub.screenChanged() has the computer ask again.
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
                handshake.end()
                // The computer pings every 5 s (15 s in older versions); silence past this means it's gone.
                socket.soTimeout = 0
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
                handshake.end()
                try { socket.close() } catch (_: IOException) {}
            }
        }

        private fun deviceName(ctx: Context): String =
            Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
                ?: Build.MODEL
    }
}
