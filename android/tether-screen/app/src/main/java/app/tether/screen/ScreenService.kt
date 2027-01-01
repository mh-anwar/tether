// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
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
import android.view.KeyEvent
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import org.json.JSONObject

/**
 * The accessibility service. Android keeps it running while it is turned on, including after a
 * restart, so it hosts the server the computer connects to. It performs the computer's taps,
 * swipes, keys and typing; and being bound by the system, it may open the "Start now" dialog from
 * the background. Until the person has agreed to that in the app ([Setup.controlAgreed]) it does
 * nothing, even when it is turned on in Settings.
 */
class ScreenService : AccessibilityService() {
    private var lastRefusal = 0L

    /**
     * Android shows services a password as dots, so before Android 14 the only way to add to one is
     * to remember what was typed into it from here.
     */
    private var password: Pair<AccessibilityNodeInfo, String>? = null

    override fun onServiceConnected() {
        // From Android 14: on 13 the framework crashes the app over it (kdeconnect-android's
        // mouse_receiver_service.xml has the details).
        if (Build.VERSION.SDK_INT >= 34) {
            serviceInfo = serviceInfo.apply { flags = flags or AccessibilityServiceInfo.FLAG_INPUT_METHOD_EDITOR }
        }
        bound = this
        if (Setup.controlAgreed(this)) start()
    }

    private fun start() {
        instance = this
        Server.acquire("screen", this)
        LinkService.sync(this)
        Hub.screenChanged()
    }

    override fun onDestroy() {
        if (bound === this) bound = null
        if (instance === this) {
            instance = null
            Server.release("screen")
            LinkService.sync(this)
        }
        clearTyping()
        Hub.screenChanged()
        super.onDestroy()
    }

    // A different app or window must never inherit the previous field's contents.
    override fun onAccessibilityEvent(event: AccessibilityEvent?) = clearTyping()

    @Synchronized
    fun clearTyping() {
        password = null
    }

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

    /** The session or projection may have ended while this input waited for the service lock. */
    @Synchronized
    fun input(msg: JSONObject, session: Session, share: CaptureService) {
        if (instance !== this || !session.mayControl(share)) return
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
                if (asKeyboard(null)) return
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
        if (asKeyboard(add)) return
        val node = focused() ?: return
        val (text, start, end) = current(node)
        setText(node, text.replaceRange(start, end, add), start + add.length)
    }

    /**
     * Types [text], or a backspace for null, the way a keyboard does, which also works in password
     * fields and web pages. False when Android can't here, or no field takes input.
     */
    private fun asKeyboard(text: String?): Boolean {
        if (Build.VERSION.SDK_INT < 34) return false
        val field = inputMethod?.currentInputConnection ?: return false
        if (text != null) {
            field.commitText(text, 1, null)
        } else {
            field.sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
            field.sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL))
        }
        return true
    }

    private fun focused(): AccessibilityNodeInfo? =
        findFocus(AccessibilityNodeInfo.FOCUS_INPUT)?.takeIf { it.isEditable }

    /** The field's text without its hint, and the selection clamped to it. */
    private fun current(node: AccessibilityNodeInfo): Triple<String, Int, Int> {
        val shown = if (node.isShowingHintText) "" else node.text?.toString() ?: ""
        // A password with anything in it that didn't come from here can't be added to: start it over.
        val text = if (!node.isPassword) shown else {
            password?.takeIf { (field, typed) -> field == node && typed.length == shown.length }?.second ?: ""
        }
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
        val changed = node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)
        password = if (changed && node.isPassword) node to text else null
        if (!changed) return
        val sel = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
    }

    companion object {
        /** The service while it may act: turned on in Settings and agreed to in the app. */
        @Volatile var instance: ScreenService? = null
            private set

        /** Turned on in Settings, agreed to or not. */
        private var bound: ScreenService? = null

        /** The person just agreed in the app. */
        fun agreed() {
            if (instance == null) bound?.start()
        }

        private const val CHANNEL_PROBLEMS = "problems"
        private const val NOTIFICATION_REFUSED = 3
    }
}
