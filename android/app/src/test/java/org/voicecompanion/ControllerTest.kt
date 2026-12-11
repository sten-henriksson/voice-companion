package org.voicecompanion

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.voicecompanion.core.AudioFrame
import org.voicecompanion.core.BackendKind
import org.voicecompanion.core.CoreApi
import org.voicecompanion.core.CoreClient
import org.voicecompanion.core.CoreEvent
import org.voicecompanion.core.Profile
import org.voicecompanion.core.VoiceState

/** Records commands; answers with canned JSON. */
class FakeCore : CoreApi {
    val calls = mutableListOf<String>()
    val profiles = mutableListOf<String>()
    override fun call(json: String): String {
        calls += json
        return when {
            json.contains("\"list_profiles\"") -> """{"ok":true,"result":[${profiles.joinToString(",")}]}"""
            json.contains("\"active_profile\"") -> """{"ok":true,"result":${profiles.firstOrNull() ?: "null"}}"""
            json.contains("\"new_profile\"") -> """{"ok":true,"result":{"id":"new1","name":"Hermes","backend_kind":"hermes","base_url":"http://127.0.0.1:8642","stt_provider":"on_device","tts_provider":"android"}}"""
            json.contains("\"upsert_profile\"") -> {
                val start = json.indexOf("\"profile\":") + 10
                profiles += json.substring(start, json.length - 1)
                """{"ok":true,"result":null}"""
            }
            json.contains("\"start_session\"") || json.contains("\"state\"") ->
                """{"ok":true,"result":{"state":"idle","turn":0,"hands_free":false,"session_id":null,"profile_id":"new1"}}"""
            json.contains("\"start_listening\"") -> """{"ok":false,"error":"boom"}"""
            else -> """{"ok":true,"result":true}"""
        }
    }
    override fun pushAudio(pcm: ShortArray, len: Int) {}
    override fun pollEvent(timeoutMs: Int): String? { Thread.sleep(timeoutMs.toLong()); return null }
    override fun nextAudio(timeoutMs: Int): AudioFrame? = null
    override fun close() {}
}

class ControllerTest {
    private fun controller(fake: FakeCore = FakeCore()) = VoiceController(android.app.Application(), CoreClient(fake), secrets = null)

    @Test
    fun liveTranscriptAccumulatesDeltasPerTurn() {
        val c = controller()
        c.handle(CoreEvent.State(VoiceState.THINKING, 1))
        c.handle(CoreEvent.Transcript(1, "what's up"))
        c.handle(CoreEvent.AssistantDelta(1, "Not "))
        c.handle(CoreEvent.AssistantDelta(1, "much."))
        c.handle(CoreEvent.Transcript(2, "tell me more"))
        c.handle(CoreEvent.AssistantDelta(2, "Well"))
        c.handle(CoreEvent.TurnComplete(2, "s", interrupted = true))
        val t = c.transcript.value
        assertEquals(4, t.size)
        assertEquals("Not much.", t[1].text)
        assertTrue(t[3].interrupted)
        assertEquals(VoiceState.THINKING, c.state.value)
    }

    @Test
    fun errorsSurfaceInState() {
        val c = controller()
        c.handle(CoreEvent.Error("no route"))
        assertEquals("no route", c.error.value)
        c.clearError()
        assertEquals(null, c.error.value)
    }

    @Test
    fun saveProfileStoresSecretRefAndActivates() {
        val fake = FakeCore()
        val c = controller(fake)
        val p = c.newProfile(BackendKind.HERMES)
        c.saveProfile(p.copy(name = "My Hermes"), apiKey = "sk-secret", sttKey = null, ttsKey = null)
        val setSecret = fake.calls.first { it.contains("set_secret") }
        assertTrue(setSecret.contains("vc_backend_new1"))
        val upsert = fake.calls.first { it.contains("upsert_profile") }
        assertTrue(upsert.contains("\"api_key_ref\":\"vc_backend_new1\""))
        assertTrue("secret value must not be stored in the profile", !upsert.contains("sk-secret"))
        assertTrue(fake.calls.any { it.contains("set_active_profile") })
        assertEquals("My Hermes", c.profiles.value.single().name)
    }

    @Test
    fun talkWithoutProfileFailsCleanly() {
        val c = controller()
        assertTrue(!c.hasProfile)
        assertTrue(!c.talk())
        assertEquals("Add a profile first", c.error.value)
    }

    @Test
    fun coreErrorsAreReported() {
        val fake = FakeCore()
        val c = controller(fake)
        c.saveProfile(Profile("new1", "x", "hermes", "http://h"), null, null, null)
        c.ensureSession()
        c.core.runCatching { startListening() }.onFailure { c.report(it) }
        assertEquals("boom", c.error.value)
    }
}
