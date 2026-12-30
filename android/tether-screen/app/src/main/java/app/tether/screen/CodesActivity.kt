// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.ArrayAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.Spinner
import android.widget.Switch
import android.widget.TextView
import android.widget.Toast
import com.journeyapps.barcodescanner.ScanIntentResult
import com.journeyapps.barcodescanner.ScanOptions
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * The phone's two-factor codes: the list with live codes (tap to copy), adding by QR code, by key or
 * from another app's export, the settings, and the encrypted backup. FLAG_SECURE keeps codes out of
 * screenshots, the recent-apps preview and Tether Screen's own sharing.
 */
class CodesActivity : Activity() {
    private lateinit var body: LinearLayout
    private val main = Handler(Looper.getMainLooper())
    private val rows = ArrayList<Pair<Account, Pair<TextView, TextView>>>()
    private var filter = ""
    private var locked = false
    /** The backup password between its dialog and the file picker's answer. */
    private var backupPassword: String? = null
    /** Parts of a Google Authenticator export spread over several QR codes. */
    private val batch = HashMap<Int, Importer.Result.Accounts>()
    private var batchId = 0L

    private val tick = object : Runnable {
        override fun run() {
            updateCodes()
            main.postDelayed(this, 1000)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Secure.apply(this, window)
        body = Ui.column(this)
        setContentView(Ui.page(this, body))
    }

    override fun onResume() {
        super.onResume()
        LinkService.sync(this)
        Vault.onChange = { main.post { render() } }
        Hub.onChange = { render() }
        if (AppLock.needed(this)) {
            locked = true
            render()
            AppLock.ask(this) { ok ->
                locked = !ok
                render()
            }
        } else {
            AppLock.keep()
            locked = false
            render()
        }
        main.post(tick)
    }

    override fun onPause() {
        main.removeCallbacks(tick)
        Vault.onChange = null
        Hub.onChange = null
        AppLock.left()
        super.onPause()
    }

    private fun sp(v: TextView, size: Float) = v.setTextSize(TypedValue.COMPLEX_UNIT_SP, size)

    private fun render() {
        body.removeAllViews()
        rows.clear()
        body.addView(Ui.title(this, getString(R.string.codes_title)))
        if (locked) {
            body.addView(Ui.text(this, getString(R.string.codes_locked)))
            body.addView(Ui.primary(this, getString(R.string.codes_unlock)) {
                AppLock.ask(this) { ok -> locked = !ok; render() }
            })
            return
        }
        val accounts = Vault.snapshot
        if (accounts == null) {
            body.addView(Ui.text(this, getString(R.string.codes_loading)))
            Vault.run(this, { Vault.accounts(this) }) { result ->
                if (locked) return@run
                if (result.isSuccess) render() else {
                    body.removeAllViews()
                    body.addView(Ui.text(this, getString(R.string.codes_vault_broken)))
                }
            }
            return
        }
        setup()

        body.addView(Ui.row(
            this,
            Ui.primary(this, getString(R.string.codes_scan)) { scan() },
            Ui.secondary(this, getString(R.string.codes_type)) { typeKey() },
            Ui.secondary(this, getString(R.string.codes_import)) { pickFile() },
        ))

        if (accounts.isEmpty()) {
            body.addView(Ui.heading(this, getString(R.string.codes_empty_title)))
            body.addView(Ui.text(this, getString(R.string.codes_empty)))
        } else {
            if (accounts.size > 6) {
                body.addView(EditText(this).apply {
                    hint = getString(R.string.codes_search)
                    setText(filter)
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                    addTextChangedListener(object : TextWatcher {
                        override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                        override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                        override fun afterTextChanged(s: Editable?) {
                            filter = s?.toString() ?: ""
                            listRows(accounts)
                        }
                    })
                })
            }
            body.addView(LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                id = R.id.codes_list
            })
            listRows(accounts)
        }

        settings()
    }

    /** What still needs doing for codes to reach the computer, each with its button. */
    private fun setup() {
        if (Store.desktops(this).isEmpty()) {
            body.addView(Ui.text(this, getString(R.string.codes_no_computer)))
            return
        }
        if (!Vault.enabled(this)) return
        if (!Setup.backgroundAllowed(this)) {
            body.addView(Ui.heading(this, getString(R.string.codes_battery_title)))
            body.addView(Ui.text(this, Setup.backgroundHow(this)))
            body.addView(Ui.secondary(this, getString(R.string.codes_battery_allow)) { Setup.askBackground(this) })
        }
        if (!Setup.notificationsAllowed(this)) {
            body.addView(Ui.heading(this, getString(R.string.codes_notify_title)))
            body.addView(Ui.text(this, getString(R.string.codes_notify)))
            body.addView(Ui.secondary(this, getString(R.string.codes_notify_allow)) {
                Setup.askNotifications(this)
            })
        }
    }

    private fun listRows(accounts: List<Account>) {
        val list = body.findViewById<LinearLayout>(R.id.codes_list) ?: return
        list.removeAllViews()
        rows.clear()
        val q = filter.trim().lowercase()
        // Plain TextViews take the theme's secondary grey; the name and the code are what the row is for.
        val primary = obtainStyledAttributes(intArrayOf(android.R.attr.textColorPrimary)).let {
            val c = it.getColorStateList(0)
            it.recycle()
            c
        }
        for (a in accounts.filter { q.isEmpty() || it.issuer.lowercase().contains(q) || it.name.lowercase().contains(q) }) {
            val title = TextView(this).apply {
                text = a.title()
                typeface = Typeface.DEFAULT_BOLD
                sp(this, 16f)
                primary?.let { setTextColor(it) }
            }
            val sub = TextView(this).apply {
                text = if (a.issuer.isEmpty()) "" else a.name
                sp(this, 14f)
                visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
            }
            val code = TextView(this).apply {
                asCode(this, a.kind != "hotp")
                primary?.let { setTextColor(it) }
            }
            val left = TextView(this).apply {
                sp(this, 14f)
                gravity = Gravity.END
            }
            val texts = LinearLayout(this).apply {
                orientation = LinearLayout.VERTICAL
                addView(title)
                addView(sub)
                addView(code)
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            }
            val row = LinearLayout(this).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                val p = Ui.dp(this@CodesActivity, 10)
                setPadding(0, p, 0, p)
                isClickable = true
                isFocusable = true
                background = obtainStyledAttributes(intArrayOf(android.R.attr.selectableItemBackground)).let {
                    val d = it.getDrawable(0)
                    it.recycle()
                    d
                }
                addView(texts)
                addView(left)
                contentDescription = a.label()
                setOnClickListener { tapped(a, code) }
                setOnLongClickListener {
                    manage(a)
                    true
                }
            }
            list.addView(row)
            rows.add(a to (code to left))
        }
        if (rows.isEmpty()) list.addView(Ui.text(this, getString(R.string.codes_no_match)))
        updateCodes()
    }

    /** Big digits for a code; normal text for "Tap for a code". */
    private fun asCode(v: TextView, digits: Boolean) {
        v.typeface = if (digits) Typeface.MONOSPACE else Typeface.DEFAULT
        sp(v, if (digits) 28f else 15f)
    }

    private fun group(code: String): String = when (code.length) {
        6 -> code.substring(0, 3) + " " + code.substring(3)
        8 -> code.substring(0, 4) + " " + code.substring(4)
        else -> code
    }

    private fun updateCodes() {
        val now = System.currentTimeMillis() / 1000
        for ((a, views) in rows) {
            val (code, left) = views
            if (a.kind == "hotp") {
                if (code.tag == null) code.text = getString(R.string.codes_hotp_tap)
                left.text = ""
            } else {
                val (c, l) = a.code(now)
                code.text = group(c)
                left.text = getString(R.string.codes_seconds, l)
            }
        }
    }

    private fun tapped(a: Account, view: TextView) {
        if (a.kind != "hotp") {
            copyCode(a, a.code(System.currentTimeMillis() / 1000).first)
            return
        }
        if (!view.isEnabled) return
        view.isEnabled = false
        Vault.run(this, { Vault.nextHotp(this, a.id) }) { result ->
            view.isEnabled = true
            val code = result.getOrElse { return@run showFailure(it) } ?: return@run
            if (!view.isAttachedToWindow || !hasWindowFocus() || locked) return@run
            view.tag = code
            asCode(view, true)
            view.text = group(code)
            copyCode(a, code)
        }
    }

    private fun showFailure(error: Throwable) {
        Toast.makeText(this, error.message, Toast.LENGTH_LONG).show()
    }

    private fun copyCode(a: Account, code: String) {
        val clip = ClipData.newPlainText(a.label(), code)
        // Android 13+ hides sensitive text in its clipboard preview (ClipDescription.EXTRA_IS_SENSITIVE,
        // spelled out because older versions just ignore it).
        clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
        if (Build.VERSION.SDK_INT < 33) Toast.makeText(this, getString(R.string.codes_copied), Toast.LENGTH_SHORT).show()
    }

    private fun manage(a: Account) {
        AlertDialog.Builder(this)
            .setTitle(a.label())
            .setItems(arrayOf(getString(R.string.codes_rename), getString(R.string.codes_delete))) { _, which ->
                if (which == 0) rename(a) else delete(a)
            }
            .show()
    }

    private fun field(hint: String, value: String = "", password: Boolean = false) = EditText(this).apply {
        this.hint = hint
        setText(value)
        inputType = if (password) InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        else InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        // Password fields default to monospace.
        typeface = Typeface.DEFAULT
    }

    private fun form(vararg views: View) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val p = Ui.dp(this@CodesActivity, 20)
        setPadding(p, Ui.dp(this@CodesActivity, 8), p, 0)
        views.forEach { addView(it) }
    }

    private fun rename(a: Account) {
        val issuer = field(getString(R.string.codes_field_issuer), a.issuer)
        val name = field(getString(R.string.codes_field_account), a.name)
        AlertDialog.Builder(this)
            .setTitle(R.string.codes_rename)
            .setView(form(issuer, name))
            .setPositiveButton(R.string.codes_save) { _, _ ->
                if (issuer.text.isBlank() && name.text.isBlank()) return@setPositiveButton
                val service = issuer.text.toString()
                val account = name.text.toString()
                Vault.run(this, { Vault.rename(this, a.id, service, account) }) { it.onFailure(::showFailure) }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun delete(a: Account) {
        AlertDialog.Builder(this)
            .setTitle(getString(R.string.codes_delete_title, a.label()))
            .setMessage(R.string.codes_delete_body)
            .setPositiveButton(R.string.codes_delete) { _, _ ->
                Vault.run(this, { Vault.remove(this, a.id) }) { it.onFailure(::showFailure) }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun spinner(vararg items: String) = Spinner(this).apply {
        adapter = ArrayAdapter(this@CodesActivity, android.R.layout.simple_spinner_dropdown_item, items)
    }

    private fun typeKey() {
        val issuer = field(getString(R.string.codes_field_issuer))
        val name = field(getString(R.string.codes_field_account))
        val key = field(getString(R.string.codes_field_key)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        }
        val kind = spinner(getString(R.string.codes_kind_time), getString(R.string.codes_kind_counter))
        val digits = spinner("6", "7", "8")
        val period = spinner("30", "60")
        val algo = spinner("SHA1", "SHA256", "SHA512")
        val more = form(
            Ui.text(this, getString(R.string.codes_more_hint)), kind,
            Ui.text(this, getString(R.string.codes_field_digits)), digits,
            Ui.text(this, getString(R.string.codes_field_period)), period,
            Ui.text(this, getString(R.string.codes_field_algo)), algo,
        ).apply { visibility = View.GONE }
        val toggle = Ui.secondary(this, getString(R.string.codes_more)) { more.visibility = View.VISIBLE }
        val d = AlertDialog.Builder(this)
            .setTitle(R.string.codes_type)
            .setView(android.widget.ScrollView(this).apply { addView(form(issuer, name, key, toggle, more)) })
            .setPositiveButton(R.string.codes_add, null)
            .setNegativeButton(android.R.string.cancel, null)
            .create()
        Secure.apply(this, d.window)
        d.setOnShowListener {
            d.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
                try {
                    val bytes = Otp.base32Decode(key.text.toString()) ?: throw ImportException(getString(R.string.codes_bad_key))
                    val a = Otp.make(
                        if (kind.selectedItemPosition == 1) "hotp" else "totp",
                        issuer.text.toString(), name.text.toString(), bytes,
                        algo.selectedItem.toString(), digits.selectedItem.toString().toInt(), period.selectedItem.toString().toInt(), 0,
                    )
                    val button = d.getButton(AlertDialog.BUTTON_POSITIVE)
                    button.isEnabled = false
                    Vault.run(this, { Vault.addAll(this, listOf(a)) }) { result ->
                        button.isEnabled = true
                        val added = result.getOrElse { return@run showFailure(it) }
                        val message = if (added == 1) R.string.codes_added_one else R.string.codes_already
                        Toast.makeText(this, message, Toast.LENGTH_SHORT).show()
                        d.dismiss()
                    }
                } catch (e: ImportException) {
                    key.error = e.message
                }
            }
        }
        d.show()
    }

    private fun scan() {
        val scan = ScanOptions()
            .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
            .setPrompt(getString(R.string.codes_scan_prompt))
            .setBeepEnabled(false)
            .setOrientationLocked(false)
            .createScanIntent(this)
        startActivityForResult(scan, REQ_SCAN)
    }

    private fun pickFile() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
        startActivityForResult(i, REQ_PICK)
    }

    private fun settings() {
        body.addView(Ui.heading(this, getString(R.string.codes_settings)))
        body.addView(switch(R.string.codes_set_enabled, R.string.codes_set_enabled_hint, Vault.enabled(this)) {
            Vault.setEnabled(this, it)
            if (!it) Confirm.cancelAll(this)
            LinkService.sync(this)
            render()
        })
        body.addView(switch(R.string.codes_set_confirm, R.string.codes_set_confirm_hint, Vault.confirm(this)) {
            Vault.setConfirm(this, it)
        })
        body.addView(switch(R.string.codes_set_lock, R.string.codes_set_lock_hint, Vault.lock(this)) { on ->
            if (on && !AppLock.canLock(this)) {
                Toast.makeText(this, getString(R.string.codes_lock_needs_screen_lock), Toast.LENGTH_LONG).show()
                render()
            } else {
                Vault.setLock(this, on)
            }
        })
        body.addView(Ui.heading(this, getString(R.string.codes_backup_title)))
        body.addView(Ui.text(this, getString(R.string.codes_backup)))
        body.addView(Ui.secondary(this, getString(R.string.codes_backup_export)) { exportBackup() })
    }

    private fun switch(title: Int, hint: Int, on: Boolean, changed: (Boolean) -> Unit): View {
        val sw = Switch(this).apply {
            text = getString(title)
            isChecked = on
            sp(this, 15f)
            setOnCheckedChangeListener { _, v -> changed(v) }
        }
        return form(sw, Ui.text(this, getString(hint))).apply { setPadding(0, Ui.dp(this@CodesActivity, 6), 0, 0) }
    }

    private fun exportBackup() {
        if (Vault.snapshot.isNullOrEmpty()) {
            Toast.makeText(this, getString(R.string.codes_backup_nothing), Toast.LENGTH_SHORT).show()
            return
        }
        val pw = field(getString(R.string.codes_backup_password), password = true)
        val again = field(getString(R.string.codes_backup_again), password = true)
        val d = AlertDialog.Builder(this)
            .setTitle(R.string.codes_backup_export)
            .setView(form(Ui.text(this, getString(R.string.codes_backup_password_hint)), pw, again))
            .setPositiveButton(R.string.codes_backup_choose, null)
            .setNegativeButton(android.R.string.cancel, null)
            .create()
        d.setOnShowListener {
            d.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
                val p = pw.text.toString()
                when {
                    p.length < 8 -> pw.error = getString(R.string.codes_backup_short)
                    p != again.text.toString() -> again.error = getString(R.string.codes_backup_mismatch)
                    else -> {
                        backupPassword = p
                        d.dismiss()
                        val day = SimpleDateFormat("yyyy-MM-dd", Locale.ROOT).format(Date())
                        startActivityForResult(
                            Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                                .setType("application/json").putExtra(Intent.EXTRA_TITLE, "tether-codes-$day.json"),
                            REQ_SAVE,
                        )
                    }
                }
            }
        }
        d.show()
    }

    @Deprecated("Activity results without AndroidX")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_SCAN) {
            ScanIntentResult.parseActivityResult(resultCode, data)?.contents?.let { scanned(it) }
            return
        }
        val uri = data?.data
        when (requestCode) {
            REQ_PICK -> if (resultCode == RESULT_OK && uri != null) {
                startActivity(Intent(this, ImportActivity::class.java).setData(uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
            }
            REQ_SAVE -> {
                val pw = backupPassword
                backupPassword = null
                if (resultCode == RESULT_OK && uri != null && pw != null) saveBackup(uri, pw)
            }
        }
    }

    private fun saveBackup(uri: Uri, password: String) {
        Toast.makeText(this, getString(R.string.codes_backup_saving), Toast.LENGTH_SHORT).show()
        Thread {
            val ok = try {
                val bytes = Backup.export(Vault.accounts(this), password)
                contentResolver.openOutputStream(uri, "wt")?.use { it.write(bytes) } != null
            } catch (e: Exception) {
                false
            }
            main.post {
                Toast.makeText(this, getString(if (ok) R.string.codes_backup_saved else R.string.codes_backup_failed), Toast.LENGTH_LONG).show()
            }
        }.start()
    }

    /** A QR code: a single account, or one part of a Google Authenticator export. */
    private fun scanned(text: String) {
        val r = try {
            Importer.read(text.toByteArray(), null)
        } catch (e: ImportException) {
            AlertDialog.Builder(this).setTitle(R.string.codes_scan_failed).setMessage(e.message)
                .setPositiveButton(R.string.codes_scan_again) { _, _ -> scan() }
                .setNegativeButton(android.R.string.cancel, null).show()
            return
        }
        if (r !is Importer.Result.Accounts) return
        val m = r.migration
        if (m == null || m.batchSize <= 1) {
            ImportActivity.open(this, r)
            return
        }
        if (m.batchId != batchId) {
            batch.clear()
            batchId = m.batchId
        }
        batch[m.batchIndex] = r
        if (batch.size < m.batchSize) {
            AlertDialog.Builder(this)
                .setTitle(getString(R.string.codes_batch_title, batch.size, m.batchSize))
                .setMessage(R.string.codes_batch_body)
                .setPositiveButton(R.string.codes_scan_next) { _, _ -> scan() }
                .setNegativeButton(android.R.string.cancel) { _, _ -> batch.clear() }
                .show()
            return
        }
        val parts = batch.toSortedMap().values
        batch.clear()
        ImportActivity.open(
            this,
            Importer.Result.Accounts("Google Authenticator", parts.flatMap { it.accounts }, parts.flatMap { it.skipped }),
        )
    }

    companion object {
        private const val REQ_SCAN = 1
        private const val REQ_PICK = 2
        private const val REQ_SAVE = 3
    }
}
