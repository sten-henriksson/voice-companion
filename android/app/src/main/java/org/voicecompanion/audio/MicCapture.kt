package org.voicecompanion.audio

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.util.Log

/**
 * 16 kHz mono capture using the VOICE_COMMUNICATION source (platform AEC/NS), so the user can
 * barge in while the assistant is speaking.
 */
class MicCapture(private val onFrame: (ShortArray, Int) -> Unit) {
    @Volatile private var running = false
    private var thread: Thread? = null

    @SuppressLint("MissingPermission") // checked by the activity before the service starts
    fun start() {
        if (running) return
        running = true
        thread = Thread({
            val rate = SAMPLE_RATE
            val min = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
            val rec = AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION, rate,
                AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, FRAME * 8 * 2)
            )
            if (rec.state != AudioRecord.STATE_INITIALIZED) {
                Log.w(TAG, "AudioRecord init failed")
                running = false
                return@Thread
            }
            val aec = if (AcousticEchoCanceler.isAvailable()) AcousticEchoCanceler.create(rec.audioSessionId)?.apply { enabled = true } else null
            val ns = if (NoiseSuppressor.isAvailable()) NoiseSuppressor.create(rec.audioSessionId)?.apply { enabled = true } else null
            val buf = ShortArray(FRAME)
            rec.startRecording()
            try {
                while (running) {
                    val n = rec.read(buf, 0, buf.size)
                    if (n > 0) onFrame(buf, n)
                }
            } finally {
                runCatching { rec.stop() }
                rec.release(); aec?.release(); ns?.release()
            }
        }, "vc-mic").apply { priority = Thread.MAX_PRIORITY; start() }
    }

    fun stop() {
        running = false
        thread?.join(500)
        thread = null
    }

    val isRunning get() = running

    companion object {
        const val SAMPLE_RATE = 16_000
        const val FRAME = 320 // 20 ms
        private const val TAG = "MicCapture"
    }
}
