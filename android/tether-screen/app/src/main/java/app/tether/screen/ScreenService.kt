// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.graphics.Path
import android.graphics.Point
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import org.json.JSONObject

/**
 * The accessibility service. Android keeps it running while it is turned on, including after a
 * restart, so it hosts the server the computer connects to. It performs the computer's taps,
 * swipes, keys and typing; and being bound by the system, it may open the "Start now" dialog from
 * the background.
 */
class ScreenService : AccessibilityService() {
    private var lastRefusal = 0L

    override fun onServiceConnected() {
        instance = this
        Server.acquire("screen", this)
        LinkService.sync(this)
        // Connections made without us said "no screen" in their hello; the computer reconnects.
        Hub.sessions.forEach { it.close() }
        Hub.changed()
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        LinkService.sync(this)
        Server.release("screen")
        Hub.sessions.forEach { it.close() }
        Hub.changed()
        super.onDestroy()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}

    override fun onInterrupt() {}

    fun displaySize(): Point {
        val wm = getSystemService(WindowManager::class.java)
        return if (Build.VERSION.SDK_INT >= 30) {
            val b = wm.currentWindowMetrics.bounds
            Point(b.width(), b.height())
        } else {
            @Suppress("DEPRECATION")
            Point().also { wm.defaultDisplay.getRealSize(it) }
        }
    }

    /** One input message from the computer (already checked there; checked again here). */
    fun input(msg: JSONObject) {
        val size = displaySize()
        fun px(k: String, max: Int): Float? {
            val v = msg.optDouble(k, -1.0)
            return if (v in 0.0..1.0) (v * (max - 1)).toFloat() else null
        }
        when (msg.optString("type")) {
            "tap", "longpress" -> {
                val x = px("x", size.x) ?: return
                val y = px("y", size.y) ?: return
                stroke(Path().apply { moveTo(x, y) }, if (msg.optString("type") == "tap") 60 else 700)
            }
            "swipe" -> {
                val x1 = px("x1", size.x) ?: return
                val y1 = px("y1", size.y) ?: return
                val x2 = px("x2", size.x) ?: return
                val y2 = px("y2", size.y) ?: return
                val ms = msg.optLong("ms", 300).coerceIn(20, 3000)
                stroke(Path().apply { moveTo(x1, y1); lineTo(x2, y2) }, ms)
            }
            "key" -> key(msg.optString("key"))
            "text" -> type(msg.optString("text").take(4096))
        }
    }

    private fun stroke(path: Path, ms: Long) {
        val g = GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(path, 0, ms)).build()
        refused(dispatchGesture(g, null, null))
    }

    /**
     * Android can leave the service running but cut off from input, seen after the app was updated
     * while turned on: gestures and global actions just return false. Nothing on the computer can
     * fix that, so say on the phone (which the person is looking at through the window) how to.
     */
    private fun refused(ok: Boolean) {
        if (ok) return
        val now = SystemClock.elapsedRealtime()
        if (lastRefusal != 0L && now - lastRefusal < 60_000) return
        lastRefusal = now
        Log.w("TetherScreen", "Android refused a gesture or action")
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_PROBLEMS, getString(R.string.channel_problems), NotificationManager.IMPORTANCE_HIGH),
        )
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val n = Notification.Builder(this, CHANNEL_PROBLEMS)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(getString(R.string.notif_refused_title))
            .setContentText(getString(R.string.notif_refused_text))
            .setStyle(Notification.BigTextStyle().bigText(getString(R.string.notif_refused_text)))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        try {
            nm.notify(NOTIFICATION_REFUSED, n)
        } catch (e: SecurityException) {
            // Notifications not allowed: the log line is all there is.
        }
    }

    private fun key(k: String) {
        when (k) {
            "back" -> refused(performGlobalAction(GLOBAL_ACTION_BACK))
            "home" -> refused(performGlobalAction(GLOBAL_ACTION_HOME))
            "recents" -> refused(performGlobalAction(GLOBAL_ACTION_RECENTS))
            "enter" -> {
                val node = focused() ?: return
                if (Build.VERSION.SDK_INT >= 30) {
                    node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
                } else {
                    type("\n")
                }
            }
            "backspace" -> {
                val node = focused() ?: return
                val (text, start, end) = current(node)
                if (text.isEmpty()) return
                val from = if (start != end) start else (start - 1).coerceAtLeast(0)
                if (from == end) return
                setText(node, text.removeRange(from, end), from)
            }
        }
    }

    /** Inserts at the cursor (or over the selection) of the focused text field. */
    private fun type(add: String) {
        if (add.isEmpty()) return
        val node = focused() ?: return
        val (text, start, end) = current(node)
        setText(node, text.replaceRange(start, end, add), start + add.length)
    }

    private fun focused(): AccessibilityNodeInfo? =
        findFocus(AccessibilityNodeInfo.FOCUS_INPUT)?.takeIf { it.isEditable }

    /** The field's text without its hint, and the selection clamped to it. */
    private fun current(node: AccessibilityNodeInfo): Triple<String, Int, Int> {
        val text = if (node.isShowingHintText) "" else node.text?.toString() ?: ""
        var start = node.textSelectionStart
        var end = node.textSelectionEnd
        if (start < 0 || end < 0 || start > text.length || end > text.length) {
            start = text.length
            end = text.length
        }
        return Triple(text, minOf(start, end), maxOf(start, end))
    }

    private fun setText(node: AccessibilityNodeInfo, text: String, cursor: Int) {
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
        val sel = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
    }

    companion object {
        @Volatile var instance: ScreenService? = null
            private set

        private const val CHANNEL_PROBLEMS = "problems"
        private const val NOTIFICATION_REFUSED = 3
    }
}
