package org.voicecompanion.assist

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.service.voice.VoiceInteractionService
import android.service.voice.VoiceInteractionSession
import android.service.voice.VoiceInteractionSessionService
import android.util.Log
import org.voicecompanion.MainActivity

/**
 * Makes Voice Companion selectable under Settings → Apps → Default apps → Digital assistant app.
 * Bound by the system for as long as we are the default assistant, so it stays deliberately
 * lightweight: the Rust core and audio pipeline are only touched once a session is shown.
 */
class VoiceCompanionInteractionService : VoiceInteractionService() {
    /**
     * Lock-screen voice affordance (supportsLaunchVoiceAssistFromKeyguard). The platform contract
     * is to start an activity that shows over the keyguard; MainActivity does so for ASSIST intents.
     */
    override fun onLaunchVoiceAssistFromKeyguard() {
        runCatching { startActivity(assistActivityIntent(this)) }
            .onFailure {
                Log.w(TAG, "keyguard launch failed, falling back to a session: ${it.message}")
                runCatching { showSession(Bundle(), VoiceInteractionSession.SHOW_WITH_ASSIST) }
            }
    }

    companion object {
        private const val TAG = "VCInteractionService"

        /** ASSIST launch of MainActivity: shows over the lock screen and starts a voice turn. */
        fun assistActivityIntent(context: Context): Intent =
            Intent(Intent.ACTION_ASSIST)
                .setClass(context, MainActivity::class.java)
                .putExtra(VoiceIntents.EXTRA_FROM_ASSISTANT, true)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
}

/** Hands the system a fresh [VoiceCompanionSession] per invocation. */
class VoiceCompanionSessionService : VoiceInteractionSessionService() {
    override fun onNewSession(args: Bundle?): VoiceInteractionSession = VoiceCompanionSession(this)
}
