package org.voicecompanion

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.voicecompanion.core.AudioHeader
import org.voicecompanion.core.BackendKind
import org.voicecompanion.core.CoreEvent
import org.voicecompanion.core.CoreException
import org.voicecompanion.core.CoreJson
import org.voicecompanion.core.Profile
import org.voicecompanion.core.VoiceState
import org.voicecompanion.core.parseReply

class ModelsTest {
    @Test
    fun parsesAllEventTypes() {
        assertEquals(CoreEvent.State(VoiceState.SPEAKING, 3), CoreEvent.parse("""{"type":"state","state":"speaking","turn":3}"""))
        assertEquals(CoreEvent.Transcript(1, "hi"), CoreEvent.parse("""{"type":"transcript","turn":1,"text":"hi"}"""))
        assertEquals(CoreEvent.AssistantDelta(1, "He"), CoreEvent.parse("""{"type":"assistant_delta","turn":1,"text":"He"}"""))
        assertEquals(CoreEvent.Sentence(1, "Hello."), CoreEvent.parse("""{"type":"sentence","turn":1,"text":"Hello."}"""))
        assertEquals(CoreEvent.AudioReady(2), CoreEvent.parse("""{"type":"audio_ready","turn":2}"""))
        assertEquals(CoreEvent.TurnComplete(2, "s1", true), CoreEvent.parse("""{"type":"turn_complete","turn":2,"session_id":"s1","interrupted":true}"""))
        assertEquals(CoreEvent.FlushAudio, CoreEvent.parse("""{"type":"flush_audio"}"""))
        assertEquals(CoreEvent.Error("boom"), CoreEvent.parse("""{"type":"error","message":"boom"}"""))
        assertTrue(CoreEvent.parse("garbage") is CoreEvent.Unknown)
        assertTrue(CoreEvent.parse("""{"type":"future_thing"}""") is CoreEvent.Unknown)
    }

    @Test
    fun parsesAudioHeaders() {
        val pcm = AudioHeader.parse("""{"turn":1,"seq":0,"text":"Hi.","kind":"pcm16","sample_rate":24000}""")
        assertEquals("pcm16", pcm.kind)
        assertEquals(24000, pcm.sampleRate)
        val tts = AudioHeader.parse("""{"turn":1,"seq":1,"text":"Hi.","kind":"platform_tts","speak":"Hi.","voice_id":"en-GB"}""")
        assertEquals("Hi.", tts.speak)
        assertEquals("en-GB", tts.voiceId)
    }

    @Test
    fun profileJsonMatchesRustSchema() {
        val raw = """{"id":"p1","name":"Home","backend_kind":"openclaw","base_url":"http://gw:18789","api_key_ref":"vc_backend_p1",
            "model":"openclaw/default","system_prompt":null,"stt_provider":"on_device","stt_base_url":null,"stt_key_ref":null,
            "tts_provider":"android","tts_base_url":null,"tts_key_ref":null,"voice_id":"","default_session_id":null}"""
        val p = CoreJson.decodeFromString(Profile.serializer(), raw)
        assertEquals(BackendKind.OPENCLAW, p.kind)
        assertTrue(p.kind.stateful)
        val back = CoreJson.encodeToString(Profile.serializer(), p)
        assertTrue(back.contains("\"backend_kind\":\"openclaw\""))
        assertTrue(back.contains("\"api_key_ref\":\"vc_backend_p1\""))
    }

    @Test
    fun profileValidation() {
        val ok = Profile(id = "1", name = "x", backendKind = "openai_compat", baseUrl = "https://api.openai.com/v1")
        assertTrue(ok.validate().isEmpty())
        assertEquals(1, ok.copy(baseUrl = "api.openai.com").validate().size)
        assertEquals(1, ok.copy(ttsProvider = "elevenlabs").validate().size)
        assertEquals(1, ok.copy(sttProvider = "whisper_http").validate().size)
        assertEquals(2, ok.copy(name = " ", ttsProvider = "piper_http").validate().size)
    }

    @Test
    fun replyParsing() {
        assertEquals("true", parseReply("""{"ok":true,"result":true}""").toString())
        try {
            parseReply("""{"ok":false,"error":"missing secret for key reference 'x'"}""")
            fail()
        } catch (e: CoreException) {
            assertTrue(e.message!!.contains("missing secret"))
        }
    }

    @Test
    fun voiceStateBusy() {
        assertFalse(VoiceState.IDLE.busy)
        assertFalse(VoiceState.LISTENING.busy)
        assertTrue(VoiceState.THINKING.busy)
        assertEquals(VoiceState.IDLE, VoiceState.of("nonsense"))
    }
}
