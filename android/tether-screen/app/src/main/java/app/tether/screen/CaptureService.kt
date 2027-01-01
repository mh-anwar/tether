// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.SystemClock
import android.util.Log
import android.view.Display
import java.io.ByteArrayOutputStream

/**
 * Holds the screen-sharing session (Android requires a foreground service of the mediaProjection
 * type for it) and turns each new picture of the screen into a JPEG for the computer. Android only
 * produces a picture when something on screen changed, so a still screen costs nothing.
 */
class CaptureService : Service() {
    private var projection: MediaProjection? = null
    private var display: VirtualDisplay? = null
    private var reader: ImageReader? = null
    private val thread = HandlerThread("tether-screen-capture").apply { start() }
    private val handler = Handler(thread.looper)
    private var width = 0
    private var height = 0
    private var lastSent = 0L
    private var pending = false
    private var bitmap: Bitmap? = null
    /** Nobody watches: the projection is kept but draws nowhere, which costs nothing. */
    private var paused = false
    // stopSelf() is asynchronous. Revoke input as soon as sharing is stopped.
    @Volatile private var stopping = false
    /** What the computer hears when this ends while sharing: "off" when nobody watched any more. */
    @Volatile private var endState = "stopped"

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            // "Stop sharing" in the notification: the computer then offers to share again.
            stopping = true
            endState = "stopped"
            stopSelf()
            return START_NOT_STICKY
        }
        val code = intent?.getIntExtra(EXTRA_CODE, 0) ?: 0
        @Suppress("DEPRECATION")
        val data: Intent? = intent?.getParcelableExtra(EXTRA_DATA)
        // Started with startForegroundService, so this must go to the foreground even when there is
        // nothing to do (a second "Start" while already sharing), or Android ends the app. Android 14
        // also wants it up before the projection is taken.
        try {
            startForeground(NOTIFICATION, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        } catch (e: Exception) {
            Log.w(TAG, "can't share in the foreground", e)
            starting = false
            Hub.setSharing("stopped")
            stopSelf()
            return START_NOT_STICKY
        }
        if (projection != null) return START_NOT_STICKY
        val mp = try {
            data?.let { getSystemService(MediaProjectionManager::class.java).getMediaProjection(code, it) }
        } catch (e: Exception) {
            Log.w(TAG, "no projection", e)
            null
        }
        if (mp == null) {
            starting = false
            Hub.setSharing("denied")
            stopSelf()
            return START_NOT_STICKY
        }
        projection = mp
        mp.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                // Stopped from the status bar, by locking on some versions, or by us.
                stopping = true
                handler.post { release() }
                if (current === this@CaptureService && Hub.sharing == "on") Hub.setSharing("stopped")
                stopSelf()
            }

            override fun onCapturedContentResize(w: Int, h: Int) {
                handler.post { resize() }
            }
        }, handler)
        getSystemService(DisplayManager::class.java).registerDisplayListener(rotation, handler)
        handler.post {
            starting = false
            if (stopping) return@post
            val ready = setUp()
            if (stopping) return@post
            if (ready) {
                current = this
                Hub.setSharing("on")
            } else {
                Hub.setSharing("stopped")
                stopSelf()
            }
        }
        return START_NOT_STICKY
    }

    /** Turning the phone changes the screen's shape; Android 14+ also reports it on the projection. */
    private val rotation = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(id: Int) {}
        override fun onDisplayRemoved(id: Int) {}
        override fun onDisplayChanged(id: Int) {
            if (id == Display.DEFAULT_DISPLAY) resize()
        }
    }

    private fun size(): Pair<Int, Int> {
        val p = ScreenService.instance?.displaySize() ?: resources.displayMetrics.let {
            Point(it.widthPixels, it.heightPixels)
        }
        val long = maxOf(p.x, p.y)
        val scale = if (long > MAX_SIZE) MAX_SIZE.toFloat() / long else 1f
        // Even sizes: some encoders and scalers dislike odd ones.
        return ((p.x * scale).toInt() and 1.inv()) to ((p.y * scale).toInt() and 1.inv())
    }

    private fun setUp(): Boolean {
        val mp = projection ?: return false
        val (w, h) = size()
        width = w
        height = h
        val r = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2)
        r.setOnImageAvailableListener({ onImage() }, handler)
        reader = r
        display = try {
            mp.createVirtualDisplay(
                "tether-screen", w, h, resources.displayMetrics.densityDpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, r.surface, null, handler,
            )
        } catch (e: Exception) {
            Log.w(TAG, "no virtual display", e)
            null
        }
        return display != null
    }

    /** Rotation: same session (Android 14 allows one virtual display per consent), new size. */
    private fun resize() {
        val (w, h) = size()
        if (w == width && h == height) return
        width = w
        height = h
        val old = reader
        val r = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2)
        r.setOnImageAvailableListener({ onImage() }, handler)
        reader = r
        display?.resize(w, h, resources.displayMetrics.densityDpi)
        if (!paused) display?.surface = r.surface
        old?.close()
        bitmap = null
    }

    /**
     * Stops drawing when the last window closes and starts again for the next one. Giving the display
     * its surface back makes Android draw the whole screen once, so a window that comes back sees the
     * phone as it is now, even when nothing moves.
     */
    private fun followWatchers() {
        val watched = Hub.watchers() > 0
        if (watched && paused) {
            paused = false
            display?.surface = reader?.surface
        } else if (watched) {
            last?.let { Hub.frame(it) }
        } else if (!paused) {
            paused = true
            display?.surface = null
            last = null
        }
    }

    private fun onImage() {
        val now = SystemClock.uptimeMillis()
        val wait = MIN_INTERVAL_MS - (now - lastSent)
        if (wait > 0) {
            // Too soon: keep the newest picture in the reader and come back for it.
            if (!pending) {
                pending = true
                handler.postDelayed({ pending = false; onImage() }, wait)
            }
            return
        }
        val image = try { reader?.acquireLatestImage() } catch (e: Exception) { null } ?: return
        try {
            if (paused) return
            val plane = image.planes[0]
            val rowWidth = plane.rowStride / plane.pixelStride
            val bmp = bitmap?.takeIf { it.width == rowWidth && it.height == image.height }
                ?: Bitmap.createBitmap(rowWidth, image.height, Bitmap.Config.ARGB_8888).also { bitmap = it }
            bmp.copyPixelsFromBuffer(plane.buffer)
            val out = ByteArrayOutputStream(128 * 1024)
            val visible = if (rowWidth != image.width) Bitmap.createBitmap(bmp, 0, 0, image.width, image.height) else bmp
            visible.compress(Bitmap.CompressFormat.JPEG, QUALITY, out)
            if (visible !== bmp) visible.recycle()
            val jpeg = out.toByteArray()
            last = jpeg
            lastSent = now
            Hub.frame(jpeg)
        } catch (e: Exception) {
            Log.w(TAG, "frame", e)
        } finally {
            image.close()
        }
    }

    private fun release() {
        display?.release()
        display = null
        reader?.close()
        reader = null
        bitmap = null
    }

    override fun onDestroy() {
        stopping = true
        if (current === this) {
            current = null
            ScreenService.instance?.clearTyping()
        }
        starting = false
        getSystemService(DisplayManager::class.java).unregisterDisplayListener(rotation)
        handler.post {
            release()
            projection?.stop()
            projection = null
        }
        thread.quitSafely()
        last = null
        if (Hub.sharing == "on" || Hub.sharing == "asking") Hub.setSharing(endState)
        Hub.changed()
        super.onDestroy()
    }

    private fun notification(): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.channel_sharing), NotificationManager.IMPORTANCE_LOW))
        val stop = PendingIntent.getService(
            this, 0, Intent(this, CaptureService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE,
        )
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(getString(R.string.notif_sharing))
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, getString(R.string.stop_sharing), stop).build())
            .build()
    }

    companion object {
        private const val TAG = "TetherScreen"
        private const val EXTRA_CODE = "code"
        private const val EXTRA_DATA = "data"
        private const val ACTION_STOP = "stop"
        private const val CHANNEL = "sharing"
        private const val NOTIFICATION = 1
        private const val MAX_SIZE = 1600
        private const val QUALITY = 70
        /** At most about 25 pictures a second. */
        private const val MIN_INTERVAL_MS = 40L

        @Volatile private var current: CaptureService? = null
        @Volatile private var last: ByteArray? = null

        val running: Boolean get() = current != null

        /** A new projection gets a new service instance, even if the same computer reconnects. */
        val inputToken: CaptureService? get() = current?.takeUnless { it.stopping }

        /** "Start" was tapped and sharing is starting: don't ask again meanwhile. */
        @Volatile var starting = false
            private set

        fun start(ctx: Context, code: Int, data: Intent) {
            val i = Intent(ctx, CaptureService::class.java).putExtra(EXTRA_CODE, code).putExtra(EXTRA_DATA, data)
            starting = true
            try {
                ctx.startForegroundService(i)
            } catch (e: Exception) {
                Log.w(TAG, "can't start sharing", e)
                starting = false
                Hub.setSharing("stopped")
            }
        }

        /** [byPerson]: "Stop sharing" on the phone, so the computer offers to share again; otherwise
         *  the computer stopped watching and nothing needs saying. */
        fun stop(byPerson: Boolean = false) {
            current?.let {
                it.stopping = true
                it.endState = if (byPerson) "stopped" else "off"
                it.stopSelf()
            }
        }

        /** A window opened or closed: draw for it straight away, or stop when it was the last. */
        fun watchersChanged() {
            current?.let { it.handler.post { it.followWatchers() } }
        }
    }
}
