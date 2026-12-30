package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetAddress

class WifiNetworkMonitorTest {

    private class FakeRegistrar : WifiNetworkMonitor.WifiCallbackRegistrar {
        var registerCount: Int = 0
        var unregisterCount: Int = 0
        var listener: WifiNetworkMonitor.WifiNetworkListener? = null

        override fun register(listener: WifiNetworkMonitor.WifiNetworkListener) {
            registerCount += 1
            this.listener = listener
        }

        override fun unregister() {
            unregisterCount += 1
            listener = null
        }
    }

    @Test
    fun filtersLoopbackLinkLocalAndIpv6Addresses() {
        val loopback = InetAddress.getByName("127.0.0.1")
        val linkLocal = InetAddress.getByName("169.254.10.20")
        val ipv6 = InetAddress.getByName("fe80::1")
        val lanIpv4 = InetAddress.getByName("192.168.1.42")

        assertEquals(
            "192.168.1.42",
            WifiNetworkMonitor.selectLanIpv4(listOf(loopback, linkLocal, ipv6, lanIpv4))
        )
        assertNull(WifiNetworkMonitor.selectLanIpv4(listOf(loopback, linkLocal, ipv6)))
        assertNull(WifiNetworkMonitor.selectLanIpv4(emptyList()))
    }

    @Test
    fun updatesLanUrlWithoutRestartingListenerOrEmittingErrors() {
        val registrar = FakeRegistrar()
        val events = mutableListOf<Triple<String, String, String>>()
        val states = mutableListOf<WifiNetworkState>()
        val monitor = WifiNetworkMonitor(
            registrar = registrar,
            onEvent = { code, level, detail -> events.add(Triple(code, level, detail)) },
            onStateChanged = { states.add(it) }
        )

        monitor.start(8080)
        assertEquals(1, registrar.registerCount)

        val listener = registrar.listener!!
        listener.onAvailable(
            "wifi-1",
            listOf(
                InetAddress.getByName("127.0.0.1"),
                InetAddress.getByName("169.254.5.6"),
                InetAddress.getByName("192.168.0.15")
            )
        )
        assertEquals("wifi-1", monitor.currentState().networkId)
        assertEquals("192.168.0.15", monitor.currentState().ipv4)
        assertEquals("http://192.168.0.15:8080/", monitor.currentState().activeLanUrl)

        // IP changes on same network -> URL updates, no re-register, no error event
        listener.onLinkPropertiesChanged(
            "wifi-1",
            listOf(InetAddress.getByName("192.168.0.99"))
        )
        assertEquals("http://192.168.0.99:8080/", monitor.currentState().activeLanUrl)
        assertEquals(1, registrar.registerCount)
        assertEquals(0, registrar.unregisterCount)
        assertTrue(events.isEmpty())
    }

    @Test
    fun onLostIgnoresNonActiveNetworkHandleDuringRoaming() {
        val registrar = FakeRegistrar()
        val events = mutableListOf<Triple<String, String, String>>()
        val monitor = WifiNetworkMonitor(
            registrar = registrar,
            onEvent = { code, level, detail -> events.add(Triple(code, level, detail)) }
        )

        monitor.start(8081)
        val listener = registrar.listener!!

        listener.onAvailable("wifi-old", listOf(InetAddress.getByName("192.168.1.10")))
        listener.onAvailable("wifi-new", listOf(InetAddress.getByName("192.168.1.20")))

        // Roaming drops the old handle -> must be ignored
        listener.onLost("wifi-old")
        assertEquals("wifi-new", monitor.currentState().networkId)
        assertEquals("192.168.1.20", monitor.currentState().ipv4)
        assertEquals("http://192.168.1.20:8081/", monitor.currentState().activeLanUrl)
        assertTrue(events.isEmpty())
    }

    @Test
    fun onLostOfActiveNetworkClearsUrlAndEmitsWifiDropped() {
        val registrar = FakeRegistrar()
        val events = mutableListOf<Triple<String, String, String>>()
        val monitor = WifiNetworkMonitor(
            registrar = registrar,
            onEvent = { code, level, detail -> events.add(Triple(code, level, detail)) }
        )

        monitor.start(8082)
        val listener = registrar.listener!!
        listener.onAvailable("wifi-active", listOf(InetAddress.getByName("10.0.0.5")))

        listener.onLost("wifi-active")
        assertNull(monitor.currentState().networkId)
        assertNull(monitor.currentState().ipv4)
        assertNull(monitor.currentState().activeLanUrl)
        assertEquals(1, events.size)
        assertEquals(LanStreamConstants.ERR_NET_WIFI_DROPPED, events[0].first)
        assertEquals("WARN", events[0].second)
    }

    @Test
    fun stopUnregistersAndClearsState() {
        val registrar = FakeRegistrar()
        val monitor = WifiNetworkMonitor(registrar = registrar)

        monitor.start(8080)
        registrar.listener!!.onAvailable("wifi-1", listOf(InetAddress.getByName("192.168.1.7")))
        monitor.stop()

        assertEquals(1, registrar.unregisterCount)
        assertNull(monitor.currentState().networkId)
        assertNull(monitor.currentState().activeLanUrl)
    }
}
