// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import android.util.Log

/**
 * Turns Android's Wireless debugging back on. Android switches it off whenever the phone changes or
 * loses its Wi-Fi, and after a restart. This opens nothing by itself: a computer still needs its own
 * adb pairing, and on a network it doesn't know Android asks on the screen first.
 */
object Debugging {
    // Settings.Global.ADB_WIFI_ENABLED, which the SDK hides.
    private const val WIFI = "adb_wifi_enabled"

    /** Null when it is on now; otherwise why not, for the computer. */
    fun turnOn(ctx: Context): String? {
        if (Build.VERSION.SDK_INT < 30) return "This phone's Android has no Wireless debugging."
        if (ctx.checkSelfPermission(Manifest.permission.WRITE_SECURE_SETTINGS) != PackageManager.PERMISSION_GRANTED) {
            return "Tether on the phone may not turn on Wireless debugging yet."
        }
        val r = ctx.contentResolver
        return try {
            // Developer options switched off is a choice, not something Android did.
            if (Settings.Global.getInt(r, Settings.Global.DEVELOPMENT_SETTINGS_ENABLED, 0) != 1) {
                return "Developer options are off on the phone."
            }
            if (Settings.Global.getInt(r, WIFI, 0) != 1) {
                Settings.Global.putInt(r, WIFI, 1)
                Log.i("TetherScreen", "turned Wireless debugging back on")
            }
            null
        } catch (e: Exception) {
            Log.w("TetherScreen", "couldn't turn on Wireless debugging: ${e.javaClass.simpleName}")
            "The phone didn't let Tether turn on Wireless debugging."
        }
    }
}
