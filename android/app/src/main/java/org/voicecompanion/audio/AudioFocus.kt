package org.voicecompanion.audio

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager

/**
 * Transient-exclusive focus while speaking (and while listening with raw-mic STT) so music
 * ducks/pauses; released when idle.
 *
 * Not held while Android's SpeechRecognizer listens: the recognizer requests focus itself, and
 * treating that as a loss used to stop the turn the instant it began. [ignoreTransientLoss] lets the
 * service ignore any remaining transient losses in that phase; a permanent loss always stops.
 */
class AudioFocus(
    context: Context,
    private val ignoreTransientLoss: () -> Boolean = { false },
    private val onLoss: () -> Unit,
) {
    private val am = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private var held = false
    private val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANT)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build()
        )
        .setOnAudioFocusChangeListener { change ->
            // `held` stays true: the request is still registered and release() must abandon it.
            if (shouldStop(change, ignoreTransientLoss())) onLoss()
        }
        .build()

    fun acquire(): Boolean {
        if (held) return true
        held = am.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
        return held
    }

    fun release() {
        if (!held) return
        am.abandonAudioFocusRequest(request)
        held = false
    }

    companion object {
        /** Pure policy (unit-tested): permanent loss always stops; transient loss unless ignored; ducking never. */
        fun shouldStop(change: Int, ignoreTransient: Boolean): Boolean = when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> true
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> !ignoreTransient
            else -> false
        }
    }
}
