// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast

/**
 * The main screen, once setup is done: whether a computer is connected, screen sharing, two-factor
 * codes, paired computers and the phone settings Tether needs. Cards on a canvas, in the desktop
 * app's colours (ui/style.css). Rebuilt on every change, like the setup steps.
 */
object HubScreen {
    private const val TAG = "TetherScreen"

    private enum class Tone { ACCENT, OK, WARN }

    fun render(a: Activity, body: LinearLayout, refresh: () -> Unit) {
        val canvas = a.getColor(R.color.hub_canvas)
        (body.parent as? View)?.setBackgroundColor(canvas)
        bars(a, canvas, canvas)
        body.setPadding(dp(a, 14), dp(a, 10), dp(a, 14), dp(a, 24))

        header(a, body)
        Server.error?.let { err ->
            body.addView(card(a).apply { addView(row(a, R.drawable.ic_warning, Tone.WARN, a.getString(R.string.hub_problem), err)) })
        }
        sharing(a, body)
        codesAndComputers(a, body, refresh)
        phone(a, body)
    }

    // ---- the parts ----

    private fun header(a: Activity, body: LinearLayout) {
        val names = Hub.connectedNames()
        val logo = FrameLayout(a).apply {
            background = rounded(a, R.color.hub_logo, 10)
            addView(ImageView(a).apply {
                setImageResource(R.drawable.ic_logo)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, FrameLayout.LayoutParams(dp(a, 22), dp(a, 22), Gravity.CENTER))
        }
        val dot = View(a).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(a.getColor(if (names.isEmpty()) R.color.hub_muted else R.color.hub_ok))
            }
        }
        val status = text(a, if (names.isEmpty()) a.getString(R.string.hub_not_connected) else a.getString(R.string.hub_connected, names.joinToString(", ")), 13f, R.color.hub_text_2)
        val statusRow = LinearLayout(a).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(dot, LinearLayout.LayoutParams(dp(a, 8), dp(a, 8)).apply { marginEnd = dp(a, 6) })
            addView(status, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        }
        val words = LinearLayout(a).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(a, a.getString(R.string.app_name), 22f, R.color.hub_text, medium = true).apply { isAccessibilityHeading = true })
            addView(statusRow)
        }
        body.addView(LinearLayout(a).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(a, 6), 0, dp(a, 6), dp(a, 14))
            addView(logo, LinearLayout.LayoutParams(dp(a, 40), dp(a, 40)).apply { marginEnd = dp(a, 12) })
            addView(words, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        })
    }

    private fun sharing(a: Activity, body: LinearLayout) {
        val start = Setup.startWord(a)
        val ready = Setup.accessibilityOn(a) && ScreenService.instance != null
        val who = Hub.connectedNames().firstOrNull()
        val c = card(a)
        c.addView(cardTitle(a, a.getString(R.string.share_title)))
        if (!ready) {
            // The accessibility step was skipped, or Android turned the service off since.
            c.addView(row(a, R.drawable.ic_warning, Tone.WARN, a.getString(R.string.share_state_off), a.getString(R.string.share_off)))
            c.addView(button(a, a.getString(R.string.open_accessibility), filled = false) { Setup.openAccessibility(a) })
        } else {
            val (title, detail) = when {
                CaptureService.running -> R.string.share_state_on to
                    (if (who != null) a.getString(R.string.share_on, who) else a.getString(R.string.share_on_unknown))
                Hub.sharing == "asking" -> R.string.share_state_asking to a.getString(R.string.share_asking, start)
                Hub.sharing == "denied" -> R.string.share_state_denied to a.getString(R.string.share_denied, start)
                Hub.sharing == "stopped" -> R.string.share_state_stopped to a.getString(R.string.share_stopped)
                else -> R.string.share_state_idle to a.getString(R.string.share_idle, start)
            }
            c.addView(row(a, R.drawable.ic_monitor, Tone.ACCENT, a.getString(title), detail))
            if (CaptureService.running) {
                c.addView(button(a, a.getString(R.string.stop_sharing), filled = true) { CaptureService.stop(byPerson = true) })
            }
        }
        body.addView(c)
    }

    private fun codesAndComputers(a: Activity, body: LinearLayout, refresh: () -> Unit) {
        val c = card(a, listCard = true)
        val count = try {
            Vault.accounts(a).size
        } catch (e: Exception) {
            Log.d(TAG, "vault: $e")
            -1
        }
        val codesDetail = buildList {
            add(when {
                count < 0 -> a.getString(R.string.codes_vault_broken)
                count == 0 -> a.getString(R.string.codes_main_intro)
                else -> a.resources.getQuantityString(R.plurals.codes_count, count, count)
            })
            if (!Vault.enabled(a)) add(a.getString(R.string.codes_computer_off))
        }.joinToString("\n")
        c.addView(row(a, R.drawable.ic_key, if (count < 0) Tone.WARN else Tone.ACCENT, a.getString(R.string.codes_title), codesDetail,
            trailing = chevron(a), onClick = { Setup.openCodes(a) }))

        val connected = Hub.connectedNames()
        for (d in Store.desktops(a)) {
            c.addView(divider(a))
            val remove = button(a, a.getString(R.string.remove), filled = false, link = true) {
                Store.remove(a, d.fp)
                Hub.sessions.filter { it.desktop.fp == d.fp }.forEach { it.close() }
                Toast.makeText(a, a.getString(R.string.removed, d.name), Toast.LENGTH_SHORT).show()
                refresh()
            }.apply { contentDescription = a.getString(R.string.remove_named, d.name) }
            val state = a.getString(if (d.name in connected) R.string.computer_connected else R.string.computer_not_connected)
            c.addView(row(a, R.drawable.ic_monitor, Tone.ACCENT, d.name, state, trailing = remove))
        }
        c.addView(divider(a))
        c.addView(text(a, a.getString(R.string.pair_another), 13f, R.color.hub_text_2).apply {
            setPadding(0, dp(a, 10), 0, dp(a, 12))
        })
        body.addView(c)
    }

    private fun phone(a: Activity, body: LinearLayout) {
        val c = card(a)
        c.addView(cardTitle(a, a.getString(R.string.phone_settings_title)))

        val accessOn = Setup.accessibilityOn(a)
        val running = accessOn && ScreenService.instance != null
        setting(a, c, R.string.setting_access, running,
            when {
                running -> R.string.setting_access_on
                accessOn -> R.string.setting_access_stuck // Android cut it off (seen after updating the app)
                else -> R.string.setting_access_off
            },
        ) { Setup.openAccessibility(a) }

        c.addView(divider(a))
        val background = Setup.backgroundAllowed(a)
        setting(a, c, R.string.setting_background, background,
            if (background) R.string.setting_background_on else R.string.setting_background_off,
        ) { Setup.askBackground(a) }

        c.addView(divider(a))
        val notifications = Setup.notificationsAllowed(a)
        setting(a, c, R.string.setting_notifications, notifications,
            if (notifications) R.string.setting_notifications_on else R.string.setting_notifications_off,
        ) { Setup.askNotifications(a) }

        if (Setup.samsung()) {
            // Advice only: Samsung doesn't let an app read these lists, so there is nothing to check.
            c.addView(divider(a))
            c.addView(row(a, R.drawable.ic_info, Tone.ACCENT, a.getString(R.string.setting_samsung), a.getString(R.string.battery_step_samsung)))
        }
        body.addView(c)
    }

    /** One setting: a check when it's fine; a warning sign, the words and a tap to fix it when not. */
    private fun setting(a: Activity, c: LinearLayout, name: Int, ok: Boolean, state: Int, fix: () -> Unit) {
        c.addView(if (ok) {
            row(a, R.drawable.ic_check, Tone.OK, a.getString(name), a.getString(state))
        } else {
            row(a, R.drawable.ic_warning, Tone.WARN, a.getString(name), a.getString(state),
                trailing = text(a, a.getString(R.string.fix), 14f, R.color.hub_accent, medium = true), onClick = fix)
        })
    }

    /** The system bars in the canvas colour, so the screen runs edge to edge in one colour. */
    @Suppress("DEPRECATION") // Ignored on Android 15+, where the app draws behind the bars anyway.
    fun bars(a: Activity, status: Int, navigation: Int) {
        a.window.statusBarColor = status
        a.window.navigationBarColor = navigation
    }

    /** The theme's own bar colours, for the setup steps. */
    @Suppress("DEPRECATION")
    fun themeBars(a: Activity) = bars(a, themeColor(a, android.R.attr.statusBarColor), themeColor(a, android.R.attr.navigationBarColor))

    private fun themeColor(ctx: Context, attr: Int): Int {
        val t = ctx.obtainStyledAttributes(intArrayOf(attr))
        return try { t.getColor(0, 0) } finally { t.recycle() }
    }

    // ---- building blocks ----

    private fun dp(ctx: Context, v: Int) = Ui.dp(ctx, v)

    private fun rounded(ctx: Context, fill: Int, radius: Int, stroke: Int? = null) = GradientDrawable().apply {
        cornerRadius = dp(ctx, radius).toFloat()
        setColor(ctx.getColor(fill))
        stroke?.let { setStroke(dp(ctx, 1), ctx.getColor(it)) }
    }

    /** Pressed and focused states on top of [content], clipped to [mask]. */
    private fun ripple(ctx: Context, content: Drawable?, mask: Drawable?): RippleDrawable {
        val a = ctx.obtainStyledAttributes(intArrayOf(android.R.attr.colorControlHighlight))
        val tint = try { a.getColorStateList(0) } finally { a.recycle() }
        return RippleDrawable(tint ?: ColorStateList.valueOf(0x22000000), content, mask)
    }

    private fun card(ctx: Context, listCard: Boolean = false) = LinearLayout(ctx).apply {
        orientation = LinearLayout.VERTICAL
        background = rounded(ctx, R.color.hub_card, 14, stroke = R.color.hub_border)
        clipToOutline = true
        val v = dp(ctx, if (listCard) 4 else 14)
        setPadding(dp(ctx, 16), v, dp(ctx, 16), if (listCard) 0 else dp(ctx, 8))
        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
            bottomMargin = dp(ctx, 12)
        }
    }

    private fun cardTitle(ctx: Context, s: String) = text(ctx, s, 13f, R.color.hub_text_2, medium = true).apply {
        isAccessibilityHeading = true
        setPadding(0, 0, 0, dp(ctx, 4))
    }

    private fun text(ctx: Context, s: String, sp: Float, color: Int, medium: Boolean = false) = TextView(ctx).apply {
        text = s
        setTextSize(TypedValue.COMPLEX_UNIT_SP, sp)
        setTextColor(ctx.getColor(color))
        if (medium) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

    private fun divider(ctx: Context) = View(ctx).apply {
        setBackgroundColor(ctx.getColor(R.color.hub_divider))
        layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(ctx, 1))
    }

    private fun chevron(ctx: Context) = ImageView(ctx).apply {
        setImageResource(R.drawable.ic_chevron)
        imageTintList = ColorStateList.valueOf(ctx.getColor(R.color.hub_muted))
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    /**
     * Icon tile, a title and a line under it, and an optional action at the end. A tappable row is
     * one button to TalkBack, read as its title and line.
     */
    private fun row(
        ctx: Context, icon: Int, tone: Tone, title: String, detail: String,
        trailing: View? = null, onClick: (() -> Unit)? = null,
    ): LinearLayout {
        val (soft, ink) = when (tone) {
            Tone.ACCENT -> R.color.hub_accent_soft to R.color.hub_accent
            Tone.OK -> R.color.hub_ok_soft to R.color.hub_ok
            Tone.WARN -> R.color.hub_warn_soft to R.color.hub_warn
        }
        val tile = FrameLayout(ctx).apply {
            background = rounded(ctx, soft, 9)
            addView(ImageView(ctx).apply {
                setImageResource(icon)
                imageTintList = ColorStateList.valueOf(ctx.getColor(ink))
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, FrameLayout.LayoutParams(dp(ctx, 20), dp(ctx, 20), Gravity.CENTER))
        }
        val words = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(ctx, title, 15f, R.color.hub_text, medium = true))
            addView(text(ctx, detail, 13f, R.color.hub_text_2).apply { setLineSpacing(0f, 1.15f) })
        }
        return LinearLayout(ctx).apply {
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(ctx, 56)
            setPadding(0, dp(ctx, 8), 0, dp(ctx, 8))
            addView(tile, LinearLayout.LayoutParams(dp(ctx, 36), dp(ctx, 36)).apply { marginEnd = dp(ctx, 12) })
            addView(words, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
            trailing?.let { addView(it, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply { marginStart = dp(ctx, 8) }) }
            if (onClick != null) {
                isFocusable = true
                isClickable = true
                background = ripple(ctx, null, android.graphics.drawable.ColorDrawable(0xFFFFFFFF.toInt()))
                setOnClickListener { onClick() }
            }
        }
    }

    /** Filled for the card's one action, soft for a fix, or a plain accent link (Remove). */
    private fun button(ctx: Context, label: String, filled: Boolean, link: Boolean = false, onClick: () -> Unit) =
        Button(ctx, null, 0, 0).apply {
            text = label
            isAllCaps = false
            setTextSize(TypedValue.COMPLEX_UNIT_SP, if (link) 14f else 15f)
            typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
            minHeight = dp(ctx, 48)
            minimumHeight = dp(ctx, 48)
            minWidth = dp(ctx, 48)
            minimumWidth = dp(ctx, 48)
            gravity = Gravity.CENTER
            stateListAnimator = null
            val shape = when {
                link -> null
                filled -> rounded(ctx, R.color.hub_accent, 10)
                else -> rounded(ctx, R.color.hub_accent_soft, 10)
            }
            setTextColor(ctx.getColor(when { link -> R.color.hub_accent; filled -> R.color.hub_accent_text; else -> R.color.hub_accent_ink }))
            val pad = dp(ctx, if (link) 8 else 16)
            setPadding(pad, 0, pad, 0)
            background = ripple(ctx, shape, shape ?: rounded(ctx, R.color.hub_accent_soft, 10))
            if (!link) {
                layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
                    topMargin = dp(ctx, 4)
                    bottomMargin = dp(ctx, 8)
                }
            }
            setOnClickListener { onClick() }
        }
}
