package org.voicecompanion.audio

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities

/**
 * Watches the default network. On Wi-Fi <-> cellular handoff the core rebuilds its HTTP client
 * (stale pooled sockets would otherwise hang the next request).
 */
class NetworkMonitor(context: Context, private val onChange: (online: Boolean, changed: Boolean) -> Unit) {
    private val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
    private var current: Network? = null
    private var last: Network? = null

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            val changed = last != null && last != network
            current = network
            last = network
            onChange(true, changed)
        }

        override fun onLost(network: Network) {
            if (network == current) {
                current = null
                onChange(false, true)
            }
        }

        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            if (network == current) onChange(caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET), false)
        }
    }

    fun start() = cm.registerDefaultNetworkCallback(callback)
    fun stop() = runCatching { cm.unregisterNetworkCallback(callback) }
}
