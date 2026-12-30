// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.util.Log
import android.widget.EditText
import android.widget.Toast

/**
 * Adding accounts from another authenticator's export (picked here or shared to Tether from that app)
 * or from a scanned QR code: the password when the file has one, then a preview that marks accounts
 * already on the phone, then "Add". [Importer] does the reading.
 */
class ImportActivity : Activity() {
    private val main = Handler(Looper.getMainLooper())
    private var bytes: ByteArray? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Secure.apply(this, window)
        // Scanned codes come in memory, not in the intent, so their keys aren't kept by the system.
        val ready = pending
        pending = null
        if (ready != null && intent.getBooleanExtra(EXTRA_PENDING, false)) {
            show(ready)
            return
        }
        val uri = when (intent.action) {
            Intent.ACTION_SEND -> if (Build.VERSION.SDK_INT >= 33) {
                intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            } else {
                @Suppress("DEPRECATION")
                intent.getParcelableExtra<android.os.Parcelable>(Intent.EXTRA_STREAM) as? Uri
            }
            Intent.ACTION_VIEW, null -> intent.data
            else -> null
        }
        val text = if (intent.action == Intent.ACTION_SEND) intent.getStringExtra(Intent.EXTRA_TEXT) else null
        when {
            uri?.scheme == ContentResolver.SCHEME_CONTENT -> load(uri)
            text != null -> {
                bytes = text.toByteArray()
                read(null)
            }
            else -> problem(getString(R.string.codes_import_nothing))
        }
    }

    private fun page(): android.widget.LinearLayout {
        val body = Ui.column(this)
        setContentView(Ui.page(this, body))
        body.addView(Ui.title(this, getString(R.string.codes_import_title)))
        return body
    }

    private fun busy(text: String) {
        page().addView(Ui.text(this, text))
    }

    private fun problem(text: String) {
        val body = page()
        body.addView(Ui.text(this, text))
        body.addView(Ui.primary(this, getString(android.R.string.ok)) { finish() })
    }

    private fun load(uri: Uri) {
        busy(getString(R.string.codes_import_reading))
        Thread {
            val b = try {
                contentResolver.openInputStream(uri)?.use { s ->
                    val out = java.io.ByteArrayOutputStream()
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = s.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        if (out.size() > Importer.MAX_BYTES) throw ImportException(getString(R.string.codes_import_too_big))
                    }
                    out.toByteArray()
                }
            } catch (e: ImportException) {
                main.post { problem(e.message ?: "") }
                return@Thread
            } catch (e: Exception) {
                Log.d("TetherScreen", "couldn't read the shared file: ${e.javaClass.simpleName}")
                null
            }
            main.post {
                if (b == null) problem(getString(R.string.codes_import_unreadable)) else {
                    bytes = b
                    read(null)
                }
            }
        }.start()
    }

    private fun read(password: String?) {
        val b = bytes ?: return
        busy(getString(if (password == null) R.string.codes_import_reading else R.string.codes_import_opening))
        Thread {
            val r = try {
                Importer.read(b, password)
            } catch (e: ImportException) {
                main.post { problem(e.message ?: "") }
                return@Thread
            } catch (e: Exception) {
                main.post { problem(getString(R.string.codes_import_unreadable) + " " + Importer.SUPPORTED) }
                return@Thread
            }
            main.post {
                when (r) {
                    is Importer.Result.NeedsPassword -> askPassword(r)
                    is Importer.Result.Accounts -> show(r)
                }
            }
        }.start()
    }

    private fun askPassword(r: Importer.Result.NeedsPassword) {
        val body = page()
        body.addView(Ui.text(this, getString(R.string.codes_import_password, r.format)))
        val field = EditText(this).apply {
            isSaveEnabled = false
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
            // Password fields default to monospace, which makes the hint look like code.
            typeface = Typeface.DEFAULT
            hint = getString(R.string.codes_import_password_hint)
            if (r.wrong) error = getString(R.string.codes_import_wrong_password)
        }
        body.addView(field)
        body.addView(Ui.row(
            this,
            Ui.primary(this, getString(R.string.codes_import_open)) { read(field.text.toString()) },
            Ui.secondary(this, getString(android.R.string.cancel)) { finish() },
        ))
        field.requestFocus()
    }

    private fun show(r: Importer.Result.Accounts) {
        bytes = null
        Vault.run(this, { Vault.identities(this) }) { result ->
            result.fold({ preview(r, it) }, { problem(getString(R.string.codes_vault_broken)) })
        }
    }

    private fun preview(r: Importer.Result.Accounts, saved: Set<Pair<String, String>>) {
        val body = page()
        val fresh = r.accounts.filterNot { it.identity() in saved }
        body.addView(Ui.text(this, getString(R.string.codes_import_from, r.format)))
        for (a in r.accounts) {
            val dup = a.identity() in saved
            val label = if (dup) getString(R.string.codes_import_dup, a.label()) else a.label()
            body.addView(Ui.text(this, label).apply {
                setPadding(0, Ui.dp(this@ImportActivity, 6), 0, Ui.dp(this@ImportActivity, 6))
            })
        }
        if (r.skipped.isNotEmpty()) {
            body.addView(Ui.heading(this, getString(R.string.codes_import_skipped_title)))
            body.addView(Ui.text(this, getString(R.string.codes_import_skipped, r.skipped.joinToString(", "))))
        }
        if (fresh.isEmpty()) {
            if (r.accounts.isNotEmpty()) body.addView(Ui.text(this, getString(R.string.codes_import_nothing_new)))
            body.addView(Ui.primary(this, getString(android.R.string.ok)) { finish() })
            return
        }
        val label = resources.getQuantityString(R.plurals.codes_import_add, fresh.size, fresh.size)
        body.addView(Ui.row(
            this,
            Ui.primary(this, label) {
                busy(getString(R.string.codes_import_saving))
                Vault.run(this, { Vault.addAll(this, fresh) }) { result ->
                    val n = result.getOrElse {
                        problem(getString(R.string.codes_save_failed))
                        return@run
                    }
                    Toast.makeText(this, resources.getQuantityString(R.plurals.codes_import_added, n, n), Toast.LENGTH_SHORT).show()
                    LinkService.sync(this)
                    startActivity(Intent(this, CodesActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
                    finish()
                }
            }.apply { filterTouchesWhenObscured = true },
            Ui.secondary(this, getString(android.R.string.cancel)) { finish() },
        ))
    }

    companion object {
        private const val EXTRA_PENDING = "pending"
        @Volatile private var pending: Importer.Result.Accounts? = null

        /** Shows the preview for accounts read from a QR code. */
        fun open(ctx: Context, r: Importer.Result.Accounts) {
            pending = r
            ctx.startActivity(Intent(ctx, ImportActivity::class.java).putExtra(EXTRA_PENDING, true))
        }
    }
}
