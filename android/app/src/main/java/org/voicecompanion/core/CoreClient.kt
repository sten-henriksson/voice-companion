package org.voicecompanion.core

import kotlinx.serialization.builtins.ListSerializer
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/** Typed wrapper around the JSON command API. */
class CoreClient(val api: CoreApi) {

    fun command(cmd: String, build: (MutableMap<String, JsonElement>) -> Unit = {}): JsonElement {
        val args = mutableMapOf<String, JsonElement>("cmd" to JsonPrimitive(cmd))
        build(args)
        return parseReply(api.call(JsonObject(args).toString()))
    }

    fun listProfiles(): List<Profile> =
        CoreJson.decodeFromJsonElement(ListSerializer(Profile.serializer()), command("list_profiles"))

    fun activeProfile(): Profile? {
        val r = command("active_profile")
        return if (r is JsonObject) CoreJson.decodeFromJsonElement(Profile.serializer(), r) else null
    }

    fun newProfile(kind: BackendKind, name: String): Profile =
        CoreJson.decodeFromJsonElement(Profile.serializer(), command("new_profile") {
            it["backend_kind"] = JsonPrimitive(kind.id); it["name"] = JsonPrimitive(name)
        })

    fun upsertProfile(p: Profile) {
        command("upsert_profile") { it["profile"] = CoreJson.encodeToJsonElement(Profile.serializer(), p) }
    }

    fun deleteProfile(id: String) { command("delete_profile") { it["id"] = JsonPrimitive(id) } }
    fun setActiveProfile(id: String) { command("set_active_profile") { it["id"] = JsonPrimitive(id) } }

    fun setSecret(keyRef: String, value: String) {
        command("set_secret") { it["key_ref"] = JsonPrimitive(keyRef); it["value"] = JsonPrimitive(value) }
    }

    fun startSession(): SessionState = parseState(command("start_session"))
    fun state(): SessionState = parseState(command("state"))
    fun startListening() = command("start_listening")
    fun endOfSpeech() = command("end_of_speech")
    fun bargeIn() = command("barge_in")
    fun stop() = command("stop")
    fun setHandsFree(on: Boolean) = command("set_hands_free") { it["on"] = JsonPrimitive(on) }
    fun submitTranscript(text: String) = command("submit_transcript") { it["text"] = JsonPrimitive(text) }
    fun sendText(text: String) = command("send_text") { it["text"] = JsonPrimitive(text) }
    fun playbackIdle() = command("playback_idle")
    fun newChat() = command("new_chat")
    fun selectSession(id: String) = command("select_session") { it["id"] = JsonPrimitive(id) }
    fun networkChanged() = command("network_changed")
    fun syncSessions() = command("sync_sessions")
    fun syncMessages(sessionId: String) = command("sync_messages") { it["session_id"] = JsonPrimitive(sessionId) }
    fun deleteSession(id: String) = command("delete_session") { it["id"] = JsonPrimitive(id) }

    fun listSessions(): List<ChatSession> =
        CoreJson.decodeFromJsonElement(ListSerializer(ChatSession.serializer()), command("list_sessions"))

    fun messages(sessionId: String, limit: Int? = null): List<ChatMessage> =
        CoreJson.decodeFromJsonElement(ListSerializer(ChatMessage.serializer()), command("messages") {
            it["session_id"] = JsonPrimitive(sessionId)
            if (limit != null) it["limit"] = JsonPrimitive(limit)
        })

    data class SessionState(val state: VoiceState, val handsFree: Boolean, val sessionId: String?, val profileId: String?)

    private fun parseState(e: JsonElement): SessionState {
        val o = e.jsonObject
        return SessionState(
            VoiceState.of(o["state"]?.jsonPrimitive?.contentOrNull ?: "idle"),
            o["hands_free"]?.jsonPrimitive?.booleanOrNull ?: false,
            o["session_id"]?.jsonPrimitive?.contentOrNull,
            o["profile_id"]?.jsonPrimitive?.contentOrNull,
        )
    }
}
