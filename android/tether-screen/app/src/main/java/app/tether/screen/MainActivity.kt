// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.widget.LinearLayout
import android.widget.Toast

/** The three steps: pair, turn on the accessibility service, share. Always shows where things are. */
class MainActivity : Activity() {
    private lateinit var body: LinearLayout

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        body = Ui.column(this)
        setContentView(Ui.page(this, body))
    }

    override fun onResume() {
        super.onResume()
        Hub.onChange = { render() }
        render()
    }

    override fun onPause() {
        Hub.onChange = null
        super.onPause()
    }

    private fun render() {
        body.removeAllViews()
        body.addView(Ui.title(this, getString(R.string.app_name)))
        body.addView(Ui.text(this, getString(R.string.intro)))

        body.addView(Ui.heading(this, getString(R.string.step_pair_title)))
        val desktops = Store.desktops(this)
        if (desktops.isEmpty()) {
            body.addView(Ui.text(this, getString(R.string.step_pair_none)))
        }
        for (d in desktops) {
            body.addView(Ui.text(this, getString(R.string.step_pair_done, d.name)))
            body.addView(Ui.button(this, getString(R.string.remove)) {
                Store.remove(this, d.fp)
                Hub.sessions.filter { it.desktop.fp == d.fp }.forEach { it.close() }
                Toast.makeText(this, getString(R.string.removed, d.name), Toast.LENGTH_SHORT).show()
                render()
            })
        }

        body.addView(Ui.heading(this, getString(R.string.step_access_title)))
        val service = ScreenService.instance
        if (service != null && accessibilityOn()) {
            body.addView(Ui.text(this, service.serverError() ?: getString(R.string.step_access_on)))
        } else {
            val stuck = accessibilityOn()
            body.addView(Ui.text(this, getString(if (stuck) R.string.step_access_stuck else R.string.step_access_off)))
            body.addView(Ui.button(this, getString(R.string.open_accessibility)) {
                startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
            })
            body.addView(Ui.text(this, getString(R.string.step_access_restricted)))
            body.addView(Ui.button(this, getString(R.string.open_app_info)) {
                startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
            })
        }

        body.addView(Ui.heading(this, getString(R.string.step_share_title)))
        if (CaptureService.running) {
            body.addView(Ui.text(this, getString(R.string.step_share_on)))
            body.addView(Ui.button(this, getString(R.string.stop_sharing)) {
                CaptureService.stop()
            })
        } else {
            body.addView(Ui.text(this, getString(R.string.step_share_idle)))
        }
    }

    private fun accessibilityOn(): Boolean {
        val enabled = Settings.Secure.getString(contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES) ?: return false
        val me = ComponentName(this, ScreenService::class.java)
        return enabled.split(':').any { ComponentName.unflattenFromString(it) == me }
    }
}
