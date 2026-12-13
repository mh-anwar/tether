// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.os.SystemClock

/**
 * The optional "Unlock to see codes": the fingerprint, face or screen lock before the Codes screen
 * shows anything. Android's own prompt (no library). It guards the phone's screen only; the computer's
 * requests are guarded by pairing and "Confirm on this phone".
 */
object AppLock {
    /** Coming back within this long after leaving doesn't ask again. */
    private const val GRACE_MS = 30_000L
    @Volatile private var unlockedUntil = 0L

    fun canLock(ctx: Context): Boolean = ctx.getSystemService(KeyguardManager::class.java).isDeviceSecure

    fun needed(ctx: Context): Boolean =
        Vault.lock(ctx) && canLock(ctx) && SystemClock.elapsedRealtime() > unlockedUntil

    /** The screen was left; the grace period starts now. */
    fun left() {
        if (unlockedUntil > 0) unlockedUntil = SystemClock.elapsedRealtime() + GRACE_MS
    }

    /** Still unlocked (or no lock): stays so while the screen is open. */
    fun keep() {
        unlockedUntil = Long.MAX_VALUE
    }

    fun ask(activity: Activity, done: (Boolean) -> Unit) {
        val b = BiometricPrompt.Builder(activity).setTitle(activity.getString(R.string.codes_lock_prompt))
        if (Build.VERSION.SDK_INT >= 30) {
            b.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG or BiometricManager.Authenticators.DEVICE_CREDENTIAL)
        } else {
            @Suppress("DEPRECATION")
            b.setDeviceCredentialAllowed(true)
        }
        b.build().authenticate(
            CancellationSignal(), activity.mainExecutor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult?) {
                    unlockedUntil = Long.MAX_VALUE
                    done(true)
                }

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence?) = done(false)
            },
        )
    }
}
