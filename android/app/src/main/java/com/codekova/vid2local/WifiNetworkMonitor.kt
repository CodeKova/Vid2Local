package com.codekova.vid2local

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import java.net.Inet4Address
import java.net.InetAddress

/**
 * Monitors Wi-Fi IPv4 changes inside `:server` using [ConnectivityManager.NetworkCallback]
 * filtered by [NetworkCapabilities.TRANSPORT_WIFI].
 *
 * Updates the active LAN URL (`http://<ipv4>:<boundPort>/`) without restarting
 * the Rust HTTP listener bound on `0.0.0.0:<boundPort>`.
 */
class WifiNetworkMonitor(
    private val registrar: WifiCallbackRegistrar,
    private val onEvent: (code: String, level: String, detail: String) -> Unit = { _, _, _ -> },
    private val onStateChanged: (WifiNetworkState) -> Unit = {}
) : NetworkMonitorPort {

    interface WifiNetworkListener {
        fun onAvailable(networkId: String, addresses: List<InetAddress>)
        fun onLinkPropertiesChanged(networkId: String, addresses: List<InetAddress>)
        fun onLost(networkId: String)
    }

    interface WifiCallbackRegistrar {
        fun register(listener: WifiNetworkListener)
        fun unregister()
    }

    private val lock = Any()
    private var started: Boolean = false
    private var boundPort: Int? = null
    private var activeNetworkId: String? = null
    private var state: WifiNetworkState = WifiNetworkState()

    private val listener = object : WifiNetworkListener {
        override fun onAvailable(networkId: String, addresses: List<InetAddress>) {
            handleNetworkUpdate(networkId, addresses)
        }

        override fun onLinkPropertiesChanged(networkId: String, addresses: List<InetAddress>) {
            handleNetworkUpdate(networkId, addresses)
        }

        override fun onLost(networkId: String) {
            handleNetworkLost(networkId)
        }
    }

    override fun start(boundPort: Int) {
        synchronized(lock) {
            if (started) {
                registrar.unregister()
                started = false
            }
            this.boundPort = boundPort
            started = true
        }
        registrar.register(listener)
    }

    override fun stop() {
        val shouldUnregister: Boolean
        val clearedState: WifiNetworkState
        synchronized(lock) {
            shouldUnregister = started
            started = false
            boundPort = null
            activeNetworkId = null
            state = WifiNetworkState()
            clearedState = state
        }
        if (shouldUnregister) {
            registrar.unregister()
        }
        onStateChanged(clearedState)
    }

    override fun currentState(): WifiNetworkState {
        synchronized(lock) {
            return state
        }
    }

    private fun handleNetworkUpdate(networkId: String, addresses: List<InetAddress>) {
        val newState: WifiNetworkState
        synchronized(lock) {
            if (!started) {
                return
            }
            activeNetworkId = networkId
            val ipv4 = selectLanIpv4(addresses)
            val port = boundPort
            val url = if (ipv4 != null && port != null) {
                formatLanUrl(ipv4, port)
            } else {
                null
            }
            newState = WifiNetworkState(
                networkId = networkId,
                ipv4 = ipv4,
                activeLanUrl = url
            )
            state = newState
        }
        onStateChanged(newState)
    }

    private fun handleNetworkLost(networkId: String) {
        val newState: WifiNetworkState
        synchronized(lock) {
            if (!started || networkId != activeNetworkId) {
                return
            }
            activeNetworkId = null
            newState = WifiNetworkState()
            state = newState
        }
        onStateChanged(newState)
        onEvent(
            LanStreamConstants.ERR_NET_WIFI_DROPPED,
            "WARN",
            "Active Wi-Fi network dropped: $networkId"
        )
    }

    class AndroidWifiCallbackRegistrar(
        private val connectivityManager: ConnectivityManager
    ) : WifiCallbackRegistrar {

        private var activeCallback: ConnectivityManager.NetworkCallback? = null

        override fun register(listener: WifiNetworkListener) {
            unregister()
            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .build()

            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    val linkProps = connectivityManager.getLinkProperties(network)
                    val addresses = linkProps?.linkAddresses?.mapNotNull { it.address }
                        ?: emptyList()
                    listener.onAvailable(network.toString(), addresses)
                }

                override fun onLinkPropertiesChanged(
                    network: Network,
                    linkProperties: LinkProperties
                ) {
                    val addresses = linkProperties.linkAddresses.mapNotNull { it.address }
                    listener.onLinkPropertiesChanged(network.toString(), addresses)
                }

                override fun onLost(network: Network) {
                    listener.onLost(network.toString())
                }
            }

            activeCallback = callback
            connectivityManager.registerNetworkCallback(request, callback)
        }

        override fun unregister() {
            val callback = activeCallback ?: return
            activeCallback = null
            runCatching {
                connectivityManager.unregisterNetworkCallback(callback)
            }
        }
    }

    companion object {
        fun forAndroid(
            context: Context,
            onEvent: (code: String, level: String, detail: String) -> Unit = { _, _, _ -> },
            onStateChanged: (WifiNetworkState) -> Unit = {}
        ): WifiNetworkMonitor {
            val cm = context.getSystemService(ConnectivityManager::class.java)
            return WifiNetworkMonitor(
                registrar = AndroidWifiCallbackRegistrar(cm),
                onEvent = onEvent,
                onStateChanged = onStateChanged
            )
        }

        fun selectLanIpv4(addresses: List<InetAddress>): String? {
            return addresses
                .firstOrNull { addr ->
                    addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress
                }
                ?.hostAddress
        }

        fun formatLanUrl(ipv4: String, boundPort: Int): String {
            return "http://$ipv4:$boundPort/"
        }
    }
}
