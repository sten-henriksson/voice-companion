package org.voicecompanion

import android.media.AudioManager
import android.speech.SpeechRecognizer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.voicecompanion.audio.AudioFocus
import org.voicecompanion.audio.RecognizerOutcome
import org.voicecompanion.audio.RecognizerPolicy
import org.voicecompanion.core.CoreClient
import org.voicecompanion.core.CoreEvent
import org.voicecompanion.core.Profile
import org.voicecompanion.core.VoiceState
import org.voicecompanion.ui.PushToTalk

/** Push-to-talk release routing: on-device STT must finalize the recognizer, never flush the core VAD. */
class SttReleaseRoutingTest {
    private fun controllerWith(stt: String): Pair<VoiceController, FakeCore> {
        val fake = FakeCore()
        val c = VoiceController(android.app.Application(), CoreClient(fake), secrets = null)
        c.saveProfile(Profile("p1", "Test", "hermes", "http://h", sttProvider = stt), null, null, null)
        c.handle(CoreEvent.State(VoiceState.LISTENING, 1))
        fake.calls.clear()
        return c to fake
    }

    @Test
    fun onDeviceReleaseFinalizesRecognizerInsteadOfEndOfSpeech() {
        val (c, fake) = controllerWith("on_device")
        assertTrue(c.usesOnDeviceStt)
        var finalized = 0
        c.onDeviceEndOfSpeech = { finalized++; true }
        c.release()
        assertEquals(1, finalized)
        assertFalse("must not flush the (empty) core endpointer", fake.calls.any { it.contains("end_of_speech") })
        assertFalse("must not cancel the turn while the recognizer finalizes", fake.calls.any { it.contains("\"stop\"") })
    }

    @Test
    fun onDeviceReleaseWithoutRunningRecognizerStopsCleanly() {
        val (c, fake) = controllerWith("on_device")
        c.onDeviceEndOfSpeech = { false }
        c.release()
        assertFalse(fake.calls.any { it.contains("end_of_speech") })
        // Session not started in this fake, so stop() is a no-op on the core; it must not throw either.
        assertNull(c.error.value)
    }

    @Test
    fun onDeviceReleaseIgnoredWhenNotListening() {
        val (c, fake) = controllerWith("on_device")
        c.handle(CoreEvent.State(VoiceState.THINKING, 1))
        var finalized = 0
        c.onDeviceEndOfSpeech = { finalized++; true }
        c.release()
        assertEquals(0, finalized)
        assertTrue(fake.calls.isEmpty())
    }

    @Test
    fun rawMicReleaseStillFlushesCoreEndpointer() {
        for (stt in listOf("openai_whisper", "whisper_http")) {
            val (c, fake) = controllerWith(stt)
            assertFalse(c.usesOnDeviceStt)
            var finalized = 0
            c.onDeviceEndOfSpeech = { finalized++; true }
            c.release()
            assertEquals(0, finalized)
            assertTrue("$stt release must call end_of_speech", fake.calls.any { it.contains("end_of_speech") })
        }
    }
}

class RecognizerPolicyTest {
    private fun outcome(code: Int, handsFree: Boolean = false, intentional: Boolean = false, finalizing: Boolean = false, silent: Int = 0, errors: Int = 0) =
        RecognizerPolicy.onError(code, handsFree, intentional, finalizing, silent, errors)

    @Test
    fun intentionalCancelIsIgnored() {
        assertEquals(RecognizerOutcome.Ignore, outcome(SpeechRecognizer.ERROR_CLIENT, intentional = true))
        assertEquals(RecognizerOutcome.Ignore, outcome(SpeechRecognizer.ERROR_NO_MATCH, handsFree = true, intentional = true))
    }

    @Test
    fun silenceInPushToTalkStopsQuietly() {
        assertEquals(RecognizerOutcome.StopQuietly, outcome(SpeechRecognizer.ERROR_NO_MATCH))
        assertEquals(RecognizerOutcome.StopQuietly, outcome(SpeechRecognizer.ERROR_SPEECH_TIMEOUT))
        assertEquals(RecognizerOutcome.StopQuietly, outcome(SpeechRecognizer.ERROR_NO_MATCH, handsFree = true, finalizing = true))
        assertEquals(RecognizerOutcome.StopQuietly, outcome(SpeechRecognizer.ERROR_CLIENT, finalizing = true))
    }

    @Test
    fun handsFreeSilenceRetriesWithDelayAndIsCapped() {
        assertTrue(RecognizerPolicy.RETRY_DELAY_MS >= 500)
        assertEquals(RecognizerOutcome.Retry(recreate = false), outcome(SpeechRecognizer.ERROR_SPEECH_TIMEOUT, handsFree = true))
        val capped = outcome(SpeechRecognizer.ERROR_NO_MATCH, handsFree = true, silent = RecognizerPolicy.MAX_SILENT_RETRIES)
        assertTrue(capped is RecognizerOutcome.Fail)
    }

    @Test
    fun busyAndClientGetOneRecoveryWithFreshRecognizerThenFail() {
        for (code in listOf(SpeechRecognizer.ERROR_RECOGNIZER_BUSY, SpeechRecognizer.ERROR_CLIENT)) {
            assertEquals(RecognizerOutcome.Retry(recreate = true), outcome(code))
            val second = outcome(code, errors = RecognizerPolicy.MAX_ERROR_RETRIES)
            assertTrue(second is RecognizerOutcome.Fail && second.recreate)
        }
    }

    @Test
    fun realErrorsFailWithReadableMessageAndNeverRetry() {
        val codes = listOf(
            SpeechRecognizer.ERROR_AUDIO, SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS, SpeechRecognizer.ERROR_NETWORK,
            SpeechRecognizer.ERROR_NETWORK_TIMEOUT, SpeechRecognizer.ERROR_SERVER, SpeechRecognizer.ERROR_TOO_MANY_REQUESTS,
            SpeechRecognizer.ERROR_SERVER_DISCONNECTED, SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE,
        )
        for (code in codes) for (hf in listOf(false, true)) {
            val o = outcome(code, handsFree = hf)
            assertTrue("$code handsFree=$hf -> $o", o is RecognizerOutcome.Fail)
            assertFalse((o as RecognizerOutcome.Fail).message.contains("code $code"))
        }
        assertTrue((outcome(SpeechRecognizer.ERROR_SERVER_DISCONNECTED) as RecognizerOutcome.Fail).recreate)
    }

    @Test
    fun noErrorSequenceLoopsForever() {
        // Simulate a recognizer that fails instantly on every start: retries must run out.
        for (code in listOf(SpeechRecognizer.ERROR_RECOGNIZER_BUSY, SpeechRecognizer.ERROR_CLIENT, SpeechRecognizer.ERROR_NO_MATCH)) {
            var silent = 0
            var errors = 0
            var starts = 0
            while (starts < 1000) {
                starts++
                when (val o = outcome(code, handsFree = true, silent = silent, errors = errors)) {
                    is RecognizerOutcome.Retry -> if (o.recreate) errors++ else silent++
                    else -> break
                }
            }
            assertTrue("code $code restarted $starts times", starts <= RecognizerPolicy.MAX_SILENT_RETRIES + 1)
        }
    }

    @Test
    fun lockedMessagesSuggestWhisper() {
        assertTrue(RecognizerPolicy.describe(SpeechRecognizer.ERROR_AUDIO, locked = true).contains("Whisper"))
        assertFalse(RecognizerPolicy.describe(SpeechRecognizer.ERROR_AUDIO, locked = false).contains("Whisper"))
        assertTrue(RecognizerPolicy.isNoSpeech(SpeechRecognizer.ERROR_NO_MATCH))
        assertFalse(RecognizerPolicy.isNoSpeech(SpeechRecognizer.ERROR_AUDIO))
    }
}

class AudioFocusPolicyTest {
    @Test
    fun recognizerTakingFocusDoesNotStopListening() {
        assertFalse(AudioFocus.shouldStop(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT, ignoreTransient = true))
        assertTrue(AudioFocus.shouldStop(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT, ignoreTransient = false))
        assertTrue(AudioFocus.shouldStop(AudioManager.AUDIOFOCUS_LOSS, ignoreTransient = true))
        assertFalse(AudioFocus.shouldStop(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK, ignoreTransient = false))
        assertFalse(AudioFocus.shouldStop(AudioManager.AUDIOFOCUS_GAIN, ignoreTransient = false))
    }
}

class PushToTalkTest {
    @Test
    fun pressActions() {
        assertEquals(PushToTalk.PressAction.TALK, PushToTalk.onPress(VoiceState.IDLE))
        assertEquals(PushToTalk.PressAction.NONE, PushToTalk.onPress(VoiceState.LISTENING))
        for (busy in listOf(VoiceState.TRANSCRIBING, VoiceState.THINKING, VoiceState.SPEAKING)) {
            assertEquals(PushToTalk.PressAction.BARGE_IN, PushToTalk.onPress(busy))
        }
    }

    @Test
    fun holdThenReleaseEndsUtterance() {
        assertTrue(PushToTalk.endOnRelease(VoiceState.IDLE, VoiceState.LISTENING, heldMs = 1500, handsFree = false))
        assertTrue(PushToTalk.endOnRelease(VoiceState.SPEAKING, VoiceState.LISTENING, heldMs = 800, handsFree = false))
    }

    @Test
    fun quickTapLatchesListeningAndSecondTapSends() {
        assertFalse(PushToTalk.endOnRelease(VoiceState.IDLE, VoiceState.LISTENING, heldMs = 90, handsFree = false))
        assertFalse(PushToTalk.endOnRelease(VoiceState.THINKING, VoiceState.LISTENING, heldMs = 120, handsFree = false))
        assertTrue(PushToTalk.endOnRelease(VoiceState.LISTENING, VoiceState.LISTENING, heldMs = 80, handsFree = false))
    }

    @Test
    fun handsFreeAndNonListeningReleasesDoNothing() {
        assertFalse(PushToTalk.endOnRelease(VoiceState.IDLE, VoiceState.LISTENING, heldMs = 2000, handsFree = true))
        assertFalse(PushToTalk.endOnRelease(VoiceState.LISTENING, VoiceState.LISTENING, heldMs = 2000, handsFree = true))
        // The recognizer already endpointed while the finger was still down.
        assertFalse(PushToTalk.endOnRelease(VoiceState.IDLE, VoiceState.TRANSCRIBING, heldMs = 2000, handsFree = false))
        assertFalse(PushToTalk.endOnRelease(VoiceState.IDLE, VoiceState.IDLE, heldMs = 2000, handsFree = false))
    }
}
