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
import android.view.View
import android.widget.LinearLayout

/**
 * What Android makes a person do before the computer can use this phone (docs/companion-app.md,
 * "What Android makes the user do"), one screen per step, then the main screen (HubScreen.kt). Each
 * step is read from the phone itself every time the app comes to the front, so going to Settings and
 * back moves on.
 */
object Setup {
    enum class Step { PAIR, ACCESS, NOTIFICATIONS, BATTERY }

    private const val PREFS = "setup"
    private const val TAG = "TetherScreen"
    const val REQUEST_NOTIFICATIONS = 10
    private const val UNLOCK_TRIED = "restricted-unlock-tried"
    private const val CONTROL_AGREED = "control-agreed"
    private const val ASKED_NOTIFICATIONS = "asked-notifications"

    // ---- what the phone says ----

    /**
     * The person read what the accessibility service is for and agreed. Google Play requires asking
     * in the app, before Android's own switch, and nothing here acts without it.
     */
    fun controlAgreed(ctx: Context): Boolean = prefs(ctx).getBoolean(CONTROL_AGREED, false)

    private fun agreeToControl(ctx: Context) {
        prefs(ctx).edit().putBoolean(CONTROL_AGREED, true).apply()
        ScreenService.agreed()
    }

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

    private fun skip(ctx: Context, step: Step, skip: Boolean = true) =
        prefs(ctx).edit().putBoolean("skip-${step.name}", skip).apply()

    fun done(ctx: Context, step: Step): Boolean = when (step) {
        Step.PAIR -> Store.desktops(ctx).isNotEmpty()
        // Skippable: two-factor codes work without it (docs/authenticator.md).
        Step.ACCESS -> controlOn(ctx) || skipped(ctx, step)
        Step.NOTIFICATIONS -> notificationsAllowed(ctx) || skipped(ctx, step)
        Step.BATTERY -> backgroundAllowed(ctx) || skipped(ctx, step)
    }

    /** The first step still to do, or null when the phone is ready. */
    fun next(ctx: Context): Step? = Step.values().firstOrNull { !done(ctx, it) }

    /** The computer can tap and type here: agreed to, turned on, and running. */
    fun controlOn(ctx: Context): Boolean = accessibilityOn(ctx) && ScreenService.instance != null

    // ---- where the buttons go ----

    /** To Android's switch, or first back to the step that asks. */
    fun turnOnControl(a: Activity, refresh: () -> Unit) {
        if (controlAgreed(a)) return openAccessibility(a)
        skip(a, Step.ACCESS, false)
        refresh()
    }

    /** Accessibility settings, with Tether's row highlighted where the Settings app supports it. */
    private fun openAccessibility(a: Activity) {
        val key = ComponentName(a, ScreenService::class.java).flattenToString()
        val i = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
            .putExtra(":settings:fragment_args_key", key)
            .putExtra(":settings:show_fragment_args", Bundle().apply { putString(":settings:fragment_args_key", key) })
        open(a, i, Intent(Settings.ACTION_SETTINGS))
    }

    private fun openAppInfo(a: Activity) = open(a, appInfo(a), Intent(Settings.ACTION_SETTINGS))

    fun askNotifications(a: Activity) {
        val p = prefs(a)
        // Android shows its question at most twice; after that only the app's settings can turn it on.
        if (Build.VERSION.SDK_INT >= 33 && (!p.getBoolean(ASKED_NOTIFICATIONS, false) ||
                a.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS))
        ) {
            p.edit().putBoolean(ASKED_NOTIFICATIONS, true).apply()
            a.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQUEST_NOTIFICATIONS)
            return
        }
        open(a, Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, a.packageName), appInfo(a))
    }

    /**
     * Where the person lets Tether use Wi-Fi while the phone is idle. Google Play keeps Android's
     * one-tap question for a few kinds of app this isn't, so this opens the setting itself.
     */
    fun askBackground(a: Activity) {
        val list = Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
        if (Build.VERSION.SDK_INT >= 31) open(a, appInfo(a), list) else open(a, list, appInfo(a))
    }

    /** What to choose there. */
    fun backgroundHow(ctx: Context): String =
        ctx.getString(if (Build.VERSION.SDK_INT >= 31) R.string.battery_how else R.string.battery_how_11)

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
            null -> HubScreen.render(a, body, refresh)
            else -> {
                // The main screen draws its own canvas and margins; a step has the plain page.
                (body.parent as? View)?.background = null
                HubScreen.themeBars(a)
                val p = Ui.dp(a, 20)
                body.setPadding(p, p, p, p)
                step(a, body, step, refresh)
            }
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
                if (!controlAgreed(a)) return agreement(a, body, refresh)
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
                body.addView(Ui.text(a, backgroundHow(a)))
                if (samsung()) body.addView(Ui.text(a, a.getString(R.string.battery_step_samsung)))
                body.addView(Ui.primary(a, a.getString(R.string.open_battery)) { askBackground(a) })
                body.addView(Ui.secondary(a, a.getString(R.string.skip)) { skip(a, step); refresh() })
            }
        }
    }

    /** What screen control does and with what, before Android's switch: agreeing takes a tap. */
    private fun agreement(a: Activity, body: LinearLayout, refresh: () -> Unit) {
        body.addView(Ui.title(a, a.getString(R.string.agree_title)))
        for (part in listOf(R.string.agree_what, R.string.agree_reads, R.string.agree_where, R.string.agree_without)) {
            body.addView(Ui.text(a, a.getString(part)))
        }
        body.addView(Ui.primary(a, a.getString(R.string.agree)) { agreeToControl(a); refresh() })
        body.addView(Ui.secondary(a, a.getString(R.string.agree_no)) { skip(a, Step.ACCESS); refresh() })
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
}
