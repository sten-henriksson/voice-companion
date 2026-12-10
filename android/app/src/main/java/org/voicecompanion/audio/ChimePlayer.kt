package org.voicecompanion.audio

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack

/** Plays the pre-rendered chimes with low latency (static AudioTracks). */
class ChimePlayer {
    private val start = track(Chimes.start())
    private val stop = track(Chimes.stop())
    private val error = track(Chimes.error())

    private fun track(pcm: ShortArray): AudioTrack {
        val t = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build()
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setSampleRate(Chimes.SAMPLE_RATE)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build()
            )
            .setTransferMode(AudioTrack.MODE_STATIC)
            .setBufferSizeInBytes(pcm.size * 2)
            .build()
        t.write(pcm, 0, pcm.size)
        return t
    }

    private fun play(t: AudioTrack) {
        runCatching {
            t.stop()
            t.reloadStaticData()
            t.play()
        }
    }

    fun playStart() = play(start)
    fun playStop() = play(stop)
    fun playError() = play(error)

    fun release() {
        start.release(); stop.release(); error.release()
    }
}
