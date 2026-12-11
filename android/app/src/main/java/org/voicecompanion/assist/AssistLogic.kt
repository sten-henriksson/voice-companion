package org.voicecompanion.assist

import android.content.Intent
import org.voicecompanion.core.VoiceState

/** Pure decisions behind the assistant / voice-command entry points (unit-tested, no Android runtime). */
object VoiceIntents {
    /** Extra set on assistant-launched intents so the activity knows a voice turn was requested. */
    const val EXTRA_FROM_ASSISTANT = "org.voicecompanion.extra.FROM_ASSISTANT"

    private val VOICE_ENTRY_ACTIONS = setOf(Intent.ACTION_ASSIST, Intent.ACTION_VOICE_COMMAND)

    /** ASSIST (default digital assistant) or VOICE_COMMAND (Bluetooth headset / car) launches. */
    fun isVoiceEntry(action: String?): Boolean = action != null && action in VOICE_ENTRY_ACTIONS

    /**
     * Whether an activity launch should (re)start a voice turn: only for fresh voice-entry intents,
     * never when the activity is merely recreated (fold/unfold, rotation) or reopened from Recents.
     */
    fun shouldStartVoice(action: String?, recreated: Boolean, launchedFromHistory: Boolean): Boolean =
        isVoiceEntry(action) && !recreated && !launchedFromHistory
}

/** What invoking the assistant (gesture, power button, headset, lock screen) should do right now. */
enum class AssistAction {
    /** No profile configured yet: open the app so the user can add one. */
    SETUP_PROFILE,
    /** RECORD_AUDIO is missing: open the app so Android can ask for it. */
    REQUEST_MIC,
    /** Idle: start a listening turn. */
    START_LISTENING,
    /** Transcribing/thinking/speaking: interrupt and listen again. */
    BARGE_IN,
    /** Already listening: leave it alone. */
    NONE;

    companion object {
        fun decide(state: VoiceState, hasProfile: Boolean, hasMic: Boolean): AssistAction = when {
            !hasProfile -> SETUP_PROFILE
            !hasMic -> REQUEST_MIC
            state == VoiceState.IDLE -> START_LISTENING
            state.busy -> BARGE_IN
            else -> NONE
        }
    }
}

/** Picks which installed RecognitionService to delegate to (never ourselves, to avoid a loop). */
object RecognizerPicker {
    /** Known-good system recognizers, best first (Pixel: Speech Services by Google, then the Google app). */
    val PREFERRED_PACKAGES = listOf(
        "com.google.android.tts",
        "com.google.android.as",
        "com.google.android.googlequicksearchbox",
        "com.samsung.android.bixby.agent",
    )

    /** [candidates] are (packageName, className) pairs; returns the chosen one or null. */
    fun pick(candidates: List<Pair<String, String>>, selfPackage: String): Pair<String, String>? {
        val others = candidates.filter { it.first != selfPackage }
        return PREFERRED_PACKAGES.firstNotNullOfOrNull { pkg -> others.firstOrNull { it.first == pkg } } ?: others.firstOrNull()
    }
}
