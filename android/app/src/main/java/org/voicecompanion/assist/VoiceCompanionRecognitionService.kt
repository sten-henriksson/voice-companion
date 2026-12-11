package org.voicecompanion.assist

import android.content.ComponentName
import android.content.Intent
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognitionService
import android.speech.SpeechRecognizer
import android.util.Log

/**
 * Required by the voice-interaction metadata (`android:recognitionService`). On Android 10/11 the
 * platform also makes the default assistant's recognizer the *system* speech recognizer, so instead
 * of a stub this forwards every request to the best other installed recognizer (Speech Services by
 * Google on Pixel). On Android 12+ the system recognizer is independent and this is rarely used.
 */
class VoiceCompanionRecognitionService : RecognitionService() {
    private var delegate: SpeechRecognizer? = null

    override fun onStartListening(recognizerIntent: Intent, listener: Callback) {
        val target = pickDelegate()
        if (target == null) {
            safe { listener.error(SpeechRecognizer.ERROR_CLIENT) }
            return
        }
        delegate?.destroy()
        val r = SpeechRecognizer.createSpeechRecognizer(this, target).also { delegate = it }
        r.setRecognitionListener(object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) = safe { listener.readyForSpeech(params ?: Bundle()) }
            override fun onBeginningOfSpeech() = safe { listener.beginningOfSpeech() }
            override fun onRmsChanged(rmsdB: Float) = safe { listener.rmsChanged(rmsdB) }
            override fun onBufferReceived(buffer: ByteArray?) = safe { if (buffer != null) listener.bufferReceived(buffer) }
            override fun onEndOfSpeech() = safe { listener.endOfSpeech() }
            override fun onError(error: Int) = safe { listener.error(error) }
            override fun onResults(results: Bundle?) = safe { listener.results(results ?: Bundle()) }
            override fun onPartialResults(partialResults: Bundle?) = safe { listener.partialResults(partialResults ?: Bundle()) }
            override fun onEvent(eventType: Int, params: Bundle?) {}
        })
        runCatching { r.startListening(recognizerIntent) }.onFailure {
            Log.w(TAG, "delegate start failed: ${it.message}")
            safe { listener.error(SpeechRecognizer.ERROR_CLIENT) }
        }
    }

    override fun onStopListening(listener: Callback) {
        runCatching { delegate?.stopListening() }
    }

    override fun onCancel(listener: Callback) {
        runCatching { delegate?.cancel() }
    }

    override fun onDestroy() {
        runCatching { delegate?.destroy() }
        delegate = null
        super.onDestroy()
    }

    private fun pickDelegate(): ComponentName? {
        val candidates = packageManager.queryIntentServices(Intent(SERVICE_INTERFACE), 0)
            .map { it.serviceInfo.packageName to it.serviceInfo.name }
        return RecognizerPicker.pick(candidates, packageName)?.let { (pkg, cls) -> ComponentName(pkg, cls) }
    }

    private inline fun safe(block: () -> Unit) {
        try { block() } catch (e: Exception) { Log.w(TAG, "callback failed: ${e.message}") }
    }

    companion object {
        private const val TAG = "VCRecognition"
    }
}
