// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.WindowManager

/**
 * "Send the code for GitHub to <computer>?" A notification asks; tapping it opens this screen, which
 * Android only shows once the phone is unlocked (the activity doesn't show over the lock screen), so
 * someone holding a locked phone can't say yes. On Android 12+ the notification's own Send button
 * needs the unlock too; "Don't send" never does.
 */
class ConfirmActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        show(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        show(intent)
    }

    private fun show(intent: Intent?) {
        val body = Ui.column(this)
        setContentView(Ui.page(this, body))
        val id = intent?.getIntExtra(EXTRA_ID, 0) ?: 0
        val r = Confirm.get(id)
        if (r == null) {
            body.addView(Ui.title(this, getString(R.string.codes_confirm_gone_title)))
            body.addView(Ui.text(this, getString(R.string.codes_confirm_gone)))
            body.addView(Ui.button(this, getString(android.R.string.ok)) { finish() })
            return
        }
        body.addView(Ui.title(this, getString(R.string.codes_confirm_title, r.desktop)))
        body.addView(Ui.text(this, getString(R.string.codes_confirm_body, Confirm.who(this, r.from), r.account)))
        if (r.from == "agent") body.addView(Ui.text(this, getString(R.string.codes_confirm_agent)))
        body.addView(
            Ui.row(
                this,
                Ui.button(this, getString(R.string.codes_send)) {
                    Confirm.decide(this, id, true)
                    finish()
                },
                Ui.button(this, getString(R.string.codes_dont_send)) {
                    Confirm.decide(this, id, false)
                    finish()
                },
            ),
        )
    }

    /** The notification's buttons. */
    class Answer : BroadcastReceiver() {
        override fun onReceive(ctx: Context, intent: Intent) {
            Confirm.decide(ctx, intent.getIntExtra(EXTRA_ID, 0), intent.action == ACTION_SEND)
        }
    }

    companion object {
        private const val CHANNEL = "code-requests"
        private const val EXTRA_ID = "id"
        private const val ACTION_SEND = "app.tether.screen.SEND_CODE"
        private const val ACTION_DENY = "app.tether.screen.DENY_CODE"

        fun notify(ctx: Context, r: Confirm.Request) {
            val nm = ctx.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, ctx.getString(R.string.codes_channel_requests), NotificationManager.IMPORTANCE_HIGH),
            )
            val open = PendingIntent.getActivity(
                ctx, r.id,
                Intent(ctx, ConfirmActivity::class.java).putExtra(EXTRA_ID, r.id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            fun answer(action: String) = PendingIntent.getBroadcast(
                ctx, r.id,
                Intent(ctx, Answer::class.java).setAction(action).putExtra(EXTRA_ID, r.id),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            val title = ctx.getString(R.string.codes_confirm_title, r.desktop)
            val text = ctx.getString(R.string.codes_confirm_body, Confirm.who(ctx, r.from), r.account)
            // On the lock screen only "A computer asks for a code", not which account.
            val public = Notification.Builder(ctx, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(ctx.getString(R.string.codes_confirm_public))
                .build()
            val b = Notification.Builder(ctx, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(Notification.BigTextStyle().bigText(text))
                .setContentIntent(open)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(public)
                .setAutoCancel(true)
                .setTimeoutAfter(60_000)
            if (Build.VERSION.SDK_INT >= 31) {
                b.addAction(
                    Notification.Action.Builder(null, ctx.getString(R.string.codes_send), answer(ACTION_SEND))
                        .setAuthenticationRequired(true).build(),
                )
            }
            b.addAction(Notification.Action.Builder(null, ctx.getString(R.string.codes_dont_send), answer(ACTION_DENY)).build())
            try {
                nm.notify(r.id, b.build())
            } catch (e: SecurityException) {
                // Notifications are off, so nobody can say yes; the request times out as a no.
            }
        }

        fun cancel(ctx: Context, id: Int) {
            ctx.getSystemService(NotificationManager::class.java).cancel(id)
        }
    }
}
