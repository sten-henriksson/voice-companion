package org.voicecompanion.core

/** Low-level bridge surface; [VoiceCore] is the JNI implementation, tests use fakes. */
interface CoreApi : AutoCloseable {
    /** Executes a JSON command and returns the JSON reply. */
    fun call(json: String): String
    fun pushAudio(pcm: ShortArray, len: Int)
    fun pollEvent(timeoutMs: Int): String?
    fun nextAudio(timeoutMs: Int): AudioFrame?
}

/** One playback chunk: JSON header + raw data (PCM16 LE / encoded bytes / empty). */
class AudioFrame(val header: String, val data: ByteArray)

/** JNI binding to the Rust `voice-core` library (`libvoice_core.so`). */
class VoiceCore private constructor(@Volatile private var handle: Long) : CoreApi {

    override fun call(json: String): String {
        val h = handle
        if (h == 0L) return """{"ok":false,"error":"closed"}"""
        return nativeCall(h, json)
    }

    override fun pushAudio(pcm: ShortArray, len: Int) {
        val h = handle
        if (h != 0L) nativePushAudio(h, pcm, len)
    }

    override fun pollEvent(timeoutMs: Int): String? {
        val h = handle
        return if (h == 0L) null else nativePollEvent(h, timeoutMs)
    }

    override fun nextAudio(timeoutMs: Int): AudioFrame? {
        val h = handle
        if (h == 0L) return null
        val header = nativeNextAudio(h, timeoutMs) ?: return null
        return AudioFrame(header, nativeTakeAudioData(h))
    }

    @Synchronized
    override fun close() {
        val h = handle
        handle = 0L
        if (h != 0L) nativeClose(h)
    }

    companion object {
        @Volatile private var loaded = false

        fun open(dbPath: String): VoiceCore {
            if (!loaded) {
                System.loadLibrary("voice_core")
                loaded = true
            }
            return VoiceCore(nativeOpen(dbPath))
        }

        @JvmStatic private external fun nativeOpen(dbPath: String): Long
        @JvmStatic private external fun nativeClose(handle: Long)
        @JvmStatic private external fun nativeCall(handle: Long, cmd: String): String
        @JvmStatic private external fun nativePushAudio(handle: Long, pcm: ShortArray, len: Int)
        @JvmStatic private external fun nativePollEvent(handle: Long, timeoutMs: Int): String?
        @JvmStatic private external fun nativeNextAudio(handle: Long, timeoutMs: Int): String?
        @JvmStatic private external fun nativeTakeAudioData(handle: Long): ByteArray
    }
}
