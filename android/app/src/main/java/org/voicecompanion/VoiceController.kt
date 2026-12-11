package org.voicecompanion

import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.core.content.ContextCompat
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.voicecompanion.audio.AudioSessionService
import org.voicecompanion.core.BackendKind
import org.voicecompanion.core.ChatMessage
import org.voicecompanion.core.ChatSession
import org.voicecompanion.core.CoreClient
import org.voicecompanion.core.CoreEvent
import org.voicecompanion.core.Profile
import org.voicecompanion.core.VoiceCore
import org.voicecompanion.core.VoiceState
import org.voicecompanion.secrets.KeystoreSecrets
import java.util.concurrent.CopyOnWriteArrayList

data class TranscriptLine(val turn: Long, val fromUser: Boolean, val text: String, val interrupted: Boolean = false)

/**
 * App-wide state holder: owns the Rust core, pumps its events into StateFlows for the UI and
 * forwards them to the audio service. All heavy lifting lives in Rust.
 */
class VoiceController(private val context: Context, val core: CoreClient, private val secrets: KeystoreSecrets?) {

    private val _state = MutableStateFlow(VoiceState.IDLE)
    val state: StateFlow<VoiceState> = _state.asStateFlow()
    private val _handsFree = MutableStateFlow(false)
    val handsFree: StateFlow<Boolean> = _handsFree.asStateFlow()
    private val _transcript = MutableStateFlow<List<TranscriptLine>>(emptyList())
    val transcript: StateFlow<List<TranscriptLine>> = _transcript.asStateFlow()
    private val _profiles = MutableStateFlow<List<Profile>>(emptyList())
    val profiles: StateFlow<List<Profile>> = _profiles.asStateFlow()
    private val _active = MutableStateFlow<Profile?>(null)
    val active: StateFlow<Profile?> = _active.asStateFlow()
    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()
    private val _online = MutableStateFlow(true)
    val online: StateFlow<Boolean> = _online.asStateFlow()
    private val _level = MutableStateFlow(0f)
    val level: StateFlow<Float> = _level.asStateFlow()

    private val listeners = CopyOnWriteArrayList<(CoreEvent) -> Unit>()
    @Volatile private var pump: Thread? = null
    @Volatile private var sessionStarted = false

    fun addListener(l: (CoreEvent) -> Unit) = listeners.add(l)
    fun removeListener(l: (CoreEvent) -> Unit) = listeners.remove(l)

    fun refreshProfiles() {
        runCatching {
            _profiles.value = core.listProfiles()
            _active.value = core.activeProfile()
        }.onFailure { report(it) }
    }

    fun report(t: Throwable) {
        Log.w(TAG, "core error: ${t.message}")
        _error.value = t.message
    }

    fun clearError() { _error.value = null }
    fun setOnline(on: Boolean) { _online.value = on }
    fun setLevel(l: Float) { _level.value = l }

    /** Pushes the active profile's decrypted keys into the core, then (re)starts the voice session. */
    fun ensureSession(): Boolean {
        val p = _active.value ?: core.activeProfile() ?: run {
            _error.value = "Add a profile first"
            return false
        }
        return runCatching {
            loadSecrets(p)
            val st = core.startSession()
            _state.value = st.state
            core.setHandsFree(_handsFree.value)
            sessionStarted = true
            startPump()
            loadCurrentTranscript(st.sessionId)
            true
        }.getOrElse { report(it); false }
    }

    private fun loadSecrets(p: Profile) {
        val s = secrets ?: return
        listOfNotNull(p.apiKeyRef, p.sttKeyRef, p.ttsKeyRef).filter { it.isNotBlank() }.forEach { ref ->
            s.get(ref)?.let { core.setSecret(ref, it) }
        }
    }

    private fun startPump() {
        if (pump?.isAlive == true) return
        pump = Thread({
            while (sessionStarted) {
                val raw = runCatching { core.api.pollEvent(250) }.getOrNull() ?: continue
                val ev = CoreEvent.parse(raw)
                handle(ev)
                listeners.forEach { runCatching { it(ev) } }
            }
        }, "vc-events").apply { isDaemon = true; start() }
    }

    /** Applies an event to the UI state (pure; unit-tested). */
    fun handle(ev: CoreEvent) {
        when (ev) {
            is CoreEvent.State -> _state.value = ev.state
            is CoreEvent.Transcript -> _transcript.update { it + TranscriptLine(ev.turn, true, ev.text) }
            is CoreEvent.AssistantDelta -> _transcript.update { lines ->
                val last = lines.lastOrNull()
                if (last != null && !last.fromUser && last.turn == ev.turn) lines.dropLast(1) + last.copy(text = last.text + ev.text)
                else lines + TranscriptLine(ev.turn, false, ev.text)
            }
            is CoreEvent.TurnComplete -> if (ev.interrupted) _transcript.update { lines ->
                lines.map { if (!it.fromUser && it.turn == ev.turn) it.copy(interrupted = true) else it }
            }
            is CoreEvent.Error -> _error.value = ev.message
            else -> {}
        }
    }

    private fun loadCurrentTranscript(sessionId: String?) {
        if (sessionId == null) return
        runCatching {
            _transcript.value = core.messages(sessionId, 50).map { TranscriptLine(-1, it.role == "user", it.content, it.interrupted) }
        }
    }

    // ---- user actions -------------------------------------------------------------------

    /**
     * Push-to-talk press / headset button / orb tap / assistant invocation. Returns false when the
     * turn could not start (no profile, or Android refused the microphone foreground service).
     */
    fun talk(): Boolean {
        if (!sessionStarted && !ensureSession()) return false
        if (!startService()) return false
        return runCatching { core.startListening() }.onFailure { report(it) }.isSuccess
    }

    val hasProfile: Boolean get() = _active.value != null

    fun reportMessage(message: String) {
        Log.w(TAG, message)
        _error.value = message
    }

    /** The active profile transcribes with Android's SpeechRecognizer instead of raw mic PCM. */
    val usesOnDeviceStt: Boolean get() = _active.value?.sttProvider == ON_DEVICE_STT

    /**
     * Set by AudioSessionService: finalizes the running SpeechRecognizer (stopListening → onResults).
     * Returns false when no recognizer is running.
     */
    @Volatile var onDeviceEndOfSpeech: (() -> Boolean)? = null

    /**
     * Push-to-talk release. Raw-mic STT flushes the core's VAD endpointer. With on-device STT that
     * buffer is always empty (the recognizer owns the mic), so flushing it would end the turn as
     * "nothing said" and cancel the recognizer — throwing away what the user just said. Instead the
     * recognizer is asked to finalize and its result arrives through [submitTranscript].
     */
    fun release() {
        if (usesOnDeviceStt) {
            if (_state.value != VoiceState.LISTENING) return
            val finalizing = onDeviceEndOfSpeech?.invoke() ?: false
            if (!finalizing) stop()
            return
        }
        runCatching { core.endOfSpeech() }.onFailure { report(it) }
    }

    fun bargeIn() = runCatching { core.bargeIn() }.onFailure { report(it) }

    fun stop() = runCatching { if (sessionStarted) core.stop() }.onFailure { report(it) }

    /** Headset button: talk when idle, interrupt when busy, stop listening otherwise. */
    fun toggle() {
        when (_state.value) {
            VoiceState.IDLE -> talk()
            VoiceState.LISTENING -> if (_handsFree.value) stop() else release()
            else -> bargeIn()
        }
    }

    fun setHandsFree(on: Boolean) {
        _handsFree.value = on
        if (sessionStarted) runCatching { core.setHandsFree(on) }
        if (on) talk()
    }

    fun sendText(text: String) {
        if (text.isBlank()) return
        if (!sessionStarted && !ensureSession()) return
        startService()
        runCatching { core.sendText(text) }.onFailure { report(it) }
    }

    fun submitTranscript(text: String) = runCatching { core.submitTranscript(text) }.onFailure { report(it) }

    fun selectProfile(id: String) {
        runCatching {
            core.setActiveProfile(id)
            refreshProfiles()
            _active.value?.let { loadSecrets(it) }
            _transcript.value = emptyList()
            if (sessionStarted) ensureSession()
        }.onFailure { report(it) }
    }

    fun saveProfile(p: Profile, apiKey: String?, sttKey: String?, ttsKey: String?) {
        runCatching {
            var profile = p
            fun store(slot: String, value: String?, current: String?): String? {
                if (value.isNullOrBlank()) return current
                val alias = current?.takeIf { it.isNotBlank() } ?: KeystoreSecrets.aliasFor(p.id, slot)
                secrets?.put(alias, value)
                core.setSecret(alias, value)
                return alias
            }
            profile = profile.copy(
                apiKeyRef = store("backend", apiKey, profile.apiKeyRef) ?: "",
                sttKeyRef = store("stt", sttKey, profile.sttKeyRef),
                ttsKeyRef = store("tts", ttsKey, profile.ttsKeyRef),
            )
            core.upsertProfile(profile)
            if (_active.value == null) core.setActiveProfile(profile.id)
            refreshProfiles()
        }.onFailure { report(it) }
    }

    fun deleteProfile(p: Profile) {
        runCatching {
            listOfNotNull(p.apiKeyRef, p.sttKeyRef, p.ttsKeyRef).filter { it.isNotBlank() }.forEach { secrets?.remove(it) }
            core.deleteProfile(p.id)
            refreshProfiles()
        }.onFailure { report(it) }
    }

    fun newProfile(kind: BackendKind): Profile = core.newProfile(kind, kind.label)

    fun sessions(): List<ChatSession> = runCatching { core.listSessions() }.getOrElse { report(it); emptyList() }
    fun messages(sessionId: String): List<ChatMessage> = runCatching { core.messages(sessionId) }.getOrElse { report(it); emptyList() }

    fun syncHistory() {
        Thread {
            runCatching { core.syncSessions() }.onFailure { report(it) }
        }.start()
    }

    fun openSession(id: String) {
        if (!sessionStarted && !ensureSession()) return
        runCatching {
            core.selectSession(id)
            if (_active.value?.kind?.stateful == true) runCatching { core.syncMessages(id) }
            loadCurrentTranscript(id)
        }.onFailure { report(it) }
    }

    fun newChat() {
        runCatching { if (sessionStarted) core.newChat() }
        _transcript.value = emptyList()
    }

    fun networkChanged() = runCatching { if (sessionStarted) core.networkChanged() }

    /**
     * Starts the microphone/media foreground service. Android 12+ refuses this from the background
     * (ForegroundServiceStartNotAllowedException is an IllegalStateException; Android 14+ may throw
     * SecurityException for the microphone type) — surface that instead of crashing.
     */
    private fun startService(): Boolean = try {
        ContextCompat.startForegroundService(context, Intent(context, AudioSessionService::class.java))
        true
    } catch (e: IllegalStateException) {
        reportMessage(FGS_BLOCKED)
        false
    } catch (e: SecurityException) {
        reportMessage(FGS_BLOCKED)
        false
    }

    companion object {
        private const val TAG = "VoiceController"
        const val ON_DEVICE_STT = "on_device"
        const val FGS_BLOCKED = "Android blocked the microphone while Voice Companion was in the background. Open the app or invoke it as your assistant."
        @Volatile private var instance: VoiceController? = null

        fun get(context: Context): VoiceController = instance ?: synchronized(this) {
            instance ?: run {
                val app = context.applicationContext
                val core = VoiceCore.open(app.getDatabasePath("voice-companion.db").apply { parentFile?.mkdirs() }.absolutePath)
                VoiceController(app, CoreClient(core), KeystoreSecrets(app)).also {
                    it.refreshProfiles()
                    instance = it
                }
            }
        }
    }
}
