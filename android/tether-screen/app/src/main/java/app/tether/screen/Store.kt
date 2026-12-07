// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import org.json.JSONArray

/** The paired computers, in the app's private preferences. */
object Store {
    private const val PREFS = "tether-screen"
    private const val KEY = "desktops"

    fun desktops(ctx: Context): List<Desktop> {
        val raw = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY, "[]") ?: "[]"
        return try {
            val a = JSONArray(raw)
            (0 until a.length()).mapNotNull { runCatching { Desktop.fromJson(a.getJSONObject(it)) }.getOrNull() }
        } catch (e: Exception) {
            emptyList()
        }
    }

    private fun save(ctx: Context, list: List<Desktop>) {
        val a = JSONArray()
        list.forEach { a.put(it.toJson()) }
        ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY, a.toString()).apply()
    }

    /** A new link from the same computer replaces its old entry (new secret). */
    fun add(ctx: Context, d: Desktop) = save(ctx, desktops(ctx).filter { it.id != d.id && it.fp != d.fp } + d)

    fun remove(ctx: Context, fp: String) = save(ctx, desktops(ctx).filter { it.fp != fp })

    fun byFingerprint(ctx: Context, fp: String): Desktop? = desktops(ctx).firstOrNull { it.fp == fp }
}
