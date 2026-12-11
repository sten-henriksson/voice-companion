package org.voicecompanion.assist

import android.Manifest
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.service.voice.VoiceInteractionSession
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import org.voicecompanion.MainActivity
import org.voicecompanion.R
import org.voicecompanion.TranscriptLine
import org.voicecompanion.VoiceController
import org.voicecompanion.core.VoiceState

/**
 * The assistant overlay shown for power-button long-press / corner swipe / assistant gesture.
 *
 * - Unlocked: a compact dark bottom sheet with live state, the latest transcript/reply snippet and
 *   Talk / Stop / Hide / Open app controls; listening starts immediately.
 * - Locked: voice-interaction windows sit *below* the keyguard, so the session hands off to
 *   MainActivity's lock-screen-safe voice mode (showWhenLocked) and hides itself.
 *
 * Hiding (Hide, Back, tapping outside) only minimises: an ongoing turn or hands-free conversation
 * keeps running in AudioSessionService with its notification. Only Stop ends it.
 */
class VoiceCompanionSession(context: Context) : VoiceInteractionSession(context) {
    private val controller by lazy { VoiceController.get(context) }
    private var scope: CoroutineScope? = null
    private var statusView: TextView? = null
    private var snippetView: TextView? = null
    private var errorView: TextView? = null
    private var talkButton: Button? = null
    private var stopButton: Button? = null

    override fun onShow(args: Bundle?, showFlags: Int) {
        super.onShow(args, showFlags)
        val c = runCatching { controller }.getOrElse {
            Log.w(TAG, "core unavailable: ${it.message}")
            openApp(voice = true)
            return
        }
        val action = AssistAction.decide(c.state.value, c.hasProfile, hasMic())
        if (isLocked() || action == AssistAction.SETUP_PROFILE || action == AssistAction.REQUEST_MIC) {
            // MainActivity shows over the keyguard, asks for permissions or onboarding, and starts the turn.
            openApp(voice = true)
            return
        }
        when (action) {
            AssistAction.START_LISTENING -> if (!c.talk() && c.error.value == VoiceController.FGS_BLOCKED) {
                // Android refused a background mic service: an activity in front is always allowed.
                c.clearError()
                openApp(voice = true)
                return
            }
            AssistAction.BARGE_IN -> c.bargeIn()
            else -> {}
        }
        observe()
    }

    override fun onHide() {
        scope?.cancel()
        scope = null
        super.onHide()
    }

    override fun onDestroy() {
        scope?.cancel()
        scope = null
        super.onDestroy()
    }

    /** The lock screen appeared over us (e.g. power button): the activity path takes over if needed. */
    override fun onLockscreenShown() {
        hide()
    }

    private fun observe() {
        scope?.cancel()
        val s = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate).also { scope = it }
        s.launch {
            combine(controller.state, controller.transcript, controller.error, controller.handsFree) { st, lines, err, hf ->
                Snapshot(st, lines.lastOrNull(), err, hf)
            }.collect { render(it) }
        }
    }

    private data class Snapshot(val state: VoiceState, val last: TranscriptLine?, val error: String?, val handsFree: Boolean)

    private fun render(s: Snapshot) {
        statusView?.text = s.state.label
        statusView?.setTextColor(stateColor(s.state))
        val snippet = s.last?.let { (if (it.fromUser) "You: " else "") + it.text }.orEmpty()
        snippetView?.text = snippet
        snippetView?.visibility = if (snippet.isBlank()) View.GONE else View.VISIBLE
        errorView?.text = s.error.orEmpty()
        errorView?.visibility = if (s.error.isNullOrBlank()) View.GONE else View.VISIBLE
        talkButton?.text = when {
            s.state == VoiceState.IDLE -> context.getString(R.string.assist_talk)
            s.state == VoiceState.LISTENING -> context.getString(if (s.handsFree) R.string.stop else R.string.assist_done)
            else -> context.getString(R.string.assist_interrupt)
        }
        stopButton?.isEnabled = s.state != VoiceState.IDLE
    }

    override fun onCreateContentView(): View {
        val ctx = context
        val dp = { v: Int -> TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), ctx.resources.displayMetrics).toInt() }

        val sheet = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(20), dp(18), dp(20), dp(16))
            background = GradientDrawable().apply {
                setColor(Color.parseColor("#F2161B22"))
                cornerRadius = dp(28).toFloat()
            }
            isClickable = true // swallow taps so they don't reach the dismiss scrim
            elevation = dp(8).toFloat()
        }
        sheet.addView(TextView(ctx).apply {
            text = ctx.getString(R.string.app_name)
            setTextColor(Color.parseColor("#8B949E"))
            textSize = 13f
        })
        statusView = TextView(ctx).apply {
            textSize = 24f
            setTypeface(typeface, Typeface.BOLD)
            setPadding(0, dp(4), 0, dp(6))
        }.also { sheet.addView(it) }
        snippetView = TextView(ctx).apply {
            setTextColor(Color.parseColor("#E6EDF3"))
            textSize = 16f
            maxLines = 4
            ellipsize = TextUtils.TruncateAt.END
            setPadding(0, 0, 0, dp(8))
        }.also { sheet.addView(it) }
        errorView = TextView(ctx).apply {
            setTextColor(Color.parseColor("#FF7B72"))
            textSize = 14f
            maxLines = 3
            visibility = View.GONE
            setPadding(0, 0, 0, dp(8))
        }.also { sheet.addView(it) }

        val row = LinearLayout(ctx).apply { orientation = LinearLayout.HORIZONTAL; gravity = Gravity.CENTER_VERTICAL }
        fun button(label: String, onClick: () -> Unit) = Button(ctx).apply {
            text = label
            isAllCaps = false
            setOnClickListener { runCatching(onClick).onFailure { e -> controller.report(e) } }
        }
        talkButton = button(ctx.getString(R.string.assist_talk)) { controller.clearError(); controller.toggle() }
        stopButton = button(ctx.getString(R.string.stop)) { controller.stop() }
        val hideButton = button(ctx.getString(R.string.assist_hide)) { hide() }
        val openButton = button(ctx.getString(R.string.assist_open_app)) { openApp(voice = false) }
        listOf(talkButton!!, stopButton!!, hideButton, openButton).forEach {
            row.addView(it, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
        }
        sheet.addView(row)

        return FrameLayout(ctx).apply {
            // Tapping the scrim above the sheet minimises (never stops) the conversation.
            setOnClickListener { hide() }
            addView(sheet, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM).apply {
                setMargins(dp(8), 0, dp(8), dp(12))
            })
            setOnApplyWindowInsetsListener { v, insets ->
                @Suppress("DEPRECATION")
                v.setPadding(0, 0, 0, insets.systemWindowInsetBottom)
                insets
            }
        }
    }

    private fun stateColor(s: VoiceState) = when (s) {
        VoiceState.IDLE -> Color.parseColor("#C9D1D9")
        VoiceState.LISTENING -> Color.parseColor("#3DDC97")
        VoiceState.TRANSCRIBING -> Color.parseColor("#4FC3F7")
        VoiceState.THINKING -> Color.parseColor("#B388FF")
        VoiceState.SPEAKING -> Color.parseColor("#8AB4FF")
    }

    private fun hasMic() = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun isLocked() = runCatching { context.getSystemService(KeyguardManager::class.java).isKeyguardLocked }.getOrDefault(false)

    /** [voice]: ASSIST launch (shows over the lock screen, starts a turn); otherwise the normal app. */
    private fun openApp(voice: Boolean) {
        val intent = if (voice) VoiceCompanionInteractionService.assistActivityIntent(context)
        else Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val started = runCatching { startAssistantActivityCompat(intent) }.isSuccess
        if (!started) Log.w(TAG, "could not open MainActivity")
        hide()
    }

    /** Sessions may start activities; plain startActivity keeps MainActivity in its normal task. */
    private fun startAssistantActivityCompat(intent: Intent) {
        try {
            context.startActivity(intent)
        } catch (e: RuntimeException) {
            startAssistantActivity(intent)
        }
    }

    companion object {
        private const val TAG = "VCSession"
    }
}
