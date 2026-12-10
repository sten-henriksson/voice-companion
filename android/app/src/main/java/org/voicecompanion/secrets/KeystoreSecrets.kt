package org.voicecompanion.secrets

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * API keys encrypted with an AES-GCM key that never leaves the Android Keystore.
 * Profiles reference a secret by its alias (`api_key_ref`); plaintext is only handed to the Rust
 * core in memory at session start and is never logged.
 */
class KeystoreSecrets(context: Context) {
    private val prefs = context.getSharedPreferences("vc_secrets", Context.MODE_PRIVATE)

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getEntry(MASTER, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(MASTER, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build()
        )
        return gen.generateKey()
    }

    fun put(alias: String, plaintext: String) {
        val c = Cipher.getInstance(TRANSFORM)
        c.init(Cipher.ENCRYPT_MODE, key())
        val blob = c.iv + c.doFinal(plaintext.toByteArray(Charsets.UTF_8))
        prefs.edit().putString(alias, Base64.encodeToString(blob, Base64.NO_WRAP)).apply()
    }

    fun get(alias: String): String? {
        val b64 = prefs.getString(alias, null) ?: return null
        return runCatching {
            val blob = Base64.decode(b64, Base64.NO_WRAP)
            val c = Cipher.getInstance(TRANSFORM)
            c.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, blob, 0, 12))
            String(c.doFinal(blob, 12, blob.size - 12), Charsets.UTF_8)
        }.getOrNull()
    }

    fun has(alias: String) = prefs.contains(alias)
    fun remove(alias: String) = prefs.edit().remove(alias).apply()

    companion object {
        private const val MASTER = "voice_companion_master"
        private const val TRANSFORM = "AES/GCM/NoPadding"

        /** Deterministic alias for a profile's secret slot ("backend", "stt", "tts"). */
        fun aliasFor(profileId: String, slot: String) = "vc_${slot}_${profileId.take(8)}"
    }
}
