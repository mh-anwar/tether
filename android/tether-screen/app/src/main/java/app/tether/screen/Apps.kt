// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream

/** The phone's launchable apps, their icons, and starting one. */
object Apps {
    private val PACKAGE = Regex("^[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z0-9_]+)+$")

    fun list(ctx: Context): JSONArray {
        val pm = ctx.packageManager
        val launcher = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val seen = HashSet<String>()
        val out = JSONArray()
        for (ri in pm.queryIntentActivities(launcher, 0)) {
            val pkg = ri.activityInfo.packageName
            if (pkg == ctx.packageName || !seen.add(pkg)) continue
            out.put(JSONObject().put("package", pkg).put("name", ri.loadLabel(pm).toString()))
        }
        return out
    }

    /** The app's icon as a 96 px PNG, base64, or null. */
    fun icon(ctx: Context, pkg: String): String? {
        if (!PACKAGE.matches(pkg)) return null
        return try {
            val d = ctx.packageManager.getApplicationIcon(pkg)
            val bmp = Bitmap.createBitmap(96, 96, Bitmap.Config.ARGB_8888)
            d.setBounds(0, 0, 96, 96)
            d.draw(Canvas(bmp))
            val buf = ByteArrayOutputStream()
            bmp.compress(Bitmap.CompressFormat.PNG, 100, buf)
            bmp.recycle()
            Base64.encodeToString(buf.toByteArray(), Base64.NO_WRAP)
        } catch (e: Exception) {
            null
        }
    }

    /** Starts the app the way its launcher icon does; null on success, else words for the computer. */
    fun launch(ctx: Context, pkg: String): String? {
        if (!PACKAGE.matches(pkg)) return "Not an app name."
        val intent = ctx.packageManager.getLaunchIntentForPackage(pkg)
            ?: return "This app isn't on the phone."
        return try {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
            ctx.startActivity(intent)
            null
        } catch (e: Exception) {
            "The phone couldn't start this app."
        }
    }
}
