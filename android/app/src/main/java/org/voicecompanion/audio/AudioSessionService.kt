package org.voicecompanion.audio

import android.Manifest
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognitionService
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.support.v4.media.session.MediaSessionCompat
import android.support.v4.media.session.PlaybackStateCompat
import android.util.Log
import android.view.KeyEvent
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import org.voicecompanion.MainActivity
import org.voicecompanion.R
import org.voicecompanion.VoiceController
import org.voicecompanion.assist.RecognizerPicker
import org.voicecompanion.core.CoreEvent
import org.voicecompanion.core.VoiceState

/**
 * Foreground service (microphone + mediaPlayback) that keeps a voice session alive with the
 * screen locked: mic capture, gapless playback, chimes, audio focus, Bluetooth headset routing
 * and buttons (MediaSession), on-device recognition and network handoff. While a turn is active it
 * holds a partial wake lock and Wi-Fi locks so streaming doesn't stall when the device dozes.
 */
class AudioSessionService : Service() {
    private lateinit var controller: VoiceController
    private var mic: MicCapture? = null
    private var player: AudioPlayer? = null
    private var chimes: ChimePlayer? = null
    private var focus: AudioFocus? = null
    private var network: NetworkMonitor? = null
    private var mediaSession: MediaSessionCompat? = null
    private var locks: SessionLocks? = null
    private var recognizer: SpeechRecognizer? = null
    private val main = Handler(Looper.getMainLooper())
    private var lastState = VoiceState.IDLE
    /** False when Android only let us run as a mediaPlayback FGS (no background mic access). */
    private var micAllowed = true
    private val listener: (CoreEvent) -> Unit = { ev -> main.post { onEvent(ev) } }
    private val refreshLocks = object : Runnable {
        override fun run() {
            locks?.refresh()
            if (locks?.held == true) main.postDelayed(this, SessionLocks.REFRESH_MS)
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        controller = VoiceController.get(this)
        if (!startInForeground()) {
            stopSelf()
            return
        }
        locks = SessionLocks.create(this)
        mic = MicCapture { pcm, n ->
            controller.core.api.pushAudio(pcm, n)
            controller.setLevel(Pcm.level(pcm, n))
        }
        player = AudioPlayer(this, controller.core.api) { runCatching { controller.core.playbackIdle() } }.also { it.start() }
        chimes = ChimePlayer()
        // A transient loss while Android's own recognizer listens is the recognizer itself (or a
        // notification chime): keep going. Permanent loss (another app took over) always stops.
        focus = AudioFocus(this, ignoreTransientLoss = { usesOnDeviceStt() && lastState == VoiceState.LISTENING }) {
            main.post { controller.stop() }
        }
        network = NetworkMonitor(this) { online, changed ->
            controller.setOnline(online)
            if (online && changed) controller.networkChanged()
        }.also { it.start() }
        mediaSession = MediaSessionCompat(this, "VoiceCompanion").apply {
            setCallback(object : MediaSessionCompat.Callback() {
                override fun onMediaButtonEvent(intent: Intent): Boolean {
                    @Suppress("DEPRECATION")
                    val key = intent.getParcelableExtra<KeyEvent>(Intent.EXTRA_KEY_EVENT) ?: return false
                    if (key.action != KeyEvent.ACTION_DOWN) return true
                    return when (key.keyCode) {
                        KeyEvent.KEYCODE_HEADSETHOOK, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
                        KeyEvent.KEYCODE_MEDIA_PLAY, KeyEvent.KEYCODE_MEDIA_PAUSE -> { this@AudioSessionService.controller.toggle(); true }
                        KeyEvent.KEYCODE_MEDIA_STOP -> { this@AudioSessionService.controller.stop(); true }
                        else -> false
                    }
                }
                override fun onPlay() = this@AudioSessionService.controller.toggle()
                override fun onPause() = this@AudioSessionService.controller.toggle()
                override fun onStop() { this@AudioSessionService.controller.stop() }
            })
            setPlaybackState(
                PlaybackStateCompat.Builder()
                    .setActions(PlaybackStateCompat.ACTION_PLAY_PAUSE or PlaybackStateCompat.ACTION_PLAY or PlaybackStateCompat.ACTION_PAUSE or PlaybackStateCompat.ACTION_STOP)
                    .setState(PlaybackStateCompat.STATE_PAUSED, 0, 1f)
                    .build()
            )
            isActive = true
        }
        controller.addListener(listener)
        controller.onDeviceEndOfSpeech = endOfSpeechHook
        routeToHeadset(true)
        // The session may already be listening (service start races the first event).
        onState(controller.state.value)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            controller.stop()
            stopSelf()
            return START_NOT_STICKY
        }
        // Every startForegroundService() must be answered with startForeground(); this also upgrades
        // a mediaPlayback-only start to microphone once the app is in the foreground again.
        if (!startInForeground() || mic == null) stopSelf()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        main.removeCallbacks(refreshLocks)
        main.removeCallbacks(retryRecognizer)
        main.removeCallbacks(finalizeTimeout)
        if (::controller.isInitialized) {
            controller.removeListener(listener)
            if (controller.onDeviceEndOfSpeech === endOfSpeechHook) controller.onDeviceEndOfSpeech = null
        }
        // Each step is independent: one failing teardown must not leak the mic, locks or session.
        runCatching { mic?.stop() }
        runCatching { player?.stop() }
        runCatching { chimes?.release() }
        runCatching { focus?.release() }
        runCatching { network?.stop() }
        recognizerGen++
        recognizerActive = false
        finalizing = false
        runCatching { recognizer?.cancel() }
        destroyRecognizer()
        runCatching { mediaSession?.release() }
        runCatching { routeToHeadset(false) }
        runCatching { locks?.release() }
        if (::controller.isInitialized) controller.setLevel(0f)
        super.onDestroy()
    }

    private fun usesOnDeviceStt() = controller.usesOnDeviceStt

    private fun hasMicPermission() =
        ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** Missing RECORD_AUDIO (revoked, or one-time grant expired): end the turn instead of looping. */
    private fun requireMic(): Boolean {
        if (hasMicPermission()) return true
        controller.report(IllegalStateException(MIC_REQUIRED))
        controller.stop()
        return false
    }

    private fun onEvent(ev: CoreEvent) {
        when (ev) {
            is CoreEvent.FlushAudio -> player?.flush()
            is CoreEvent.State -> onState(ev.state)
            is CoreEvent.Error -> chimes?.playError()
            else -> {}
        }
    }

    private fun onState(s: VoiceState) {
        val prev = lastState
        lastState = s
        updateLocks(s)
        mediaSession?.setPlaybackState(
            PlaybackStateCompat.Builder()
                .setActions(PlaybackStateCompat.ACTION_PLAY_PAUSE or PlaybackStateCompat.ACTION_STOP)
                .setState(if (s == VoiceState.IDLE) PlaybackStateCompat.STATE_PAUSED else PlaybackStateCompat.STATE_PLAYING, 0, 1f)
                .build()
        )
        if (s != VoiceState.LISTENING) {
            // Typed text / barge-in / stop while the recognizer runs: drop it (callbacks become stale).
            cancelRecognizer(destroy = s == VoiceState.IDLE)
            silentRetries = 0
            errorRetries = 0
        }
        when (s) {
            VoiceState.LISTENING -> {
                if (!micAllowed) {
                    controller.reportMessage(VoiceController.FGS_BLOCKED)
                    controller.stop()
                    return
                }
                if (!requireMic()) return
                if (prev != VoiceState.LISTENING) chimes?.playStart()
                if (usesOnDeviceStt()) {
                    mic?.stop()
                    // SpeechRecognizer takes audio focus itself; holding ours made Android report a
                    // focus loss that stopped the turn the moment listening began.
                    focus?.release()
                    startRecognizer()
                } else {
                    focus?.acquire()
                    mic?.start()
                }
            }
            VoiceState.TRANSCRIBING -> if (prev == VoiceState.LISTENING) chimes?.playStop()
            VoiceState.THINKING, VoiceState.SPEAKING -> {
                focus?.acquire()
                // Raw-audio STT keeps the mic open for voice barge-in (AEC on VOICE_COMMUNICATION).
                if (micAllowed && !usesOnDeviceStt() && controller.handsFree.value && hasMicPermission()) mic?.start() else mic?.stop()
            }
            VoiceState.IDLE -> {
                mic?.stop()
                controller.setLevel(0f)
                if (prev == VoiceState.LISTENING) chimes?.playStop()
                focus?.release()
            }
        }
        updateNotification(s)
    }

    private fun updateLocks(s: VoiceState) {
        val l = locks ?: return
        val wasHeld = l.held
        l.update(s)
        if (l.held && !wasHeld) {
            main.removeCallbacks(refreshLocks)
            main.postDelayed(refreshLocks, SessionLocks.REFRESH_MS)
        } else if (!l.held) {
            main.removeCallbacks(refreshLocks)
        }
    }

    private fun isLocked() = runCatching { getSystemService(KeyguardManager::class.java).isKeyguardLocked }.getOrDefault(false)

    // ---- on-device recognition (main thread only) ---------------------------------------

    /** A recognition is running on [recognizer] (between startListening and its final callback). */
    private var recognizerActive = false
    /** Bumped on every start/cancel; callbacks from an older recognition are dropped. */
    private var recognizerGen = 0
    /** Push-to-talk released: stopListening() sent, waiting for onResults/onError. */
    private var finalizing = false
    private var silentRetries = 0
    private var errorRetries = 0
    private var retryNeedsHandsFree = false
    private var lastPartial = ""

    private val retryRecognizer = Runnable {
        if (lastState != VoiceState.LISTENING || recognizerActive || !usesOnDeviceStt()) return@Runnable
        if (retryNeedsHandsFree && !controller.handsFree.value) controller.stop() else startRecognizer()
    }

    private val finalizeTimeout = Runnable {
        if (!finalizing || lastState != VoiceState.LISTENING) return@Runnable
        Log.w(TAG, "recognizer never finalized; ending the turn")
        val partial = lastPartial
        cancelRecognizer(destroy = true)
        if (partial.isNotBlank()) controller.submitTranscript(partial) else controller.stop()
    }

    /** Hook for VoiceController.release(): finalize instead of discarding the utterance. */
    private val endOfSpeechHook: () -> Boolean = {
        if (Looper.myLooper() == Looper.getMainLooper()) finishRecognizer()
        else {
            main.post { if (!finishRecognizer()) controller.stop() }
            true
        }
    }

    /** stopListening(): Android finishes recognizing what was said and delivers onResults. */
    private fun finishRecognizer(): Boolean {
        if (!recognizerActive) return false
        if (finalizing) return true
        val r = recognizer ?: return false
        if (runCatching { r.stopListening() }.isFailure) return false
        finalizing = true
        main.removeCallbacks(finalizeTimeout)
        main.postDelayed(finalizeTimeout, RecognizerPolicy.FINALIZE_TIMEOUT_MS)
        return true
    }

    private fun cancelRecognizer(destroy: Boolean) {
        main.removeCallbacks(retryRecognizer)
        main.removeCallbacks(finalizeTimeout)
        finalizing = false
        recognizerGen++
        val wasActive = recognizerActive
        recognizerActive = false
        if (wasActive) runCatching { recognizer?.cancel() }
        // A cancelled binding may still deliver ERROR_CLIENT to whatever listener is set next.
        if (destroy || wasActive) destroyRecognizer()
    }

    private fun destroyRecognizer() {
        runCatching { recognizer?.destroy() }
        recognizer = null
    }

    /**
     * Android's SpeechRecognizer. Some recognizers refuse to run while the screen is off or locked;
     * raw-mic STT (MicCapture + Whisper) is unaffected because it records inside this FGS.
     */
    private fun startRecognizer() {
        if (recognizerActive || finalizing) return
        main.removeCallbacks(retryRecognizer)
        if (!requireMic()) return
        if (!SpeechRecognizer.isRecognitionAvailable(this)) {
            controller.reportMessage("On-device speech recognition is not available on this phone. Choose Whisper STT in the profile.")
            controller.stop()
            return
        }
        val r = recognizer ?: runCatching { createRecognizer() }.getOrElse {
            failRecognizer(RecognizerPolicy.describe(SpeechRecognizer.ERROR_CLIENT, isLocked()))
            return
        }.also { recognizer = it }
        val gen = ++recognizerGen
        lastPartial = ""
        r.setRecognitionListener(object : RecognitionListener {
            fun current() = gen == recognizerGen && recognizerActive
            override fun onReadyForSpeech(params: android.os.Bundle?) { if (current()) errorRetries = 0 }
            override fun onBeginningOfSpeech() { if (current()) silentRetries = 0 }
            override fun onRmsChanged(rmsdB: Float) { if (current()) controller.setLevel(((rmsdB + 2f) / 12f).coerceIn(0f, 1f)) }
            override fun onBufferReceived(buffer: ByteArray?) {}
            override fun onEndOfSpeech() {}
            override fun onError(error: Int) = onRecognizerError(error, stale = !current())
            override fun onResults(results: android.os.Bundle?) {
                if (!current()) return
                val text = results.firstText().ifBlank { lastPartial }
                if (text.isBlank()) {
                    onRecognizerError(SpeechRecognizer.ERROR_NO_MATCH, stale = false)
                    return
                }
                endRecognition()
                silentRetries = 0
                controller.setLevel(0f)
                controller.submitTranscript(text)
            }
            override fun onPartialResults(partialResults: android.os.Bundle?) {
                if (current()) partialResults.firstText().takeIf { it.isNotBlank() }?.let { lastPartial = it }
            }
            override fun onEvent(eventType: Int, params: android.os.Bundle?) {}
        })
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, packageName)
        }
        recognizerActive = true
        runCatching { r.startListening(intent) }.onFailure {
            Log.w(TAG, "startListening failed: ${it.message}")
            recognizerActive = false
            destroyRecognizer()
            failRecognizer(RecognizerPolicy.describe(SpeechRecognizer.ERROR_CLIENT, isLocked()))
        }
    }

    private fun android.os.Bundle?.firstText(): String =
        this?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull { it.isNotBlank() }.orEmpty()

    /** The current recognition delivered its final callback. */
    private fun endRecognition() {
        recognizerActive = false
        finalizing = false
        main.removeCallbacks(finalizeTimeout)
    }

    private fun onRecognizerError(code: Int, stale: Boolean) {
        if (stale) {
            Log.d(TAG, "ignoring stale recognizer error $code")
            return
        }
        val wasFinalizing = finalizing
        val partial = lastPartial
        endRecognition()
        if (lastState != VoiceState.LISTENING) return
        // Released after speaking but the recognizer only had partial results: send those.
        if (wasFinalizing && partial.isNotBlank() && (RecognizerPolicy.isNoSpeech(code) || code == SpeechRecognizer.ERROR_CLIENT)) {
            controller.submitTranscript(partial)
            return
        }
        val outcome = RecognizerPolicy.onError(
            code,
            handsFree = controller.handsFree.value,
            intentional = false,
            finalizing = wasFinalizing,
            silentRetries = silentRetries,
            errorRetries = errorRetries,
            locked = isLocked(),
        )
        Log.i(TAG, "recognizer error $code -> $outcome")
        when (outcome) {
            RecognizerOutcome.Ignore -> {}
            RecognizerOutcome.StopQuietly -> controller.stop()
            is RecognizerOutcome.Retry -> {
                controller.setLevel(0f)
                if (outcome.recreate) {
                    destroyRecognizer()
                    errorRetries++
                    retryNeedsHandsFree = false
                } else {
                    silentRetries++
                    retryNeedsHandsFree = true
                }
                main.removeCallbacks(retryRecognizer)
                main.postDelayed(retryRecognizer, RecognizerPolicy.RETRY_DELAY_MS)
            }
            is RecognizerOutcome.Fail -> {
                if (outcome.recreate) destroyRecognizer()
                failRecognizer(outcome.message)
            }
        }
    }

    private fun failRecognizer(message: String) {
        controller.report(IllegalStateException(message))
        controller.stop()
    }

    /**
     * Android 10/11 make the default assistant's recognitionService the system default recognizer,
     * i.e. ours (a thin delegate). Bind a real recognizer explicitly there to avoid a pointless hop.
     */
    private fun createRecognizer(): SpeechRecognizer {
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.R) {
            val candidates = packageManager.queryIntentServices(Intent(RecognitionService.SERVICE_INTERFACE), 0)
                .map { it.serviceInfo.packageName to it.serviceInfo.name }
            RecognizerPicker.pick(candidates, packageName)?.let { (pkg, cls) ->
                return SpeechRecognizer.createSpeechRecognizer(this, ComponentName(pkg, cls))
            }
        }
        return SpeechRecognizer.createSpeechRecognizer(this)
    }

    /** Prefer a Bluetooth headset for the voice call path (API 31+). */
    private fun routeToHeadset(on: Boolean) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return
        val am = getSystemService(Context.AUDIO_SERVICE) as AudioManager
        runCatching {
            if (on) {
                am.availableCommunicationDevices.firstOrNull {
                    it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || it.type == AudioDeviceInfo.TYPE_BLE_HEADSET
                }?.let { am.setCommunicationDevice(it) }
            } else {
                am.clearCommunicationDevice()
            }
        }
    }

    private fun notification(s: VoiceState): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, AudioSessionService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE)
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_voice)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(s.label)
            .setContentIntent(open)
            .setOngoing(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            // State + Stop button are visible on the lock screen; transcript text never is.
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(0, getString(R.string.stop), stop)
            .build()
    }

    /**
     * Enters the foreground. Tries microphone|mediaPlayback first; if Android refuses the
     * microphone type (background start on 14+, missing RECORD_AUDIO) it falls back to
     * mediaPlayback so the start request is still honoured, and voice turns report a clear error.
     */
    private fun startInForeground(): Boolean {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.channel_name), NotificationManager.IMPORTANCE_LOW))
        val n = notification(lastState)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return runCatching { ServiceCompat.startForeground(this, NOTIFICATION_ID, n, 0) }.isSuccess.also { micAllowed = it }
        }
        val full = ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
        try {
            ServiceCompat.startForeground(this, NOTIFICATION_ID, n, full)
            micAllowed = true
            return true
        } catch (e: RuntimeException) {
            // SecurityException (mic while-in-use) or ForegroundServiceStartNotAllowedException.
            Log.w(TAG, "microphone FGS refused: ${e.message}")
        }
        micAllowed = false
        return try {
            ServiceCompat.startForeground(this, NOTIFICATION_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
            if (::controller.isInitialized && lastState == VoiceState.LISTENING) controller.reportMessage(VoiceController.FGS_BLOCKED)
            true
        } catch (e: RuntimeException) {
            Log.w(TAG, "foreground start refused: ${e.message}")
            if (::controller.isInitialized) {
                controller.reportMessage(VoiceController.FGS_BLOCKED)
                controller.stop()
            }
            false
        }
    }

    private fun updateNotification(s: VoiceState) {
        runCatching { getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(s)) }
    }

    companion object {
        const val ACTION_STOP = "org.voicecompanion.STOP"
        private const val TAG = "AudioSessionService"
        const val MIC_REQUIRED = "Microphone permission is required"
        private const val CHANNEL = "voice_session"
        private const val NOTIFICATION_ID = 42
    }
}
