// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Bundle
import android.util.Log

/**
 * Invisible: shows Android's screen-sharing dialog and passes the answer on. Android asks every
 * time sharing starts; nothing can skip it for an app without system rights.
 */
class ConsentActivity : Activity() {
    private var answered = false
    private var dialog: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        dialog = intent.getStringExtra(DIALOG)
        // A notification or restored task may outlive the original request.
        if (!Hub.isCurrentDialog(dialog)) {
            finish()
            return
        }
        // Turning the phone recreates this while Android's dialog stays up: don't ask twice.
        if (savedInstanceState != null) return
        val mpm = getSystemService(MediaProjectionManager::class.java)
        val intent = if (Build.VERSION.SDK_INT >= 34) {
            // The whole screen only: apps opened from the computer must show, not a single app.
            mpm.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
        } else {
            mpm.createScreenCaptureIntent()
        }
        @Suppress("DEPRECATION")
        startActivityForResult(intent, REQUEST)
    }

    @Deprecated("Activity result API without AndroidX")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        answered = true
        if (!Hub.isCurrentDialog(dialog)) {
            finish()
            return
        }
        getSystemService(NotificationManager::class.java).cancel(NOTIFICATION)
        if (requestCode == REQUEST && resultCode == RESULT_OK && data != null) {
            CaptureService.start(this, resultCode, data)
        } else {
            Hub.declined(dialog)
        }
        finish()
    }

    override fun onDestroy() {
        // A replacement request has its own ID, so closing an old task cannot decline it.
        if (!answered && !isChangingConfigurations) Hub.declined(dialog)
        super.onDestroy()
    }

    companion object {
        private const val REQUEST = 1
        private const val NOTIFICATION = 2
        private const val CHANNEL = "requests"
        private const val DIALOG = "dialog"
        /** How long the notification waits for a tap. */
        const val NOTIFICATION_MS = 120_000L

        /**
         * Opens the dialog. The accessibility service lets us start it from the background; the
         * notification is the fallback for phones that still block that.
         */
        fun ask(ctx: Context, dialog: String) {
            val intent = Intent(ctx, ConsentActivity::class.java)
                .putExtra(DIALOG, dialog)
                // A fresh dialog each time, replacing any older one still in its task.
                .addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK or
                        Intent.FLAG_ACTIVITY_NO_ANIMATION,
                )
            try {
                (ScreenService.instance ?: ctx).startActivity(intent)
            } catch (e: Exception) {
                Log.w("TetherScreen", "couldn't open the sharing dialog: $e")
            }
            val nm = ctx.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, ctx.getString(R.string.channel_requests), NotificationManager.IMPORTANCE_HIGH),
            )
            val pi = PendingIntent.getActivity(ctx, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            val n = android.app.Notification.Builder(ctx, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(ctx.getString(R.string.notif_request_title))
                .setContentText(ctx.getString(R.string.notif_request_text))
                .setContentIntent(pi)
                .setAutoCancel(true)
                .setTimeoutAfter(NOTIFICATION_MS)
                .build()
            try {
                nm.notify(NOTIFICATION, n)
            } catch (e: SecurityException) {
                // Notifications not allowed: the dialog above is all there is.
            }
        }
    }
}
