package org.voicecompanion.audio

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.support.v4.media.session.MediaSessionCompat
import android.support.v4.media.session.PlaybackStateCompat
import android.view.KeyEvent
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import org.voicecompanion.MainActivity
import org.voicecompanion.R
import org.voicecompanion.VoiceController
import org.voicecompanion.core.CoreEvent
import org.voicecompanion.core.VoiceState

/**
 * Foreground service (microphone + mediaPlayback) that keeps a voice session alive with the
 * screen locked: mic capture, gapless playback, chimes, audio focus, Bluetooth headset routing
 * and buttons (MediaSession), on-device recognition and network handoff.
 */
class AudioSessionService : Service() {
    private lateinit var controller: VoiceController
    private lateinit var mic: MicCapture
    private lateinit var player: AudioPlayer
    private lateinit var chimes: ChimePlayer
    private lateinit var focus: AudioFocus
    private lateinit var network: NetworkMonitor
    private lateinit var mediaSession: MediaSessionCompat
    private var recognizer: SpeechRecognizer? = null
    private val main = Handler(Looper.getMainLooper())
    private var lastState = VoiceState.IDLE
    private val listener: (CoreEvent) -> Unit = { ev -> main.post { onEvent(ev) } }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        controller = VoiceController.get(this)
        startInForeground()
        mic = MicCapture { pcm, n ->
            controller.core.api.pushAudio(pcm, n)
            controller.setLevel(Pcm.level(pcm, n))
        }
        player = AudioPlayer(this, controller.core.api) { runCatching { controller.core.playbackIdle() } }
        player.start()
        chimes = ChimePlayer()
        focus = AudioFocus(this) { main.post { controller.stop() } }
        network = NetworkMonitor(this) { online, changed ->
            controller.setOnline(online)
            if (online && changed) controller.networkChanged()
        }
        network.start()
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
        routeToHeadset(true)
        // The session may already be listening (service start races the first event).
        onState(controller.state.value)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            controller.stop()
            stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        controller.removeListener(listener)
        mic.stop()
        player.stop()
        chimes.release()
        focus.release()
        network.stop()
        recognizer?.destroy()
        mediaSession.release()
        routeToHeadset(false)
        super.onDestroy()
    }

    private fun usesOnDeviceStt() = controller.active.value?.sttProvider == "on_device"

    private fun onEvent(ev: CoreEvent) {
        when (ev) {
            is CoreEvent.FlushAudio -> player.flush()
            is CoreEvent.State -> onState(ev.state)
            is CoreEvent.Error -> chimes.playError()
            else -> {}
        }
    }

    private fun onState(s: VoiceState) {
        val prev = lastState
        lastState = s
        mediaSession.setPlaybackState(
            PlaybackStateCompat.Builder()
                .setActions(PlaybackStateCompat.ACTION_PLAY_PAUSE or PlaybackStateCompat.ACTION_STOP)
                .setState(if (s == VoiceState.IDLE) PlaybackStateCompat.STATE_PAUSED else PlaybackStateCompat.STATE_PLAYING, 0, 1f)
                .build()
        )
        when (s) {
            VoiceState.LISTENING -> {
                focus.acquire()
                if (prev != VoiceState.LISTENING) chimes.playStart()
                if (usesOnDeviceStt()) {
                    mic.stop()
                    startRecognizer()
                } else {
                    mic.start()
                }
            }
            VoiceState.TRANSCRIBING -> if (prev == VoiceState.LISTENING) chimes.playStop()
            VoiceState.THINKING, VoiceState.SPEAKING -> {
                focus.acquire()
                // Raw-audio STT keeps the mic open for voice barge-in (AEC on VOICE_COMMUNICATION).
                if (!usesOnDeviceStt() && controller.handsFree.value) mic.start() else mic.stop()
            }
            VoiceState.IDLE -> {
                mic.stop()
                recognizer?.cancel()
                controller.setLevel(0f)
                if (prev == VoiceState.LISTENING) chimes.playStop()
                focus.release()
            }
        }
        updateNotification(s)
    }

    private fun startRecognizer() {
        if (!SpeechRecognizer.isRecognitionAvailable(this)) {
            controller.report(IllegalStateException("On-device speech recognition is not available"))
            controller.stop()
            return
        }
        val r = recognizer ?: SpeechRecognizer.createSpeechRecognizer(this).also { recognizer = it }
        r.setRecognitionListener(object : RecognitionListener {
            override fun onReadyForSpeech(params: android.os.Bundle?) {}
            override fun onBeginningOfSpeech() {}
            override fun onRmsChanged(rmsdB: Float) = controller.setLevel(((rmsdB + 2f) / 12f).coerceIn(0f, 1f))
            override fun onBufferReceived(buffer: ByteArray?) {}
            override fun onEndOfSpeech() {}
            override fun onError(error: Int) = controller.submitTranscript("").let {}
            override fun onResults(results: android.os.Bundle?) {
                val text = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull() ?: ""
                controller.submitTranscript(text)
            }
            override fun onPartialResults(partialResults: android.os.Bundle?) {}
            override fun onEvent(eventType: Int, params: android.os.Bundle?) {}
        })
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
        }
        r.startListening(intent)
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
            .addAction(0, getString(R.string.stop), stop)
            .build()
    }

    private fun startInForeground() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.channel_name), NotificationManager.IMPORTANCE_LOW))
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R)
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0
        ServiceCompat.startForeground(this, NOTIFICATION_ID, notification(VoiceState.IDLE), type)
    }

    private fun updateNotification(s: VoiceState) {
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(s))
    }

    companion object {
        const val ACTION_STOP = "org.voicecompanion.STOP"
        private const val CHANNEL = "voice_session"
        private const val NOTIFICATION_ID = 42
    }
}
