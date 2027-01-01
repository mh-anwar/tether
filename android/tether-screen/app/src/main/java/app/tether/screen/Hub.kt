// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import android.os.Handler
import android.os.Looper
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Shared state between the computer's connections, the accessibility service and screen capture:
 * who is connected, who is watching, and whether sharing is asking, on or off.
 */
object Hub {
    /** off, asking, on, denied, stopped (the words of the protocol's "state" message). */
    @Volatile var sharing: String = "off"
        private set

    val sessions = CopyOnWriteArrayList<Session>()
    private val main = Handler(Looper.getMainLooper())

    /** Sharing ends this long after the last window on the computer closed. */
    private const val LINGER_MS = 120_000L
    private val stopLater = Runnable { CaptureService.stop() }

    /** Changes for the app's own screen. */
    @Volatile var onChange: (() -> Unit)? = null

    fun watchers(): Int = sessions.count { it.watching }

    fun connectedNames(): List<String> = sessions.map { it.desktop.name }.distinct()

    fun connected(d: Desktop): Boolean = sessions.any { it.desktop.fp == d.fp }

    /** The person removed this computer: it's cut off now, and stops seeing the screen now. */
    fun forget(ctx: Context, d: Desktop) {
        Store.remove(ctx, d.fp)
        val (its, others) = sessions.partition { it.desktop.fp == d.fp }
        its.forEach { it.close() }
        if (others.none { it.watching }) CaptureService.stop()
        LinkService.sync(ctx)
        changed()
    }

    /**
     * Computers whose window was open when sharing was turned down or stopped. A window that
     * reconnects after a network change asks to watch again; that must not bring the question back
     * up. Only Share again, or the window closing, clears it.
     */
    private val refused = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()

    fun setSharing(state: String) {
        sharing = state
        if (state == "denied" || state == "stopped") {
            sessions.filter { it.watching }.forEach { refused.add(it.desktop.fp) }
        } else if (state == "on" || state == "asking") {
            refused.clear()
        }
        sessions.forEach { it.sendState(state) }
        changed()
    }

    /** Screen control went on or off: a computer only hears what's offered when it connects. */
    fun screenChanged() {
        sessions.forEach { it.close() }
        changed()
    }

    fun changed() {
        main.post { onChange?.invoke() }
    }

    /**
     * A connection asked for the picture. Asks for "Start now" when nothing is being shared, unless
     * this computer's window is only back after a reconnect and the person had said no.
     * [again] is Share again: an explicit request that always asks.
     */
    fun watch(ctx: Context, s: Session, again: Boolean = false) {
        main.removeCallbacks(stopLater)
        if (again) refused.remove(s.desktop.fp)
        if (CaptureService.running) {
            s.sendState("on")
            CaptureService.watchersChanged()
            return
        }
        if ((sharing == "denied" || sharing == "stopped") && s.desktop.fp in refused) {
            s.sendState(sharing)
            return
        }
        // Share again while the question is up shows it anew: it may be hidden behind an app.
        if (CaptureService.starting || (sharing == "asking" && !again)) {
            s.sendState("asking")
            return
        }
        currentDialog = null
        setSharing("asking")
        main.post { ask(ctx.applicationContext) }
    }

    private fun ask(ctx: Context) {
        if (sharing != "asking" || CaptureService.starting || watchers() == 0) return
        val dialog = UUID.randomUUID().toString()
        currentDialog = dialog
        ConsentActivity.ask(ctx, dialog)
        main.removeCallbacks(expireDialog)
        main.postDelayed(expireDialog, ConsentActivity.NOTIFICATION_MS)
    }

    // Android can keep a covered dialog alive indefinitely. Give it the notification's deadline.
    private val expireDialog = Runnable { declined(currentDialog) }

    // A restored task must not match a new request after the app process restarts.
    @Volatile private var currentDialog: String? = null

    fun isCurrentDialog(dialog: String?): Boolean =
        dialog != null && dialog == currentDialog && sharing == "asking" &&
            !CaptureService.starting && watchers() > 0

    fun declined(dialog: String?) {
        if (isCurrentDialog(dialog)) setSharing("denied")
    }

    /**
     * An app opened from the computer covers the dialog, and Android may close it unanswered. The
     * person is still waiting to share, so show a new dialog on top of the app.
     */
    fun launched(ctx: Context) {
        if (sharing != "asking") return
        currentDialog = null // the covered dialog closing is not a "no"
        main.postDelayed({
            if (sharing == "asking" && !CaptureService.running && !CaptureService.starting && watchers() > 0) {
                ask(ctx.applicationContext)
            }
        }, 800)
    }

    /** A window closed on purpose ([s] said so); a later one may ask again. */
    fun unwatch(s: Session? = null) {
        s?.let { refused.remove(it.desktop.fp) }
        if (watchers() == 0) {
            if (sharing == "asking" && !CaptureService.starting) {
                currentDialog = null
                setSharing("off")
            }
            ScreenService.instance?.clearTyping()
            main.removeCallbacks(stopLater)
            main.postDelayed(stopLater, LINGER_MS)
            CaptureService.watchersChanged()
        }
        changed()
    }

    fun frame(jpeg: ByteArray) {
        sessions.forEach { if (it.watching) it.sendFrame(jpeg) }
    }
}
