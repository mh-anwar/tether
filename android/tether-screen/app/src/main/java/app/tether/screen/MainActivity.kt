// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.os.Bundle
import android.widget.LinearLayout

/** Setup one step at a time, then where things stand (Setup.kt). */
class MainActivity : Activity() {
    private lateinit var body: LinearLayout

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        body = Ui.column(this)
        setContentView(Ui.page(this, body))
    }

    override fun onResume() {
        super.onResume()
        LinkService.sync(this)
        Hub.onChange = { render() }
        render()
    }

    override fun onPause() {
        Hub.onChange = null
        super.onPause()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        render()
    }

    private fun render() {
        Setup.render(this, body) { render() }
    }
}
