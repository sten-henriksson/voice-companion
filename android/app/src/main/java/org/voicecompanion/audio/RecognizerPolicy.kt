package org.voicecompanion.audio

import android.speech.SpeechRecognizer

/** What to do after Android's SpeechRecognizer reported an error (pure; unit-tested). */
sealed interface RecognizerOutcome {
    /** Stale/intentional callback (e.g. ERROR_CLIENT after our own cancel): do nothing. */
    data object Ignore : RecognizerOutcome
    /** End the turn without an error banner (silence in push-to-talk, early release). */
    data object StopQuietly : RecognizerOutcome
    /** Hands-free silence: start listening again after [RecognizerPolicy.RETRY_DELAY_MS]. */
    data class Retry(val recreate: Boolean) : RecognizerOutcome
    /** A real failure: show [message], end the turn, rebuild the recognizer if [recreate]. */
    data class Fail(val message: String, val recreate: Boolean) : RecognizerOutcome
}

/**
 * Error handling for the on-device STT path. The old code answered every error with an empty
 * transcript, which in hands-free mode bounced LISTENING → TRANSCRIBING → LISTENING and restarted
 * the recognizer instantly — ERROR_RECOGNIZER_BUSY/ERROR_CLIENT then looped many times a second.
 * Here silence only ever retries after a delay and with a cap, and real errors always end the turn.
 */
object RecognizerPolicy {
    const val RETRY_DELAY_MS = 700L
    /** Consecutive silent windows in hands-free mode (each ~5-10 s) before listening pauses. */
    const val MAX_SILENT_RETRIES = 24
    /** One delayed recovery (with a fresh recognizer) for BUSY/CLIENT races, then give up. */
    const val MAX_ERROR_RETRIES = 1
    /** After stopListening(): how long to wait for onResults/onError before ending the turn. */
    const val FINALIZE_TIMEOUT_MS = 4_000L

    fun isNoSpeech(code: Int): Boolean =
        code == SpeechRecognizer.ERROR_NO_MATCH || code == SpeechRecognizer.ERROR_SPEECH_TIMEOUT

    /** Errors after which the recognizer binding is likely wedged and must be destroyed. */
    fun needsRecreate(code: Int): Boolean = code == SpeechRecognizer.ERROR_RECOGNIZER_BUSY ||
        code == SpeechRecognizer.ERROR_CLIENT || code == SpeechRecognizer.ERROR_SERVER_DISCONNECTED

    /**
     * @param intentional we cancelled/stopped this recognizer ourselves (callback is stale).
     * @param finalizing push-to-talk was released and stopListening() is pending.
     * @param silentRetries / [errorRetries] consecutive retries so far in this listening phase.
     */
    fun onError(
        code: Int,
        handsFree: Boolean,
        intentional: Boolean,
        finalizing: Boolean,
        silentRetries: Int,
        errorRetries: Int,
        locked: Boolean = false,
    ): RecognizerOutcome {
        if (intentional) return RecognizerOutcome.Ignore
        if (isNoSpeech(code)) {
            return when {
                finalizing || !handsFree -> RecognizerOutcome.StopQuietly
                silentRetries < MAX_SILENT_RETRIES -> RecognizerOutcome.Retry(recreate = false)
                else -> RecognizerOutcome.Fail("Hands-free paused: no speech heard for a while", recreate = false)
            }
        }
        // stopListening() before the recognizer was ready commonly ends in ERROR_CLIENT: just end the turn.
        if (finalizing && code == SpeechRecognizer.ERROR_CLIENT) return RecognizerOutcome.StopQuietly
        val recreate = needsRecreate(code)
        if ((code == SpeechRecognizer.ERROR_RECOGNIZER_BUSY || code == SpeechRecognizer.ERROR_CLIENT) &&
            !finalizing && errorRetries < MAX_ERROR_RETRIES
        ) return RecognizerOutcome.Retry(recreate = true)
        return RecognizerOutcome.Fail(describe(code, locked), recreate)
    }

    fun describe(code: Int, locked: Boolean = false): String {
        val base = when (code) {
            SpeechRecognizer.ERROR_AUDIO -> "On-device recognition could not record audio"
            SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> "Microphone permission is required for speech recognition"
            SpeechRecognizer.ERROR_NETWORK -> "Speech recognition needs a network connection"
            SpeechRecognizer.ERROR_NETWORK_TIMEOUT -> "Speech recognition timed out on the network"
            SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> "The speech recognizer is busy (another app may be using it)"
            SpeechRecognizer.ERROR_SERVER -> "The speech recognition service failed"
            SpeechRecognizer.ERROR_SERVER_DISCONNECTED -> "The speech recognition service disconnected"
            SpeechRecognizer.ERROR_TOO_MANY_REQUESTS -> "Too many speech recognition requests; try again shortly"
            SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED -> "The speech recognizer does not support this language"
            SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE -> "The speech recognition language pack is not downloaded"
            SpeechRecognizer.ERROR_CLIENT -> "The speech recognizer stopped unexpectedly"
            SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> "No speech heard"
            else -> "Speech recognition failed (code $code)"
        }
        return if (locked) "$base while the phone is locked. Whisper STT (OpenAI or HTTP) works reliably on the lock screen." else base
    }
}
