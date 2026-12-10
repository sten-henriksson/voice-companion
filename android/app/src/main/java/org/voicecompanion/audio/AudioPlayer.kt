package org.voicecompanion.audio

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaPlayer
import android.os.Bundle
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.util.Log
import org.voicecompanion.core.AudioHeader
import org.voicecompanion.core.CoreApi
import java.io.File
import java.util.Locale
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Pulls chunks from the Rust playback queue and plays them back-to-back:
 * PCM through one streaming AudioTrack (gapless), encoded audio via MediaPlayer, and
 * `platform_tts` chunks through Android TextToSpeech. [flush] stops everything instantly.
 */
class AudioPlayer(
    private val context: Context,
    private val core: CoreApi,
    private val onIdle: () -> Unit,
) {
    @Volatile private var running = false
    private var thread: Thread? = null
    private val generation = AtomicInteger(0)
    private var track: AudioTrack? = null
    private var trackRate = 0
    private var tts: TextToSpeech? = null
    @Volatile private var ttsReady = false
    @Volatile private var media: MediaPlayer? = null

    fun start() {
        if (running) return
        running = true
        tts = TextToSpeech(context) { status -> ttsReady = status == TextToSpeech.SUCCESS }
        thread = Thread({ loop() }, "vc-player").apply { priority = Thread.MAX_PRIORITY; start() }
    }

    fun stop() {
        running = false
        flush()
        thread?.join(500)
        thread = null
        track?.release(); track = null
        tts?.shutdown(); tts = null
    }

    /** Barge-in: drop whatever is playing right now. */
    fun flush() {
        generation.incrementAndGet()
        track?.let { runCatching { it.pause(); it.flush() } }
        runCatching { tts?.stop() }
        media?.let { runCatching { it.stop() } }
    }

    private fun loop() {
        var playedSinceIdle = false
        while (running) {
            val frame = core.nextAudio(if (playedSinceIdle) 40 else 200)
            if (frame == null) {
                if (playedSinceIdle) {
                    drainTrack()
                    playedSinceIdle = false
                    onIdle()
                }
                continue
            }
            val gen = generation.get()
            val h = runCatching { AudioHeader.parse(frame.header) }.getOrNull() ?: continue
            when (h.kind) {
                "pcm16" -> playPcm(Pcm.bytesToShorts(frame.data), h.sampleRate, gen)
                "encoded" -> playEncoded(frame.data, h.mime, gen)
                "platform_tts" -> speak(h.speak, h.voiceId, gen)
            }
            playedSinceIdle = true
        }
    }

    private fun ensureTrack(rate: Int): AudioTrack {
        val t = track
        if (t != null && trackRate == rate) return t
        t?.release()
        val min = AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val nt = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_ASSISTANT)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build()
            )
            .setAudioFormat(
                AudioFormat.Builder().setSampleRate(rate)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build()
            )
            .setTransferMode(AudioTrack.MODE_STREAM)
            .setBufferSizeInBytes(maxOf(min * 2, rate / 5 * 2))
            .build()
        track = nt
        trackRate = rate
        return nt
    }

    private var written = 0L

    private fun playPcm(samples: ShortArray, rate: Int, gen: Int) {
        val t = ensureTrack(rate)
        if (t.playState != AudioTrack.PLAYSTATE_PLAYING) {
            t.play()
            written = t.playbackHeadPosition.toLong()
        }
        // Write in 20 ms slices so a flush takes effect immediately.
        val slice = rate / 50
        var off = 0
        while (off < samples.size && generation.get() == gen && running) {
            val n = t.write(samples, off, minOf(slice, samples.size - off))
            if (n <= 0) break
            off += n
            written += n
        }
    }

    /** Waits until the AudioTrack has played what was written (so ReplyDone isn't early). */
    private fun drainTrack() {
        val t = track ?: return
        if (t.playState != AudioTrack.PLAYSTATE_PLAYING) return
        val gen = generation.get()
        val deadline = System.currentTimeMillis() + 5000
        while (generation.get() == gen && System.currentTimeMillis() < deadline &&
            (t.playbackHeadPosition.toLong() and 0xffffffffL) < (written and 0xffffffffL)
        ) {
            Thread.sleep(10)
        }
        runCatching { t.pause() }
    }

    private fun playEncoded(bytes: ByteArray, mime: String, gen: Int) {
        val f = File.createTempFile("vc", if (mime.contains("wav")) ".wav" else ".mp3", context.cacheDir)
        try {
            f.writeBytes(bytes)
            val done = CountDownLatch(1)
            val mp = MediaPlayer().apply {
                setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ASSISTANT).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                setDataSource(f.absolutePath)
                setOnCompletionListener { done.countDown() }
                setOnErrorListener { _, _, _ -> done.countDown(); true }
                prepare()
            }
            media = mp
            if (generation.get() == gen) {
                mp.start()
                while (generation.get() == gen && !done.await(20, TimeUnit.MILLISECONDS)) { /* wait */ }
            }
            media = null
            mp.release()
        } catch (e: Exception) {
            Log.w(TAG, "encoded playback failed: ${e.javaClass.simpleName}")
        } finally {
            f.delete()
        }
    }

    private fun speak(text: String, voiceId: String, gen: Int) {
        val engine = tts ?: return
        var waited = 0
        while (!ttsReady && waited < 3000) { Thread.sleep(20); waited += 20 }
        if (!ttsReady || generation.get() != gen) return
        if (voiceId.isNotBlank()) {
            engine.voices?.firstOrNull { it.name == voiceId }?.let { engine.voice = it }
                ?: runCatching { engine.language = Locale.forLanguageTag(voiceId) }
        }
        val done = CountDownLatch(1)
        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(id: String?) {}
            override fun onDone(id: String?) = done.countDown()
            @Deprecated("Deprecated in Java")
            override fun onError(id: String?) = done.countDown()
            override fun onStop(id: String?, interrupted: Boolean) = done.countDown()
        })
        val params = Bundle().apply { putInt(TextToSpeech.Engine.KEY_PARAM_STREAM, android.media.AudioManager.STREAM_MUSIC) }
        engine.speak(text, TextToSpeech.QUEUE_ADD, params, "vc-${System.nanoTime()}")
        while (generation.get() == gen && running && !done.await(20, TimeUnit.MILLISECONDS)) { /* wait */ }
    }

    companion object {
        private const val TAG = "AudioPlayer"
    }
}
