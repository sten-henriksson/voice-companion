package org.voicecompanion.ui

import org.voicecompanion.core.VoiceState

/**
 * Voice-orb gesture policy (pure; unit-tested).
 *
 * - Hold (≥ [HOLD_MS]) = push-to-talk: listening starts on press and the utterance ends on release.
 * - Quick tap from idle = tap-to-talk: listening stays on until the recognizer/VAD endpoints on
 *   silence, or the next tap sends it.
 * - Press while busy (transcribing/thinking/speaking) interrupts and listens; holding it then works
 *   like push-to-talk, a quick tap keeps listening.
 * - Hands-free: release never ends the utterance (the conversation loop does that).
 */
object PushToTalk {
    const val HOLD_MS = 300L

    enum class PressAction { TALK, BARGE_IN, NONE }

    fun onPress(state: VoiceState): PressAction = when {
        state == VoiceState.IDLE -> PressAction.TALK
        state.busy -> PressAction.BARGE_IN
        else -> PressAction.NONE
    }

    /**
     * @param pressedIn state when the finger went down.
     * @param stateNow state when it came up (the press itself usually moved IDLE → LISTENING).
     */
    fun endOnRelease(pressedIn: VoiceState, stateNow: VoiceState, heldMs: Long, handsFree: Boolean): Boolean = when {
        handsFree -> false
        stateNow != VoiceState.LISTENING -> false
        pressedIn == VoiceState.LISTENING -> true // second tap of tap-to-talk: send it now
        else -> heldMs >= HOLD_MS
    }
}
