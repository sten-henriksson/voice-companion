package org.voicecompanion.audio

import android.annotation.SuppressLint
import android.content.Context
import android.net.wifi.WifiManager
import android.os.PowerManager
import android.util.Log
import org.voicecompanion.core.VoiceState

/** Minimal lock abstraction so the lifecycle policy is unit-testable without Android. */
interface SessionLock {
    val name: String
    val isHeld: Boolean
    /** Acquires (or refreshes) the lock; [timeoutMs] is honoured where the platform supports it. */
    fun acquire(timeoutMs: Long)
    fun release()
}

/**
 * Keeps the CPU (partial wake lock) and Wi-Fi (low-latency / high-perf Wi-Fi locks) awake while a
 * voice turn is in flight, so mic streaming, SSE replies, STT and TTS don't stall when the screen
 * locks and the device dozes. Held for every non-IDLE state, released on IDLE and in onDestroy.
 *
 * The wake lock carries a timeout as a safety net against leaks; [refresh] (called periodically by
 * the service while active) re-arms it, so a long hands-free conversation never lapses.
 */
class SessionLocks(private val locks: List<SessionLock>) {
    var held: Boolean = false
        private set

    /** Applies the policy for [state]: hold while active, release when idle. */
    fun update(state: VoiceState) = if (shouldHold(state)) hold() else release()

    fun hold() {
        locks.forEach { l -> runCatching { l.acquire(TIMEOUT_MS) }.onFailure { Log.w(TAG, "acquire ${l.name}: ${it.message}") } }
        held = true
    }

    /** Re-arms the wake-lock timeout while still active; no-op when released. */
    fun refresh() { if (held) hold() }

    fun release() {
        locks.forEach { l -> runCatching { if (l.isHeld) l.release() }.onFailure { Log.w(TAG, "release ${l.name}: ${it.message}") } }
        held = false
    }

    companion object {
        private const val TAG = "SessionLocks"
        /** Safety timeout on the wake lock; refreshed every [REFRESH_MS] while a session is active. */
        const val TIMEOUT_MS = 10 * 60 * 1000L
        const val REFRESH_MS = 4 * 60 * 1000L

        fun shouldHold(state: VoiceState): Boolean = state != VoiceState.IDLE

        /** Real platform locks: PARTIAL_WAKE_LOCK + Wi-Fi low-latency and high-perf locks. */
        fun create(context: Context): SessionLocks {
            val app = context.applicationContext
            val locks = mutableListOf<SessionLock>()
            runCatching {
                val pm = app.getSystemService(Context.POWER_SERVICE) as PowerManager
                locks += WakeSessionLock(pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "VoiceCompanion:Session").apply { setReferenceCounted(false) })
            }
            runCatching {
                val wm = app.getSystemService(Context.WIFI_SERVICE) as WifiManager
                // LOW_LATENCY only takes effect while the screen is on and we're foreground; HIGH_PERF
                // keeps Wi-Fi out of power-save with the screen off (deprecated on API 34+, harmless).
                locks += WifiSessionLock("wifi-low-latency", wm.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "VoiceCompanion:LowLatency"))
                @Suppress("DEPRECATION")
                locks += WifiSessionLock("wifi-high-perf", wm.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "VoiceCompanion:HighPerf"))
            }
            return SessionLocks(locks)
        }
    }
}

private class WakeSessionLock(private val lock: PowerManager.WakeLock) : SessionLock {
    override val name = "wake"
    override val isHeld get() = lock.isHeld
    @SuppressLint("WakelockTimeout")
    override fun acquire(timeoutMs: Long) = lock.acquire(timeoutMs)
    override fun release() = lock.release()
}

private class WifiSessionLock(override val name: String, private val lock: WifiManager.WifiLock) : SessionLock {
    init { lock.setReferenceCounted(false) }
    override val isHeld get() = lock.isHeld
    override fun acquire(timeoutMs: Long) = lock.acquire()
    override fun release() = lock.release()
}
