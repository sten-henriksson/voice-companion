package org.voicecompanion.audio

import kotlin.math.PI
import kotlin.math.min
import kotlin.math.sin
import kotlin.math.sqrt

object Pcm {
    /** Little-endian PCM16 bytes -> samples. */
    fun bytesToShorts(b: ByteArray): ShortArray {
        val out = ShortArray(b.size / 2)
        for (i in out.indices) {
            out[i] = ((b[2 * i].toInt() and 0xff) or (b[2 * i + 1].toInt() shl 8)).toShort()
        }
        return out
    }

    /** RMS level 0..1, used for the orb animation. */
    fun level(pcm: ShortArray, len: Int = pcm.size): Float {
        if (len <= 0) return 0f
        var sum = 0.0
        for (i in 0 until len) {
            val v = pcm[i] / 32768.0
            sum += v * v
        }
        return min(1.0, sqrt(sum / len) * 4.0).toFloat()
    }
}

/** Synthesized start/stop chimes (no audio assets needed). */
object Chimes {
    const val SAMPLE_RATE = 24_000

    /** Two short rising notes. */
    fun start(): ShortArray = notes(listOf(660.0, 990.0), 70)

    /** Two short falling notes. */
    fun stop(): ShortArray = notes(listOf(880.0, 587.0), 70)

    fun error(): ShortArray = notes(listOf(330.0, 247.0), 120)

    fun notes(freqs: List<Double>, noteMs: Int, amp: Double = 0.35): ShortArray {
        val n = SAMPLE_RATE * noteMs / 1000
        val fade = SAMPLE_RATE * 8 / 1000 // 8 ms raised-cosine edges: no clicks
        val out = ShortArray(n * freqs.size)
        freqs.forEachIndexed { k, f ->
            for (i in 0 until n) {
                val env = when {
                    i < fade -> 0.5 - 0.5 * kotlin.math.cos(PI * i / fade)
                    i > n - fade -> 0.5 - 0.5 * kotlin.math.cos(PI * (n - i) / fade)
                    else -> 1.0
                }
                // Fundamental + soft octave for a "bell" timbre.
                val t = i.toDouble() / SAMPLE_RATE
                val s = sin(2 * PI * f * t) * 0.8 + sin(4 * PI * f * t) * 0.2
                out[k * n + i] = (s * env * amp * 32767).toInt().toShort()
            }
        }
        return out
    }
}
