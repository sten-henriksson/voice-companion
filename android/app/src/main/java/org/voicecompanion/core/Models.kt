package org.voicecompanion.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.longOrNull

val CoreJson = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
    explicitNulls = false
}

enum class BackendKind(val id: String, val label: String, val stateful: Boolean) {
    OPENCLAW("openclaw", "OpenClaw", true),
    HERMES("hermes", "Hermes", true),
    OPENAI_COMPAT("openai_compat", "OpenAI-compatible", false),
    ANTHROPIC("anthropic", "Anthropic", false),
    GEMINI("gemini", "Gemini", false);

    companion object {
        fun of(id: String) = entries.firstOrNull { it.id == id } ?: OPENAI_COMPAT
    }
}

val STT_PROVIDERS = listOf("on_device", "openai_whisper", "whisper_http")
val TTS_PROVIDERS = listOf("android", "openai", "elevenlabs", "piper_http")

@Serializable
data class Profile(
    val id: String,
    val name: String,
    @SerialName("backend_kind") val backendKind: String,
    @SerialName("base_url") val baseUrl: String,
    @SerialName("api_key_ref") val apiKeyRef: String = "",
    val model: String = "",
    @SerialName("system_prompt") val systemPrompt: String? = null,
    @SerialName("stt_provider") val sttProvider: String = "on_device",
    @SerialName("stt_base_url") val sttBaseUrl: String? = null,
    @SerialName("stt_key_ref") val sttKeyRef: String? = null,
    @SerialName("tts_provider") val ttsProvider: String = "android",
    @SerialName("tts_base_url") val ttsBaseUrl: String? = null,
    @SerialName("tts_key_ref") val ttsKeyRef: String? = null,
    @SerialName("voice_id") val voiceId: String = "",
    @SerialName("default_session_id") val defaultSessionId: String? = null,
) {
    val kind: BackendKind get() = BackendKind.of(backendKind)

    /** Client-side checks mirrored from the Rust core, for instant form feedback. */
    fun validate(): List<String> {
        val errors = mutableListOf<String>()
        if (name.isBlank()) errors += "Name is required"
        if (!(baseUrl.startsWith("http://") || baseUrl.startsWith("https://"))) errors += "Base URL must start with http:// or https://"
        if (sttProvider == "whisper_http" && sttBaseUrl.isNullOrBlank()) errors += "Whisper HTTP needs an STT URL"
        if (ttsProvider == "piper_http" && ttsBaseUrl.isNullOrBlank()) errors += "Piper needs a TTS URL"
        if (ttsProvider == "elevenlabs" && voiceId.isBlank()) errors += "ElevenLabs needs a voice id"
        return errors
    }
}

@Serializable
data class ChatSession(
    val id: String,
    @SerialName("profile_id") val profileId: String,
    @SerialName("remote_id") val remoteId: String? = null,
    val title: String = "",
    @SerialName("created_at") val createdAt: Long = 0,
    @SerialName("updated_at") val updatedAt: Long = 0,
)

@Serializable
data class ChatMessage(
    val id: String,
    @SerialName("session_id") val sessionId: String,
    val role: String,
    val content: String,
    @SerialName("created_at") val createdAt: Long = 0,
    val interrupted: Boolean = false,
)

enum class VoiceState(val id: String, val label: String) {
    IDLE("idle", "Tap to talk"),
    LISTENING("listening", "Listening…"),
    TRANSCRIBING("transcribing", "Transcribing…"),
    THINKING("thinking", "Thinking…"),
    SPEAKING("speaking", "Speaking");

    val busy: Boolean get() = this == TRANSCRIBING || this == THINKING || this == SPEAKING

    companion object {
        fun of(id: String) = entries.firstOrNull { it.id == id } ?: IDLE
    }
}

/** Events emitted by the Rust pipeline (see `pipeline::Event`). */
sealed interface CoreEvent {
    data class State(val state: VoiceState, val turn: Long) : CoreEvent
    data class Transcript(val turn: Long, val text: String) : CoreEvent
    data class AssistantDelta(val turn: Long, val text: String) : CoreEvent
    data class Sentence(val turn: Long, val text: String) : CoreEvent
    data class AudioReady(val turn: Long) : CoreEvent
    data class TurnComplete(val turn: Long, val sessionId: String, val interrupted: Boolean) : CoreEvent
    data object FlushAudio : CoreEvent
    data class Error(val message: String) : CoreEvent
    data class Unknown(val raw: String) : CoreEvent

    companion object {
        fun parse(raw: String): CoreEvent {
            val o = runCatching { CoreJson.parseToJsonElement(raw).jsonObject }.getOrNull() ?: return Unknown(raw)
            fun s(k: String) = o[k]?.jsonPrimitive?.contentOrNull ?: ""
            fun l(k: String) = o[k]?.jsonPrimitive?.longOrNull ?: 0L
            return when (s("type")) {
                "state" -> State(VoiceState.of(s("state")), l("turn"))
                "transcript" -> Transcript(l("turn"), s("text"))
                "assistant_delta" -> AssistantDelta(l("turn"), s("text"))
                "sentence" -> Sentence(l("turn"), s("text"))
                "audio_ready" -> AudioReady(l("turn"))
                "turn_complete" -> TurnComplete(l("turn"), s("session_id"), o["interrupted"]?.jsonPrimitive?.booleanOrNull ?: false)
                "flush_audio" -> FlushAudio
                "error" -> Error(s("message"))
                else -> Unknown(raw)
            }
        }
    }
}

/** Parsed audio frame header. */
data class AudioHeader(
    val turn: Long,
    val seq: Int,
    val text: String,
    val kind: String,
    val sampleRate: Int,
    val mime: String,
    val speak: String,
    val voiceId: String,
) {
    companion object {
        fun parse(raw: String): AudioHeader {
            val o = CoreJson.parseToJsonElement(raw).jsonObject
            fun s(k: String) = o[k]?.jsonPrimitive?.contentOrNull ?: ""
            return AudioHeader(
                turn = o["turn"]?.jsonPrimitive?.longOrNull ?: 0,
                seq = o["seq"]?.jsonPrimitive?.intOrNull ?: 0,
                text = s("text"),
                kind = s("kind"),
                sampleRate = o["sample_rate"]?.jsonPrimitive?.intOrNull ?: 0,
                mime = s("mime"),
                speak = s("speak"),
                voiceId = s("voice_id"),
            )
        }
    }
}

class CoreException(message: String) : RuntimeException(message)

/** Parses a `{"ok":..,"result":..}` reply, throwing [CoreException] on errors. */
fun parseReply(raw: String): JsonElement {
    val o: JsonObject = CoreJson.parseToJsonElement(raw).jsonObject
    val ok = o["ok"]?.jsonPrimitive?.booleanOrNull ?: false
    if (!ok) throw CoreException(o["error"]?.jsonPrimitive?.contentOrNull ?: "unknown error")
    return o["result"] ?: kotlinx.serialization.json.JsonNull
}
