// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast

/**
 * Opened by the pairing link Tether sends through KDE Connect. Any app or web page could open such
 * a link, so nothing is trusted until the person here taps Allow.
 */
class PairActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        show(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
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
        body.addView(Ui.row(this,
            Ui.button(this, getString(R.string.pair_allow)) {
                Store.add(this, desktop)
                Toast.makeText(this, getString(R.string.pair_done, desktop.name), Toast.LENGTH_SHORT).show()
                startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
                finish()
            },
            Ui.button(this, getString(R.string.pair_cancel)) { finish() },
        ))
    }
}
