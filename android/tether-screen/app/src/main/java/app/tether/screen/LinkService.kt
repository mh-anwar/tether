// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.util.Log

/**
 * Keeps Tether Screen reachable for the computer's code requests without the accessibility service:
 * a foreground service that holds the TLS server open, with a quiet notification (Android requires
 * one; its channel is the lowest importance, so it sits collapsed at the bottom of the shade). It only
 * runs while the accessibility service doesn't: that one holds the same server open with no notification.
 *
 * Why a foreground service: a plain background service is stopped within a minute on Android 8+,
 * and only a visible service may keep a listening socket for hours. Type "connectedDevice": the
 * computer is a paired device on the network (CHANGE_NETWORK_STATE satisfies the type's rule), and
 * unlike "dataSync" it has no daily time limit (Android 15). Samsung's battery manager still stops
 * apps it thinks are unused, so the Codes screen asks for the battery-optimisation exemption.
 */
class LinkService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        try {
            startForeground(NOTIFICATION, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } catch (e: Exception) {
            // Android 12+ refuses a start from the background outside its exemptions.
            Log.w("TetherCodes", "couldn't start the code service: ${e.javaClass.simpleName}")
            stopSelf()
            return
        }
        // The accessibility service may have come up between the request to start and now.
        if (!shouldRun(this)) {
            stopSelf()
            return
        }
        running = true
        Server.acquire("codes", this)
        Hub.changed()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

    override fun onDestroy() {
        if (running) Server.release("codes")
        running = false
        Hub.changed()
        super.onDestroy()
    }

    private fun notification(): Notification {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.codes_channel_ready), NotificationManager.IMPORTANCE_MIN).apply {
                setShowBadge(false)
            },
        )
        val open = PendingIntent.getActivity(this, 0, Intent(this, CodesActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(getString(R.string.codes_ready_title))
            .setContentText(getString(R.string.codes_ready_text))
            .setContentIntent(open)
            .setOngoing(true)
            .setShowWhen(false)
            .build()
    }

    /** Restarts the service after a reboot or an app update, when it should run. */
    class Boot : BroadcastReceiver() {
        override fun onReceive(ctx: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) sync(ctx)
        }
    }

    companion object {
        private const val CHANNEL = "ready"
        private const val NOTIFICATION = 10

        @Volatile var running = false
            private set

        /** On while a computer is paired, codes are switched on and nothing else keeps Tether reachable. */
        fun shouldRun(ctx: Context) =
            ScreenService.instance == null && Vault.enabled(ctx) && Store.desktops(ctx).isNotEmpty()

        fun sync(ctx: Context) {
            val i = Intent(ctx, LinkService::class.java)
            try {
                // Android crashes an app whose service is stopped before it reached the foreground, so one
                // still starting is left to stop itself (onCreate).
                if (shouldRun(ctx)) ctx.startForegroundService(i) else if (running) ctx.stopService(i)
            } catch (e: Exception) {
                Log.w("TetherCodes", "couldn't start the code service: ${e.javaClass.simpleName}")
            }
        }
    }
}
