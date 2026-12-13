// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The two-factor accounts, encrypted at rest with AES-256-GCM under a key that never leaves the
 * Android Keystore (hardware-backed where the phone has it). The file is in the no-backup folder and
 * the manifest's backup and data-extraction rules exclude everything, so neither cloud backup nor a
 * device-to-device transfer copies it; the Keystore key wouldn't travel anyway. The key needs no
 * unlock, so the computer can get a code while the phone is in a pocket; "Confirm on this phone" and
 * the app lock are the guards for that (docs/authenticator.md).
 */
object Vault {
    private const val TAG = "TetherCodes"
    private const val ALIAS = "tether-codes"
    private const val FILE = "codes.vault"
    private const val VERSION: Byte = 1
    private const val PREFS = "tether-codes"

    @Volatile private var cache: List<Account>? = null

    /** Changes for open screens. */
    @Volatile var onChange: (() -> Unit)? = null

    private fun file(ctx: Context) = File(ctx.noBackupFilesDir, FILE)

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    @Synchronized
    fun accounts(ctx: Context): List<Account> {
        cache?.let { return it }
        val f = file(ctx)
        val list = if (!f.exists()) emptyList() else try {
            val b = f.readBytes()
            if (b.size < 1 + 12 + 16 || b[0] != VERSION) throw IllegalStateException("unknown vault version")
            val c = Cipher.getInstance("AES/GCM/NoPadding")
            c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, b, 1, 12))
            val plain = c.doFinal(b, 13, b.size - 13)
            val arr = JSONObject(String(plain, Charsets.UTF_8)).getJSONArray("accounts")
            (0 until arr.length()).mapNotNull { runCatching { Account.fromJson(arr.getJSONObject(it)) }.getOrNull() }
        } catch (e: Exception) {
            // Never the contents; the type is enough to tell a lost key from a broken file. The
            // broken file stays as it is, so nothing is overwritten until the person decides.
            Log.w(TAG, "can't open the codes vault: ${e.javaClass.simpleName}")
            throw IllegalStateException("The saved codes can't be opened on this phone.")
        }
        cache = list
        return list
    }

    @Synchronized
    private fun save(ctx: Context, list: List<Account>) {
        val arr = JSONArray()
        list.forEach { arr.put(it.toJson()) }
        val plain = JSONObject().put("accounts", arr).toString().toByteArray(Charsets.UTF_8)
        val c = Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE, key())
        val iv = c.iv
        val sealed = c.doFinal(plain)
        val f = file(ctx)
        val tmp = File(f.parentFile, "$FILE.tmp")
        tmp.writeBytes(byteArrayOf(VERSION) + iv + sealed)
        if (!tmp.renameTo(f)) throw IllegalStateException("Couldn't save the codes.")
        cache = list
        onChange?.invoke()
    }

    /** Adds the accounts that aren't stored yet; returns how many were added. */
    @Synchronized
    fun addAll(ctx: Context, new: List<Account>): Int {
        val now = accounts(ctx)
        val fresh = ArrayList<Account>()
        for (a in new) if (now.none { it.sameAs(a) } && fresh.none { it.sameAs(a) }) fresh.add(a)
        if (fresh.isNotEmpty()) save(ctx, now + fresh)
        return fresh.size
    }

    @Synchronized
    fun remove(ctx: Context, id: String) = save(ctx, accounts(ctx).filter { it.id != id })

    @Synchronized
    fun rename(ctx: Context, id: String, issuer: String, name: String) =
        save(ctx, accounts(ctx).map { if (it.id == id) it.copy(issuer = issuer.trim().take(200), name = name.trim().take(200)) else it })

    /** An HOTP code: the code for the stored counter, which then moves on, so no code repeats. */
    @Synchronized
    fun nextHotp(ctx: Context, id: String): String? {
        val a = accounts(ctx).firstOrNull { it.id == id && it.kind == "hotp" } ?: return null
        val code = a.code(0).first
        save(ctx, accounts(ctx).map { if (it.id == id) it.copy(counter = it.counter + 1) else it })
        return code
    }

    fun isDuplicate(ctx: Context, a: Account): Boolean = accounts(ctx).any { it.sameAs(a) }

    // ---------- settings (not secret) ----------

    private fun prefs(ctx: Context) = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** Answer code requests from the computer: keeps the connection service running. */
    fun enabled(ctx: Context) = prefs(ctx).getBoolean("enabled", true)
    fun setEnabled(ctx: Context, on: Boolean) = prefs(ctx).edit().putBoolean("enabled", on).apply()

    /** Ask on the phone before sending any code to the computer. Without it, only requests the
     *  computer marks `confirm` ask (see [Codes]). */
    fun confirm(ctx: Context) = prefs(ctx).getBoolean("confirm", false)
    fun setConfirm(ctx: Context, on: Boolean) = prefs(ctx).edit().putBoolean("confirm", on).apply()

    /** Unlock (fingerprint, face or the screen lock) to open the codes on the phone. */
    fun lock(ctx: Context) = prefs(ctx).getBoolean("lock", false)
    fun setLock(ctx: Context, on: Boolean) = prefs(ctx).edit().putBoolean("lock", on).apply()
}
