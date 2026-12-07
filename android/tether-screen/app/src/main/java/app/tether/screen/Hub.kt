// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import android.os.Handler
import android.os.Looper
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

    fun setSharing(state: String) {
        sharing = state
        sessions.forEach { it.sendState(state) }
        changed()
    }

    fun changed() {
        main.post { onChange?.invoke() }
    }

    /** A connection asked for the picture. Asks for "Start now" when nothing is being shared. */
    fun watch(ctx: Context, s: Session) {
        main.removeCallbacks(stopLater)
        if (CaptureService.running) {
            s.sendState("on")
            CaptureService.resendLast()
            return
        }
        if (sharing == "asking") {
            s.sendState("asking")
            return
        }
        ask(ctx)
    }

    private fun ask(ctx: Context) {
        setSharing("asking")
        main.post { ConsentActivity.ask(ctx.applicationContext) }
    }

    /** Numbers the dialogs; only the newest one's answer counts. */
    private var lastDialog = 0
    @Volatile private var currentDialog = 0

    /** A dialog opened; returns its number for [declined]. */
    fun dialogOpened(): Int {
        currentDialog = ++lastDialog
        return currentDialog
    }

    /** The dialog closed without "Start now": Cancel, Back, Home, or another app on top of it. */
    fun declined(dialog: Int) {
        if (dialog == currentDialog && sharing == "asking") setSharing("denied")
    }

    /**
     * An app opened from the computer covers the dialog, and Android may close it unanswered. The
     * person is still waiting to share, so show a new dialog on top of the app.
     */
    fun launched(ctx: Context) {
        if (sharing != "asking") return
        currentDialog = 0 // the covered dialog closing is not a "no"
        main.postDelayed({
            if (sharing == "asking" && !CaptureService.running && watchers() > 0) {
                ConsentActivity.ask(ctx.applicationContext)
            }
        }, 800)
    }

    fun unwatch() {
        if (watchers() == 0) {
            main.removeCallbacks(stopLater)
            main.postDelayed(stopLater, LINGER_MS)
        }
        changed()
    }

    fun frame(jpeg: ByteArray) {
        sessions.forEach { if (it.watching) it.sendFrame(jpeg) }
    }
}
