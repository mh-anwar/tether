// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast

/**
 * Opened by the pairing link Tether sends through KDE Connect. Any app on this phone could open such
 * a link, so nothing is trusted until the person here taps Allow.
 */
class PairActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        show(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent) // so turning the phone keeps showing this computer, not the first one
        show(intent)
    }

    private fun show(intent: Intent?) {
        val body = Ui.column(this)
        setContentView(Ui.page(this, body))
        val desktop = intent?.data?.let { Desktop.fromLink(it) }
        if (desktop == null) {
            body.addView(Ui.title(this, getString(R.string.app_name)))
            body.addView(Ui.text(this, getString(R.string.pair_bad_link)))
            body.addView(Ui.button(this, getString(android.R.string.ok)) { finish() })
            return
        }
        body.addView(Ui.title(this, getString(R.string.pair_title, desktop.name)))
        body.addView(Ui.text(this, getString(R.string.pair_body, desktop.name)))
        val allow = Ui.primary(this, getString(R.string.pair_allow)) {
            Store.add(this, desktop)
            LinkService.sync(this)
            Toast.makeText(this, getString(R.string.pair_done, desktop.name), Toast.LENGTH_SHORT).show()
            // On to the next setup step (usually Accessibility).
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
            finish()
        }
        // An app drawing over this screen must not be able to steer a tap onto Allow.
        allow.filterTouchesWhenObscured = true
        // Nor may a second link swap the computer under a finger already on its way down.
        allow.isEnabled = false
        allow.postDelayed({ allow.isEnabled = true }, SETTLE_MS)
        body.addView(Ui.row(this, allow, Ui.secondary(this, getString(R.string.pair_cancel)) { finish() }))
    }

    private companion object {
        const val SETTLE_MS = 700L
    }
}
