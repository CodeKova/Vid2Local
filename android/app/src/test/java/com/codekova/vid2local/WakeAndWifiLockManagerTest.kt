package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class WakeAndWifiLockManagerTest {

    private class FakeClock(var nowMs: Long) : ClockPort {
        override fun nowEpochMs(): Long = nowMs
    }

    private class FakeWakeLock : WakeLockPort {
        var referenceCountedCalls: MutableList<Boolean> = mutableListOf()
        var acquireTimeouts: MutableList<Long> = mutableListOf()
        var releaseCount: Int = 0
        private var held: Boolean = false

        override fun setReferenceCounted(value: Boolean) {
            referenceCountedCalls.add(value)
        }

        override fun acquire(timeoutMs: Long) {
            acquireTimeouts.add(timeoutMs)
            held = true
        }

        override fun release() {
            releaseCount++
            held = false
        }

        override fun isHeld(): Boolean = held
    }

    private class FakeWifiLock : WifiLockPort {
        var referenceCountedCalls: MutableList<Boolean> = mutableListOf()
        var acquireCount: Int = 0
        var releaseCount: Int = 0
        private var held: Boolean = false

        override fun setReferenceCounted(value: Boolean) {
            referenceCountedCalls.add(value)
        }

        override fun acquire() {
            acquireCount++
            held = true
        }

        override fun release() {
            releaseCount++
            held = false
        }

        override fun isHeld(): Boolean = held
    }

    @Test
    fun initDisablesReferenceCountingOnBothLocks() {
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(1_000L)

        WakeAndWifiLockManager(wake, wifi, clock)

        assertEquals(listOf(false), wake.referenceCountedCalls)
        assertEquals(listOf(false), wifi.referenceCountedCalls)
    }

    @Test
    fun onMediaLoadedAndOnUiForegroundAcquireWithThirtyMinuteLease() {
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(10_000L)
        val manager = WakeAndWifiLockManager(wake, wifi, clock)

        manager.onMediaLoaded()
        assertTrue(manager.isWakeLockHeld())
        assertEquals(listOf(LanStreamConstants.WAKE_LOCK_LEASE_MS), wake.acquireTimeouts)

        manager.releaseWakeLock()
        assertFalse(manager.isWakeLockHeld())

        clock.nowMs = 20_000L
        manager.onUiForeground()
        assertTrue(manager.isWakeLockHeld())
        assertEquals(
            listOf(LanStreamConstants.WAKE_LOCK_LEASE_MS, LanStreamConstants.WAKE_LOCK_LEASE_MS),
            wake.acquireTimeouts
        )
    }

    @Test
    fun maintenanceTickRenewsWithinFiveMinutesAndLeavesDeadbandUnchanged() {
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(1_000_000L)
        val manager = WakeAndWifiLockManager(wake, wifi, clock)

        manager.onMediaLoaded()
        assertEquals(1, wake.acquireTimeouts.size)

        // Exactly 5 min idle -> renew
        clock.nowMs = 1_000_000L + LanStreamConstants.HTTP_ACTIVITY_RENEW_WINDOW_MS
        val renewAction = manager.onMaintenanceTick(lastHttpActivityEpochMs = 1_000_000L)
        assertEquals(WakeAndWifiLockManager.TickAction.RENEWED, renewAction)
        assertTrue(manager.isWakeLockHeld())
        assertEquals(2, wake.acquireTimeouts.size)

        // 10 min idle -> deadband (5 min, 15 min] -> unchanged
        clock.nowMs = 1_000_000L + 600_000L
        val deadbandAction = manager.onMaintenanceTick(lastHttpActivityEpochMs = 1_000_000L)
        assertEquals(WakeAndWifiLockManager.TickAction.NONE, deadbandAction)
        assertTrue(manager.isWakeLockHeld())
        assertEquals(2, wake.acquireTimeouts.size)
        assertEquals(0, wake.releaseCount)
    }

    @Test
    fun maintenanceTickReleasesAfterFifteenMinutesAndReacquiresOnRecentActivity() {
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(1_000_000L)
        val manager = WakeAndWifiLockManager(wake, wifi, clock)

        manager.onMediaLoaded()

        // 15 min + 1 ms idle -> release
        clock.nowMs = 1_000_000L + LanStreamConstants.HTTP_ACTIVITY_RELEASE_IDLE_MS + 1L
        val releaseAction = manager.onMaintenanceTick(lastHttpActivityEpochMs = 1_000_000L)
        assertEquals(WakeAndWifiLockManager.TickAction.RELEASED, releaseAction)
        assertFalse(manager.isWakeLockHeld())
        assertEquals(1, wake.releaseCount)

        // Next tick still idle -> no duplicate release
        clock.nowMs += LanStreamConstants.WAKE_LOCK_TICK_MS
        val stillIdleAction = manager.onMaintenanceTick(lastHttpActivityEpochMs = 1_000_000L)
        assertEquals(WakeAndWifiLockManager.TickAction.NONE, stillIdleAction)
        assertEquals(1, wake.releaseCount)

        // Recent HTTP activity resumes -> re-acquire immediately
        val resumedActivityMs = clock.nowMs - 30_000L
        val reacquireAction = manager.onMaintenanceTick(lastHttpActivityEpochMs = resumedActivityMs)
        assertEquals(WakeAndWifiLockManager.TickAction.ACQUIRED, reacquireAction)
        assertTrue(manager.isWakeLockHeld())
        assertEquals(2, wake.acquireTimeouts.size)
    }

    @Test
    fun maintenanceTickWithZeroHttpActivityUsesExplicitAcquireTimestamp() {
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(500_000L)
        val manager = WakeAndWifiLockManager(wake, wifi, clock)

        manager.onMediaLoaded()

        // 60 s after loadMedia before any TV request arrives -> keep alive
        clock.nowMs = 560_000L
        assertEquals(WakeAndWifiLockManager.TickAction.RENEWED, manager.onMaintenanceTick(0L))
        assertTrue(manager.isWakeLockHeld())

        // > 15 min after loadMedia with still no HTTP activity -> release
        clock.nowMs = 500_000L + LanStreamConstants.HTTP_ACTIVITY_RELEASE_IDLE_MS + 10_000L
        assertEquals(WakeAndWifiLockManager.TickAction.RELEASED, manager.onMaintenanceTick(0L))
        assertFalse(manager.isWakeLockHeld())
    }

    @Test
    fun wifiLockAcquireAndReleaseAllAreIdempotent() {
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(1_000L)
        val manager = WakeAndWifiLockManager(wake, wifi, clock)

        manager.onMediaLoaded()
        manager.acquireWifiLock()
        manager.acquireWifiLock()

        assertTrue(manager.isWakeLockHeld())
        assertTrue(manager.isWifiLockHeld())
        assertEquals(1, wifi.acquireCount)

        manager.releaseAll()
        assertFalse(manager.isWakeLockHeld())
        assertFalse(manager.isWifiLockHeld())
        assertEquals(1, wake.releaseCount)
        assertEquals(1, wifi.releaseCount)

        // Calling releaseAll() again is a safe no-op
        manager.releaseAll()
        assertEquals(1, wake.releaseCount)
        assertEquals(1, wifi.releaseCount)
    }

    @Test
    fun usesLowLatencyWifiModeAndNeverHighPerf() {
        val sourceFile = File("src/main/java/com/codekova/vid2local/WakeAndWifiLockManager.kt")
        val content = sourceFile.readText()
        assertTrue(
            "Expected WIFI_MODE_FULL_LOW_LATENCY in WakeAndWifiLockManager.kt",
            content.contains("WIFI_MODE_FULL_LOW_LATENCY")
        )
        assertFalse(
            "Forbidden WIFI_MODE_FULL_HIGH_PERF found in WakeAndWifiLockManager.kt",
            content.contains("WIFI_MODE_FULL_HIGH_PERF")
        )
    }
}
