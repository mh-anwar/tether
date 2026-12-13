// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.Manifest
import android.app.Activity
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import android.widget.LinearLayout
import android.widget.Toast

/**
 * What Android makes a person do before the computer can use this phone (docs/companion-app.md,
 * "What Android makes the user do"), one screen per step, then an overview. Each step is read from
 * the phone itself every time the app comes to the front, so going to Settings and back moves on.
 */
object Setup {
    enum class Step { PAIR, ACCESS, NOTIFICATIONS, BATTERY }

    private const val PREFS = "setup"
    private const val TAG = "TetherScreen"
    const val REQUEST_NOTIFICATIONS = 10
    private const val UNLOCK_TRIED = "restricted-unlock-tried"

    // ---- what the phone says ----

    fun accessibilityOn(ctx: Context): Boolean {
        val enabled = Settings.Secure.getString(ctx.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES) ?: return false
        val me = ComponentName(ctx, ScreenService::class.java)
        return enabled.split(':').any { ComponentName.unflattenFromString(it) == me }
    }

    /**
     * Android 13+ greys out the accessibility switch of an app installed from a file (a browser
     * download or a file manager: "Restricted setting") until App info > Allow restricted settings.
     * Android keeps that in an app op an app may not read about itself (SecurityException without
     * GET_APP_OPS_STATS), so this goes by how the app was installed, which is what Android itself
     * decides by: a package source of "local file" or "downloaded file". Once the person has gone to
     * App info from that screen, the accessibility step shows instead, with the same advice below it.
     */
    fun restricted(ctx: Context): Boolean {
        if (Build.VERSION.SDK_INT < 33 || accessibilityOn(ctx) || prefs(ctx).getBoolean(UNLOCK_TRIED, false)) return false
        val source = try {
            ctx.packageManager.getInstallSourceInfo(ctx.packageName).packageSource
        } catch (e: Exception) {
            Log.d(TAG, "no install source: $e")
            PackageInstaller.PACKAGE_SOURCE_UNSPECIFIED
        }
        return source == PackageInstaller.PACKAGE_SOURCE_LOCAL_FILE || source == PackageInstaller.PACKAGE_SOURCE_DOWNLOADED_FILE
    }

    fun notificationsAllowed(ctx: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 33 &&
            ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return false
        return ctx.getSystemService(NotificationManager::class.java).areNotificationsEnabled()
    }

    fun backgroundAllowed(ctx: Context): Boolean =
        ctx.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(ctx.packageName)

    fun samsung(): Boolean = Build.MANUFACTURER.equals("samsung", ignoreCase = true)

    /** The button in Android's screen-sharing question. */
    fun startWord(ctx: Context): String = ctx.getString(
        when {
            Build.VERSION.SDK_INT >= 35 -> R.string.start_word_15
            Build.VERSION.SDK_INT == 34 -> R.string.start_word_14
            else -> R.string.start_word_13
        },
    )

    private fun prefs(ctx: Context) = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun skipped(ctx: Context, step: Step) = prefs(ctx).getBoolean("skip-${step.name}", false)

    private fun skip(ctx: Context, step: Step) = prefs(ctx).edit().putBoolean("skip-${step.name}", true).apply()

    fun done(ctx: Context, step: Step): Boolean = when (step) {
        Step.PAIR -> Store.desktops(ctx).isNotEmpty()
        // Skippable: two-factor codes work without it (docs/authenticator.md).
        Step.ACCESS -> (accessibilityOn(ctx) && ScreenService.instance != null) || skipped(ctx, step)
        Step.NOTIFICATIONS -> notificationsAllowed(ctx) || skipped(ctx, step)
        Step.BATTERY -> backgroundAllowed(ctx) || skipped(ctx, step)
    }

    /** The first step still to do, or null when the phone is ready. */
    fun next(ctx: Context): Step? = Step.values().firstOrNull { !done(ctx, it) }

    // ---- where the buttons go ----

    /** Accessibility settings, with Tether's row highlighted where the Settings app supports it. */
    fun openAccessibility(a: Activity) {
        val key = ComponentName(a, ScreenService::class.java).flattenToString()
        val i = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
            .putExtra(":settings:fragment_args_key", key)
            .putExtra(":settings:show_fragment_args", Bundle().apply { putString(":settings:fragment_args_key", key) })
        open(a, i, Intent(Settings.ACTION_SETTINGS))
    }

    fun openAppInfo(a: Activity) =
        open(a, Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", a.packageName, null)), Intent(Settings.ACTION_SETTINGS))

    private fun askNotifications(a: Activity) {
        val p = prefs(a)
        // Android shows its question at most twice; after that only the app's settings can turn it on.
        if (Build.VERSION.SDK_INT >= 33 && (!p.getBoolean("asked-notifications", false) ||
                a.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))
        ) {
            p.edit().putBoolean("asked-notifications", true).apply()
            a.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATIONS)
            return
        }
        open(a, Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, a.packageName), appInfo(a))
    }

    @Suppress("BatteryLife") // An app the computer reaches over Wi-Fi is the case this exists for.
    private fun askBackground(a: Activity) {
        val i = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.fromParts("package", a.packageName, null))
        open(a, i, Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
    }

    private fun appInfo(a: Activity) = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", a.packageName, null))

    /** Some phones leave out a settings screen; the fallback is one every phone has. */
    private fun open(a: Activity, intent: Intent, fallback: Intent) {
        try {
            a.startActivity(intent)
        } catch (e: Exception) {
            Log.d(TAG, "no ${intent.action}: $e")
            try { a.startActivity(fallback) } catch (_: Exception) {}
        }
    }

    // ---- the screens ----

    fun render(a: Activity, body: LinearLayout, refresh: () -> Unit) {
        body.removeAllViews()
        when (val step = next(a)) {
            null -> ready(a, body, refresh)
            else -> step(a, body, step, refresh)
        }
    }

    private fun step(a: Activity, body: LinearLayout, step: Step, refresh: () -> Unit) {
        body.addView(Ui.label(a, a.getString(R.string.step_of, step.ordinal + 1, Step.values().size)))
        stepBody(a, body, step, refresh)
        // Codes don't wait for setup: they work on this phone alone, and with a paired computer.
        body.addView(Ui.heading(a, a.getString(R.string.codes_title)))
        body.addView(Ui.text(a, a.getString(R.string.codes_step_hint)))
        body.addView(Ui.secondary(a, a.getString(R.string.codes_open)) { openCodes(a) })
    }

    private fun stepBody(a: Activity, body: LinearLayout, step: Step, refresh: () -> Unit) {
        when (step) {
            Step.PAIR -> {
                body.addView(Ui.title(a, a.getString(R.string.pair_step_title)))
                body.addView(Ui.text(a, a.getString(R.string.intro)))
                body.addView(Ui.text(a, a.getString(R.string.pair_step_body)))
                body.addView(Ui.text(a, a.getString(R.string.pair_step_waiting)))
            }
            Step.ACCESS -> {
                access(a, body)
                body.addView(Ui.text(a, a.getString(R.string.codes_access_skip)))
                body.addView(Ui.secondary(a, a.getString(R.string.skip)) { skip(a, step); refresh() })
            }
            Step.NOTIFICATIONS -> {
                body.addView(Ui.title(a, a.getString(R.string.notif_step_title)))
                body.addView(Ui.text(a, a.getString(R.string.notif_step_body)))
                body.addView(Ui.primary(a, a.getString(R.string.allow_notifications)) { askNotifications(a) })
                body.addView(Ui.secondary(a, a.getString(R.string.skip)) { skip(a, step); refresh() })
            }
            Step.BATTERY -> {
                body.addView(Ui.title(a, a.getString(R.string.battery_step_title)))
                body.addView(Ui.text(a, a.getString(R.string.battery_step_body)))
                if (samsung()) body.addView(Ui.text(a, a.getString(R.string.battery_step_samsung)))
                body.addView(Ui.primary(a, a.getString(R.string.allow_background)) { askBackground(a) })
                body.addView(Ui.secondary(a, a.getString(R.string.skip)) { skip(a, step); refresh() })
            }
        }
    }

    private fun access(a: Activity, body: LinearLayout) {
        if (restricted(a)) {
            body.addView(Ui.title(a, a.getString(R.string.restricted_title)))
            body.addView(Ui.text(a, a.getString(R.string.restricted_body)))
            body.addView(Ui.text(a, a.getString(if (samsung()) R.string.restricted_how_samsung else R.string.restricted_how)))
            body.addView(Ui.primary(a, a.getString(R.string.open_app_info)) {
                prefs(a).edit().putBoolean(UNLOCK_TRIED, true).apply()
                openAppInfo(a)
            })
            body.addView(Ui.text(a, a.getString(R.string.restricted_missing)))
            body.addView(Ui.secondary(a, a.getString(R.string.open_accessibility)) { openAccessibility(a) })
            return
        }
        body.addView(Ui.title(a, a.getString(R.string.access_step_title)))
        if (accessibilityOn(a)) {
            // On in Settings but not running: Android cut it off (seen after updating the app).
            body.addView(Ui.text(a, a.getString(R.string.access_step_stuck)))
        } else {
            body.addView(Ui.text(a, a.getString(R.string.access_step_body)))
            val list = a.getString(if (samsung()) R.string.access_list_samsung else R.string.access_list_other)
            body.addView(Ui.text(a, a.getString(R.string.access_step_where, list)))
        }
        body.addView(Ui.primary(a, a.getString(R.string.open_accessibility)) { openAccessibility(a) })
        if (Build.VERSION.SDK_INT >= 33) {
            body.addView(Ui.text(a, a.getString(R.string.access_step_greyed)))
            body.addView(Ui.secondary(a, a.getString(R.string.open_app_info)) { openAppInfo(a) })
        }
    }

    fun openCodes(a: Activity) = a.startActivity(Intent(a, CodesActivity::class.java))

    private fun ready(a: Activity, body: LinearLayout, refresh: () -> Unit) {
        val start = startWord(a)
        val sharing = accessibilityOn(a) && ScreenService.instance != null
        body.addView(Ui.title(a, a.getString(R.string.ready_title)))
        body.addView(Ui.text(a, if (sharing) a.getString(R.string.ready_body, start) else a.getString(R.string.codes_ready_body)))
        Server.error?.let { body.addView(Ui.text(a, it)) }

        codes(a, body)

        body.addView(Ui.heading(a, a.getString(R.string.share_title)))
        if (!sharing) {
            // The accessibility step was skipped, or Android turned the service off since.
            body.addView(Ui.text(a, a.getString(R.string.codes_share_off)))
            body.addView(Ui.secondary(a, a.getString(R.string.open_accessibility)) { openAccessibility(a) })
        } else {
            share(a, body, start)
        }
        pairedAndSettings(a, body, refresh)
    }

    private fun codes(a: Activity, body: LinearLayout) {
        body.addView(Ui.heading(a, a.getString(R.string.codes_title)))
        val count = try {
            Vault.accounts(a).size
        } catch (e: Exception) {
            Log.d(TAG, "vault: $e")
            -1
        }
        body.addView(Ui.text(a, when {
            count < 0 -> a.getString(R.string.codes_vault_broken)
            count == 0 -> a.getString(R.string.codes_main_intro)
            else -> a.resources.getQuantityString(R.plurals.codes_count, count, count)
        }))
        body.addView(Ui.text(a, a.getString(if (Vault.enabled(a)) R.string.codes_computer_on else R.string.codes_computer_off)))
        body.addView(Ui.secondary(a, a.getString(R.string.codes_open)) { openCodes(a) })
    }

    private fun share(a: Activity, body: LinearLayout, start: String) {
        val connected = Hub.connectedNames()
        val who = connected.firstOrNull()
        body.addView(Ui.text(a, when {
            CaptureService.running -> if (who != null) a.getString(R.string.share_on, who) else a.getString(R.string.share_on_unknown)
            Hub.sharing == "asking" -> a.getString(R.string.share_asking, start)
            Hub.sharing == "denied" -> a.getString(R.string.share_denied, start)
            Hub.sharing == "stopped" -> a.getString(R.string.share_stopped)
            else -> a.getString(R.string.share_idle)
        }))
        if (CaptureService.running) {
            body.addView(Ui.primary(a, a.getString(R.string.stop_sharing)) { CaptureService.stop(byPerson = true) })
        } else if (who != null) {
            body.addView(Ui.text(a, a.getString(R.string.connected_to, connected.joinToString(", "))))
        }
    }

    private fun pairedAndSettings(a: Activity, body: LinearLayout, refresh: () -> Unit) {
        body.addView(Ui.heading(a, a.getString(R.string.pair_step_title)))
        for (d in Store.desktops(a)) {
            body.addView(Ui.row(a,
                Ui.text(a, a.getString(R.string.row_paired, d.name)).apply {
                    layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                },
                Ui.secondary(a, a.getString(R.string.remove)) {
                    Store.remove(a, d.fp)
                    Hub.sessions.filter { it.desktop.fp == d.fp }.forEach { it.close() }
                    Toast.makeText(a, a.getString(R.string.removed, d.name), Toast.LENGTH_SHORT).show()
                    refresh()
                },
            ))
        }
        body.addView(Ui.text(a, a.getString(R.string.pair_another)))

        body.addView(Ui.heading(a, a.getString(R.string.phone_settings_title)))
        if (accessibilityOn(a)) body.addView(Ui.text(a, a.getString(R.string.row_access_on)))
        if (!notificationsAllowed(a)) {
            body.addView(Ui.text(a, a.getString(R.string.row_notifications_off)))
            body.addView(Ui.secondary(a, a.getString(R.string.allow_notifications)) { askNotifications(a) })
        }
        if (backgroundAllowed(a)) {
            body.addView(Ui.text(a, a.getString(R.string.row_background_ok)))
        } else {
            body.addView(Ui.text(a, a.getString(R.string.row_background_limited)))
            body.addView(Ui.secondary(a, a.getString(R.string.allow_background)) { askBackground(a) })
        }
        if (samsung()) body.addView(Ui.text(a, a.getString(R.string.battery_step_samsung)))
    }
}
