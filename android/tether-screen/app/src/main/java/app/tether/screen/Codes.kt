// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.NotificationManager
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.util.Log
import android.view.Window
import android.view.WindowManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * The computer's two-factor requests, over the paired and pinned Tether Screen connection
 * (docs/authenticator.md has the messages and the threat model):
 *
 * - `codes`: the account list (issuer, name, kind; never the secret). With `current`, the current
 *   codes of time-based accounts too, unless that source has to be confirmed on the phone.
 * - `code`: one account's code, the seconds it stays valid and the next code. `from` says who asks
 *   (`window`, `cli` or `agent`), shown when the phone asks. The phone asks when the request has
 *   `confirm` (the computer's "Ask on my phone before an agent gets a code") or when "Confirm on
 *   this phone" is on. Computers from before `confirm` never set it, so agents through them aren't
 *   asked unless that switch is on (owner's decision, 2026-12-12).
 * - `codes-import`: a file or links (base64 `data`, optional `password`) read by [Importer]; a
 *   preview unless `save` is true. Accounts come in this way; none ever go out.
 */
object Codes {
    val TYPES = setOf("codes", "code", "codes-import")
    private const val TAG = "TetherCodes"

    /** At most this many single codes a minute per computer: a real person needs a few. */
    private const val MAX_PER_MINUTE = 30
    private val recent = ConcurrentHashMap<String, ArrayDeque<Long>>()

    fun handle(ctx: Context, desktop: Desktop, msg: JSONObject, reply: (JSONObject) -> Unit) {
        fun fail(text: String, extra: JSONObject = JSONObject()) = reply(extra.put("ok", false).put("error", text))
        // Screen control can keep the same connection open after code access is switched off.
        if (!Vault.enabled(ctx)) return fail(ctx.getString(R.string.codes_disabled))
        val accounts = try {
            Vault.accounts(ctx)
        } catch (e: IllegalStateException) {
            return fail(e.message ?: "The saved codes can't be opened.")
        }
        val from = when (val f = msg.optString("from")) {
            "window", "cli", "agent" -> f
            else -> "agent" // Unknown callers count as agents.
        }
        val mustConfirm = mustConfirm(msg, Vault.confirm(ctx))
        when (msg.optString("type")) {
            "codes" -> {
                val now = System.currentTimeMillis() / 1000
                val withCodes = msg.optBoolean("current") && !mustConfirm
                val arr = JSONArray()
                for (a in accounts) {
                    val o = a.publicJson()
                    if (withCodes && a.kind == "totp") {
                        val (code, left) = a.code(now)
                        o.put("code", code).put("left", left).put("next", a.code(now + a.period).first)
                    }
                    arr.put(o)
                }
                reply(JSONObject().put("ok", true).put("accounts", arr).put("confirm", mustConfirm))
            }
            "code" -> {
                val a = accounts.firstOrNull { it.id == msg.optString("account") }
                    ?: return fail("That account isn't on the phone any more.")
                if (!allowed(desktop.fp)) return fail("Too many code requests in a minute. Try again shortly.")
                val send = {
                    try {
                        reply(answer(ctx, a))
                    } catch (e: IllegalStateException) {
                        fail(e.message ?: "Couldn't make the code.")
                    }
                }
                if (!mustConfirm) send()
                else if (!Confirm.canAsk(ctx)) fail(ctx.getString(R.string.codes_cant_ask))
                else Confirm.ask(ctx, desktop, a, from) { yes ->
                    if (yes && Vault.enabled(ctx)) send() else fail("Not allowed on the phone.", JSONObject().put("denied", true))
                }
            }
            "codes-import" -> {
                // Opening an encrypted export takes a second or two; keep the connection answering.
                Thread({ import(ctx, msg, reply) }, "tether-codes-import").start()
            }
        }
    }

    /** Asks on the phone when the computer asks for it, or for every request with [confirmAll]. */
    fun mustConfirm(msg: JSONObject, confirmAll: Boolean) = msg.optBoolean("confirm") || confirmAll

    private fun allowed(fp: String): Boolean {
        val now = SystemClock.elapsedRealtime()
        val q = recent.getOrPut(fp) { ArrayDeque() }
        synchronized(q) {
            while (q.isNotEmpty() && now - q.first() > 60_000) q.removeFirst()
            if (q.size >= MAX_PER_MINUTE) return false
            q.addLast(now)
        }
        return true
    }

    private fun answer(ctx: Context, a: Account): JSONObject {
        val o = JSONObject().put("ok", true).put("kind", a.kind).put("digits", a.digits)
        if (a.kind == "hotp") {
            val code = Vault.nextHotp(ctx, a.id) ?: throw IllegalStateException("That account isn't on the phone any more.")
            return o.put("code", code)
        }
        val now = System.currentTimeMillis() / 1000
        val (code, left) = a.code(now)
        return o.put("code", code).put("left", left).put("period", a.period).put("next", a.code(now + a.period).first)
    }

    private fun import(ctx: Context, msg: JSONObject, reply: (JSONObject) -> Unit) {
        val out = JSONObject()
        try {
            val data = try {
                Base64.decode(msg.optString("data"), Base64.DEFAULT)
            } catch (e: IllegalArgumentException) {
                throw ImportException("The computer sent a damaged file.")
            }
            val password = msg.optString("password").takeIf { it.isNotEmpty() }
            when (val r = Importer.read(data, password)) {
                is Importer.Result.NeedsPassword -> reply(
                    out.put("ok", false).put("needsPassword", true).put("wrongPassword", r.wrong).put("format", r.format)
                        .put("error", if (r.wrong) "That password doesn't open this ${r.format} export." else "This ${r.format} export is protected with a password."),
                )
                is Importer.Result.Accounts -> {
                    if (!Vault.enabled(ctx)) {
                        reply(out.put("ok", false).put("error", ctx.getString(R.string.codes_disabled)))
                        return
                    }
                    val list = JSONArray()
                    val saved = Vault.identities(ctx)
                    var fresh = 0
                    for (a in r.accounts) {
                        val dup = a.identity() in saved
                        if (!dup) fresh++
                        list.put(JSONObject().put("issuer", a.issuer).put("name", a.name).put("type", a.kind).put("duplicate", dup))
                    }
                    out.put("ok", true).put("format", r.format).put("accounts", list).put("skipped", JSONArray(r.skipped))
                    r.migration?.takeIf { it.batchSize > 1 }?.let { out.put("part", it.batchIndex + 1).put("parts", it.batchSize) }
                    if (msg.optBoolean("save")) out.put("added", Vault.addAll(ctx, r.accounts))
                    reply(out.put("new", fresh))
                }
            }
        } catch (e: ImportException) {
            reply(out.put("ok", false).put("error", e.message))
        } catch (e: Exception) {
            Log.w(TAG, "import failed: ${e.javaClass.simpleName}")
            reply(out.put("ok", false).put("error", "This file couldn't be read. ${Importer.SUPPORTED}"))
        }
    }
}

/** Requests waiting for a yes or no on the phone. */
object Confirm {
    private const val TIMEOUT_MS = 60_000L
    private val next = AtomicInteger(100)
    private val waiting = ConcurrentHashMap<Int, Request>()
    private val main = Handler(Looper.getMainLooper())

    class Request(val id: Int, val desktop: String, val account: String, val from: String, val answer: (Boolean) -> Unit)

    fun ask(ctx: Context, desktop: Desktop, a: Account, from: String, answer: (Boolean) -> Unit) {
        val id = next.incrementAndGet()
        val r = Request(id, desktop.name, a.label(), from, answer)
        waiting[id] = r
        ConfirmActivity.notify(ctx, r)
        main.postDelayed({ decide(ctx, id, false) }, TIMEOUT_MS)
    }

    /** Asking is a notification; with notifications off the request would wait out the minute unseen. */
    fun canAsk(ctx: Context): Boolean {
        val nm = ctx.getSystemService(NotificationManager::class.java)
        return nm.areNotificationsEnabled() &&
            nm.getNotificationChannel(ConfirmActivity.CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE
    }

    fun cancelAll(ctx: Context) {
        waiting.keys.forEach { decide(ctx, it, false) }
    }

    fun get(id: Int): Request? = waiting[id]

    /** The first answer counts: the person's, or the timeout's no. */
    fun decide(ctx: Context, id: Int, yes: Boolean) {
        val r = waiting.remove(id) ?: return
        ConfirmActivity.cancel(ctx, id)
        r.answer(yes)
    }

    fun who(ctx: Context, from: String): String = ctx.getString(
        when (from) {
            "window" -> R.string.codes_from_window
            "cli" -> R.string.codes_from_cli
            else -> R.string.codes_from_agent
        },
    )
}

/** Keeps codes out of screenshots, screen recordings and Recents. Debug builds skip it when the test
 * setup creates `files/allow-screenshots` (with `run-as`), so the screens can be checked by eye. */
object Secure {
    fun apply(ctx: Context, w: Window?) {
        val debug = ctx.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        if (debug && File(ctx.filesDir, "allow-screenshots").exists()) return
        w?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }
}
