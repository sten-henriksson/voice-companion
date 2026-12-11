package org.voicecompanion

import android.Manifest
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import org.voicecompanion.assist.AssistAction
import org.voicecompanion.assist.VoiceIntents
import org.voicecompanion.core.VoiceState
import org.voicecompanion.ui.VoiceApp

/**
 * Main UI. ASSIST / VOICE_COMMAND launches (default assistant, Bluetooth headset, lock-screen
 * affordance) start a voice turn right away. When such a launch arrives while the phone is locked,
 * the activity shows over the keyguard (and turns the screen on) in a restricted voice-only mode:
 * profiles, API keys and chat history stay behind a keyguard dismissal. The lock-screen flags are
 * cleared again on unlock, or when the activity stops with no voice session running.
 */
class MainActivity : ComponentActivity() {
    private lateinit var controller: VoiceController
    private var pendingVoiceStart = false
    private var lockFlags = false
    private var overLock by mutableStateOf(false)

    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        if (pendingVoiceStart && hasMic()) {
            pendingVoiceStart = false
            startVoice()
        }
    }

    private val userPresent = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = clearLockScreenFlags()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        controller = VoiceController.get(this)
        // Fold/unfold and rotation recreate the activity: keep lock-screen mode, never re-trigger a turn.
        if (savedInstanceState?.getBoolean(STATE_LOCK_FLAGS) == true && (isLocked() || !isInteractive())) {
            applyLockScreenFlags()
        }
        handleIntent(intent, recreated = savedInstanceState != null)
        ContextCompat.registerReceiver(this, userPresent, IntentFilter(Intent.ACTION_USER_PRESENT), ContextCompat.RECEIVER_NOT_EXPORTED)
        requestNeeded()
        setContent { VoiceApp(controller, overLockScreen = overLock, requireUnlock = ::requireUnlock) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent, recreated = false)
    }

    override fun onResume() {
        super.onResume()
        if (overLock && !isLocked() && isInteractive()) clearLockScreenFlags()
        // Start the turn once we're really in front: foreground-service and mic rules are satisfied.
        if (pendingVoiceStart && hasMic()) {
            pendingVoiceStart = false
            startVoice()
        }
    }

    override fun onStop() {
        super.onStop()
        if (lockFlags && controller.state.value == VoiceState.IDLE) clearLockScreenFlags()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean(STATE_LOCK_FLAGS, lockFlags)
    }

    override fun onDestroy() {
        runCatching { unregisterReceiver(userPresent) }
        super.onDestroy()
    }

    private fun handleIntent(intent: Intent?, recreated: Boolean) {
        val action = intent?.action
        if (!VoiceIntents.isVoiceEntry(action)) return
        val fromHistory = (intent!!.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0
        if (!VoiceIntents.shouldStartVoice(action, recreated, fromHistory)) return
        if (isLocked() || !isInteractive()) applyLockScreenFlags()
        pendingVoiceStart = true
        // Already resumed (singleTask relaunch while in front): start now, otherwise in onResume.
        if (lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.RESUMED) && hasMic()) {
            pendingVoiceStart = false
            startVoice()
        }
    }

    private fun startVoice() {
        when (AssistAction.decide(controller.state.value, controller.hasProfile, hasMic())) {
            AssistAction.SETUP_PROFILE -> controller.reportMessage("Add a profile first (unlock to open Profiles).")
            AssistAction.REQUEST_MIC -> { pendingVoiceStart = true; requestNeeded() }
            AssistAction.START_LISTENING -> { controller.clearError(); controller.talk() }
            AssistAction.BARGE_IN -> controller.bargeIn()
            AssistAction.NONE -> {}
        }
    }

    private fun applyLockScreenFlags() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            setShowWhenLocked(true)
            setTurnScreenOn(true)
        }
        lockFlags = true
        overLock = true
    }

    private fun clearLockScreenFlags() {
        if (lockFlags && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            setShowWhenLocked(false)
            setTurnScreenOn(false)
        }
        lockFlags = false
        overLock = false
    }

    /** Runs [action] (open profiles/history) only once the keyguard is dismissed. */
    private fun requireUnlock(action: () -> Unit) {
        val km = getSystemService(KeyguardManager::class.java)
        if (km == null || !km.isKeyguardLocked) {
            clearLockScreenFlags()
            action()
            return
        }
        km.requestDismissKeyguard(this, object : KeyguardManager.KeyguardDismissCallback() {
            override fun onDismissSucceeded() {
                clearLockScreenFlags()
                action()
            }
        })
    }

    private fun isLocked() = getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == true
    private fun isInteractive() = getSystemService(PowerManager::class.java)?.isInteractive != false
    private fun hasMic() = ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    private fun requestNeeded() {
        val wanted = buildList {
            add(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= 33) add(Manifest.permission.POST_NOTIFICATIONS)
            if (Build.VERSION.SDK_INT >= 31) add(Manifest.permission.BLUETOOTH_CONNECT)
        }.filter { ContextCompat.checkSelfPermission(this, it) != PackageManager.PERMISSION_GRANTED }
        if (wanted.isNotEmpty()) permissions.launch(wanted.toTypedArray())
    }

    private companion object {
        const val STATE_LOCK_FLAGS = "lock_flags"
    }
}
