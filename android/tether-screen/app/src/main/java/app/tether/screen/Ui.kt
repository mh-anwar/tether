// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import android.graphics.Typeface
import android.util.TypedValue
import android.view.View
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView

/** A few plain views, built in code: the app has a few short screens and no UI library. */
object Ui {
    private const val LARGE_TEXT = 1.3f

    /** The theme's main text colour: a plain TextView gets the dimmer secondary one. */
    private fun ink(ctx: Context): android.content.res.ColorStateList? {
        val a = ctx.obtainStyledAttributes(intArrayOf(android.R.attr.textColorPrimary))
        return try { a.getColorStateList(0) } finally { a.recycle() }
    }

    fun dp(ctx: Context, v: Int) =
        TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), ctx.resources.displayMetrics).toInt()

    fun page(ctx: Context, body: LinearLayout): ScrollView = ScrollView(ctx).apply {
        fitsSystemWindows = true
        addView(body)
    }

    fun column(ctx: Context): LinearLayout = LinearLayout(ctx).apply {
        orientation = LinearLayout.VERTICAL
        val p = dp(ctx, 20)
        setPadding(p, p, p, p)
    }

    fun title(ctx: Context, text: String) = TextView(ctx).apply {
        this.text = text
        ink(ctx)?.let { setTextColor(it) }
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 22f)
        typeface = Typeface.DEFAULT_BOLD
        setPadding(0, 0, 0, dp(ctx, 8))
    }

    fun heading(ctx: Context, text: String) = TextView(ctx).apply {
        this.text = text
        ink(ctx)?.let { setTextColor(it) }
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
        typeface = Typeface.DEFAULT_BOLD
        setPadding(0, dp(ctx, 20), 0, dp(ctx, 4))
    }

    fun text(ctx: Context, text: String) = TextView(ctx).apply {
        this.text = text
        ink(ctx)?.let { setTextColor(it) }
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
        setPadding(0, dp(ctx, 2), 0, dp(ctx, 6))
    }

    fun button(ctx: Context, text: String, onClick: () -> Unit) = Button(ctx).apply {
        this.text = text
        isAllCaps = false
        setOnClickListener { onClick() }
    }

    /** The step's next action: filled in the theme's accent colour. */
    fun primary(ctx: Context, text: String, onClick: () -> Unit) =
        Button(ctx, null, 0, android.R.style.Widget_DeviceDefault_Button_Colored).apply {
            this.text = text
            isAllCaps = false
            setOnClickListener { onClick() }
        }

    /** A way out of a step (Skip, Not now): text only. */
    fun secondary(ctx: Context, text: String, onClick: () -> Unit) =
        Button(ctx, null, 0, android.R.style.Widget_DeviceDefault_Button_Borderless_Colored).apply {
            this.text = text
            isAllCaps = false
            setOnClickListener { onClick() }
        }

    /** "Step 2 of 4" above a step's title. */
    fun label(ctx: Context, text: String) = TextView(ctx).apply {
        this.text = text
        ink(ctx)?.let { setTextColor(it) }
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
        alpha = 0.7f
        setPadding(0, 0, 0, dp(ctx, 4))
    }

    /** Side by side, or one under the other when the person's text size leaves no room for that. */
    fun row(ctx: Context, vararg views: View) = LinearLayout(ctx).apply {
        val large = ctx.resources.configuration.fontScale >= LARGE_TEXT
        orientation = if (large) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
        views.forEach { addView(it) }
    }
}
