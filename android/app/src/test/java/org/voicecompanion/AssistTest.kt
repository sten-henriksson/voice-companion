package org.voicecompanion

import android.content.Intent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.voicecompanion.assist.AssistAction
import org.voicecompanion.assist.RecognizerPicker
import org.voicecompanion.assist.VoiceIntents
import org.voicecompanion.audio.SessionLock
import org.voicecompanion.audio.SessionLocks
import org.voicecompanion.core.VoiceState

class AssistTest {
    @Test
    fun voiceEntryActions() {
        assertTrue(VoiceIntents.isVoiceEntry(Intent.ACTION_ASSIST))
        assertTrue(VoiceIntents.isVoiceEntry(Intent.ACTION_VOICE_COMMAND))
        assertFalse(VoiceIntents.isVoiceEntry(Intent.ACTION_MAIN))
        assertFalse(VoiceIntents.isVoiceEntry(null))
    }

    @Test
    fun recreationAndRecentsNeverRetriggerATurn() {
        assertTrue(VoiceIntents.shouldStartVoice(Intent.ACTION_ASSIST, recreated = false, launchedFromHistory = false))
        assertFalse(VoiceIntents.shouldStartVoice(Intent.ACTION_ASSIST, recreated = true, launchedFromHistory = false))
        assertFalse(VoiceIntents.shouldStartVoice(Intent.ACTION_VOICE_COMMAND, recreated = false, launchedFromHistory = true))
        assertFalse(VoiceIntents.shouldStartVoice(Intent.ACTION_MAIN, recreated = false, launchedFromHistory = false))
    }

    @Test
    fun assistActionPerState() {
        assertEquals(AssistAction.SETUP_PROFILE, AssistAction.decide(VoiceState.IDLE, hasProfile = false, hasMic = true))
        assertEquals(AssistAction.REQUEST_MIC, AssistAction.decide(VoiceState.IDLE, hasProfile = true, hasMic = false))
        assertEquals(AssistAction.START_LISTENING, AssistAction.decide(VoiceState.IDLE, true, true))
        assertEquals(AssistAction.NONE, AssistAction.decide(VoiceState.LISTENING, true, true))
        for (busy in listOf(VoiceState.TRANSCRIBING, VoiceState.THINKING, VoiceState.SPEAKING)) {
            assertEquals(AssistAction.BARGE_IN, AssistAction.decide(busy, true, true))
        }
    }

    @Test
    fun recognizerPickerNeverPicksItselfAndPrefersGoogle() {
        val self = "org.voicecompanion"
        val list = listOf(
            self to "org.voicecompanion.assist.VoiceCompanionRecognitionService",
            "org.futo.voiceinput" to "org.futo.voiceinput.Recognizer",
            "com.google.android.tts" to "com.google.android.apps.speech.tts.googletts.service.GoogleTTSRecognitionService",
        )
        assertEquals("com.google.android.tts", RecognizerPicker.pick(list, self)?.first)
        assertEquals("org.futo.voiceinput", RecognizerPicker.pick(list.take(2), self)?.first)
        assertNull(RecognizerPicker.pick(list.take(1), self))
    }

    /** Gradle runs unit tests from the module dir; these guard the Default-apps listing contract. */
    @Test
    fun digitalAssistantMetadataAndManifest() {
        val meta = java.io.File("src/main/res/xml/voice_interaction_service.xml").readText()
        assertTrue(meta.contains("android:supportsAssist=\"true\""))
        assertTrue(meta.contains("android:supportsLaunchVoiceAssistFromKeyguard=\"true\""))
        assertTrue(meta.contains("android:sessionService=\"org.voicecompanion.assist.VoiceCompanionSessionService\""))
        assertTrue(meta.contains("android:recognitionService=\"org.voicecompanion.assist.VoiceCompanionRecognitionService\""))
        val manifest = java.io.File("src/main/AndroidManifest.xml").readText()
        assertTrue(manifest.contains("android.service.voice.VoiceInteractionService"))
        assertTrue(manifest.contains("android:resource=\"@xml/voice_interaction_service\""))
        assertEquals(2, Regex("android.permission.BIND_VOICE_INTERACTION").findAll(manifest).count())
        assertTrue(manifest.contains("android.intent.action.ASSIST"))
        assertTrue(manifest.contains("android.intent.action.VOICE_COMMAND"))
        assertTrue(manifest.contains("android.permission.WAKE_LOCK"))
    }
}

private class FakeLock(override val name: String, private val failAcquire: Boolean = false) : SessionLock {
    var acquires = 0
    var lastTimeout = 0L
    override var isHeld = false
    override fun acquire(timeoutMs: Long) {
        if (failAcquire) throw SecurityException("nope")
        acquires++; lastTimeout = timeoutMs; isHeld = true
    }
    override fun release() { check(isHeld) { "release of unheld lock" }; isHeld = false }
}

class SessionLocksTest {
    @Test
    fun heldForEveryActiveStateReleasedOnIdle() {
        val wake = FakeLock("wake")
        val wifi = FakeLock("wifi")
        val locks = SessionLocks(listOf(wake, wifi))
        locks.update(VoiceState.LISTENING)
        assertTrue(wake.isHeld && wifi.isHeld && locks.held)
        assertEquals(SessionLocks.TIMEOUT_MS, wake.lastTimeout)
        for (s in listOf(VoiceState.TRANSCRIBING, VoiceState.THINKING, VoiceState.SPEAKING)) {
            locks.update(s)
            assertTrue("held while $s", wake.isHeld && wifi.isHeld)
        }
        locks.update(VoiceState.IDLE)
        assertFalse(wake.isHeld || wifi.isHeld || locks.held)
    }

    @Test
    fun releaseIsIdempotentAndRefreshOnlyWhileHeld() {
        val wake = FakeLock("wake")
        val locks = SessionLocks(listOf(wake))
        locks.release() // never acquired: must not throw
        locks.refresh()
        assertEquals(0, wake.acquires)
        locks.hold()
        locks.refresh()
        assertEquals(2, wake.acquires)
        locks.release()
        locks.release()
        assertFalse(wake.isHeld)
    }

    @Test
    fun oneFailingLockDoesNotBlockTheOthers() {
        val bad = FakeLock("wifi", failAcquire = true)
        val wake = FakeLock("wake")
        val locks = SessionLocks(listOf(bad, wake))
        locks.update(VoiceState.THINKING)
        assertTrue(wake.isHeld)
        locks.update(VoiceState.IDLE)
        assertFalse(wake.isHeld)
    }

    @Test
    fun policy() {
        assertFalse(SessionLocks.shouldHold(VoiceState.IDLE))
        VoiceState.entries.filter { it != VoiceState.IDLE }.forEach { assertTrue(SessionLocks.shouldHold(it)) }
    }
}
