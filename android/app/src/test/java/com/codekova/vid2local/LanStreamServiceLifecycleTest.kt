package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class LanStreamServiceLifecycleTest {

    private class FakeClock(var nowMs: Long = 10_000L) : ClockPort {
        override fun nowEpochMs(): Long = nowMs
    }

    private class FakeWakeLock : WakeLockPort {
        var held: Boolean = false
        var acquireCount: Int = 0
        var releaseCount: Int = 0
        override fun setReferenceCounted(value: Boolean) {}
        override fun acquire(timeoutMs: Long) {
            acquireCount++
            held = true
        }
        override fun release() {
            releaseCount++
            held = false
        }
        override fun isHeld(): Boolean = held
    }

    private class FakeWifiLock : WifiLockPort {
        var held: Boolean = false
        var acquireCount: Int = 0
        var releaseCount: Int = 0
        override fun setReferenceCounted(value: Boolean) {}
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

    private class FakeNetworkMonitor : NetworkMonitorPort {
        var startedPort: Int? = null
        var stopCount: Int = 0
        var state: WifiNetworkState = WifiNetworkState()
        override fun start(boundPort: Int) {
            startedPort = boundPort
        }
        override fun stop() {
            stopCount++
        }
        override fun currentState(): WifiNetworkState = state
    }

    private class FakeEngine : NativeEnginePort {
        var initialized: Boolean = false
        var initCalls: Int = 0
        var stopServerCalls: Int = 0
        var lastLoadMediaArgs: LoadMediaArgs? = null
        var loadMediaResponse: String = """{"ok":true,"session_id":"s1","mode":"direct"}"""
        var throwOnLoadMedia: RuntimeException? = null
        var startServerResponse: String = """{"ok":true,"bound_port":8080}"""
        var snapshotResponse: String = """{"last_http_activity_epoch_ms":0}"""
        val recordedEvents: MutableList<Triple<String, String, String>> = mutableListOf()

        data class LoadMediaArgs(
            val videoFd: Int,
            val fileName: String,
            val subFd: Int,
            val subFileName: String?
        )

        override fun init(logLevel: Int): Int {
            initCalls++
            initialized = true
            return 0
        }

        override fun startServer(bindAddr: String?, portStart: Int, portEnd: Int): String {
            return startServerResponse
        }

        override fun loadMedia(
            videoFd: Int,
            fileName: String,
            subFd: Int,
            subFileName: String?
        ): String {
            lastLoadMediaArgs = LoadMediaArgs(videoFd, fileName, subFd, subFileName)
            throwOnLoadMedia?.let { throw it }
            return loadMediaResponse
        }

        override fun unloadMedia(): Int = 0

        override fun stopServer(): Int {
            stopServerCalls++
            return 0
        }

        override fun pollTelemetrySnapshot(sinceSeq: Long): String = snapshotResponse

        override fun recordAndroidEvent(code: String, level: String, detail: String): Int {
            recordedEvents.add(Triple(code, level, detail))
            return 0
        }
    }

    private class FakeDetachableFd(
        private val fdValue: Int = 42,
        private val throwOnDetach: Boolean = false
    ) : DetachableFd {
        var detached: Boolean = false
        var closed: Boolean = false

        override fun detachFd(): Int {
            if (throwOnDetach) {
                throw IllegalStateException("detach failed")
            }
            detached = true
            return fdValue
        }

        override fun close() {
            closed = true
        }
    }

    private data class Harness(
        val engine: FakeEngine,
        val wakeLock: FakeWakeLock,
        val wifiLock: FakeWifiLock,
        val monitor: FakeNetworkMonitor,
        val clock: FakeClock,
        val controller: LanStreamServiceController,
        val counters: Counters,
        val closedRawFds: MutableList<Int>
    )

    private class Counters {
        var repostCount: Int = 0
        var stopSelfCount: Int = 0
    }

    private fun createHarness(preInitialized: Boolean = false): Harness {
        val engine = FakeEngine().apply { initialized = preInitialized }
        val wake = FakeWakeLock()
        val wifi = FakeWifiLock()
        val clock = FakeClock(100_000L)
        val monitor = FakeNetworkMonitor()
        val counters = Counters()
        val closedRawFds = mutableListOf<Int>()
        val lockManager = WakeAndWifiLockManager(wake, wifi, clock)
        val controller = LanStreamServiceController(
            engine = engine,
            isEngineInitialized = { engine.initialized },
            lockManager = lockManager,
            networkMonitor = monitor,
            repostNotification = { counters.repostCount++ },
            stopSelfAction = { counters.stopSelfCount++ },
            closeRawFd = { fd -> closedRawFds.add(fd) }
        )
        return Harness(engine, wake, wifi, monitor, clock, controller, counters, closedRawFds)
    }

    @Test
    fun startServerInitializesAcquiresWifiLockAndStartsMonitor() {
        val h = createHarness(preInitialized = false)

        val result = h.controller.startServer(8080, 8090)

        assertTrue(result.contains(""""bound_port":8080"""))
        assertEquals(1, h.engine.initCalls)
        assertTrue(h.wifiLock.held)
        assertEquals(8080, h.monitor.startedPort)
        assertTrue(h.controller.isSessionActive)
    }

    @Test
    fun loadMediaBeforeInitClosesPfdWithoutDetaching() {
        val h = createHarness(preInitialized = false)
        val pfd = FakeDetachableFd(fdValue = 77)

        val result = h.controller.loadMedia(pfd, "movie.mp4")

        assertTrue(result.contains(LanStreamConstants.ERR_INTERNAL))
        assertFalse(pfd.detached)
        assertTrue(pfd.closed)
        assertNull(h.engine.lastLoadMediaArgs)
    }

    @Test
    fun loadMediaWithNullPfdReturnsOpenFailed() {
        val h = createHarness(preInitialized = true)

        val result = h.controller.loadMedia(null, "movie.mp4")

        assertTrue(result.contains(LanStreamConstants.ERR_SAF_OPEN_FAILED))
        assertNull(h.engine.lastLoadMediaArgs)
    }

    @Test
    fun loadMediaClosesPfdWhenDetachThrows() {
        val h = createHarness(preInitialized = true)
        val pfd = FakeDetachableFd(throwOnDetach = true)

        val result = h.controller.loadMedia(pfd, "movie.mp4")

        assertTrue(result.contains(LanStreamConstants.ERR_SAF_OPEN_FAILED))
        assertFalse(pfd.detached)
        assertTrue(pfd.closed)
    }

    @Test
    fun loadMediaTransfersOwnershipAndPassesNoSubtitleFd() {
        val h = createHarness(preInitialized = true)
        val pfd = FakeDetachableFd(fdValue = 99)

        val result = h.controller.loadMedia(pfd, "movie.mp4")

        assertTrue(result.contains(""""ok":true"""))
        assertTrue(pfd.detached)
        assertFalse(pfd.closed)
        assertEquals(
            FakeEngine.LoadMediaArgs(
                videoFd = 99,
                fileName = "movie.mp4",
                subFd = -1,
                subFileName = null
            ),
            h.engine.lastLoadMediaArgs
        )
        assertTrue(h.wakeLock.held)
    }

    @Test
    fun loadMediaTransfersBothVideoAndSubtitleOwnership() {
        val h = createHarness(preInitialized = true)
        val videoPfd = FakeDetachableFd(fdValue = 99)
        val subPfd = FakeDetachableFd(fdValue = 105)

        val result = h.controller.loadMedia(videoPfd, "movie.mp4", subPfd, "movie.es.srt")

        assertTrue(result.contains(""""ok":true"""))
        assertTrue(videoPfd.detached)
        assertFalse(videoPfd.closed)
        assertTrue(subPfd.detached)
        assertFalse(subPfd.closed)
        assertTrue(h.closedRawFds.isEmpty())
        assertEquals(
            FakeEngine.LoadMediaArgs(
                videoFd = 99,
                fileName = "movie.mp4",
                subFd = 105,
                subFileName = "movie.es.srt"
            ),
            h.engine.lastLoadMediaArgs
        )
        assertTrue(h.wakeLock.held)
    }

    @Test
    fun loadMediaBeforeInitClosesBothPfdsWithoutDetaching() {
        val h = createHarness(preInitialized = false)
        val videoPfd = FakeDetachableFd(fdValue = 77)
        val subPfd = FakeDetachableFd(fdValue = 78)

        val result = h.controller.loadMedia(videoPfd, "movie.mp4", subPfd, "movie.srt")

        assertTrue(result.contains(LanStreamConstants.ERR_INTERNAL))
        assertFalse(videoPfd.detached)
        assertTrue(videoPfd.closed)
        assertFalse(subPfd.detached)
        assertTrue(subPfd.closed)
        assertTrue(h.closedRawFds.isEmpty())
        assertNull(h.engine.lastLoadMediaArgs)
    }

    @Test
    fun loadMediaWithNullVideoPfdClosesSubPfd() {
        val h = createHarness(preInitialized = true)
        val subPfd = FakeDetachableFd(fdValue = 88)

        val result = h.controller.loadMedia(null, "movie.mp4", subPfd, "movie.srt")

        assertTrue(result.contains(LanStreamConstants.ERR_SAF_OPEN_FAILED))
        assertFalse(subPfd.detached)
        assertTrue(subPfd.closed)
        assertTrue(h.closedRawFds.isEmpty())
        assertNull(h.engine.lastLoadMediaArgs)
    }

    @Test
    fun loadMediaClosesDetachedVideoFdWhenSubDetachThrows() {
        val h = createHarness(preInitialized = true)
        val videoPfd = FakeDetachableFd(fdValue = 111)
        val subPfd = FakeDetachableFd(fdValue = 112, throwOnDetach = true)

        val result = h.controller.loadMedia(videoPfd, "movie.mp4", subPfd, "movie.srt")

        assertTrue(result.contains(LanStreamConstants.ERR_SAF_OPEN_FAILED))
        assertTrue(videoPfd.detached)
        assertFalse(videoPfd.closed)
        assertFalse(subPfd.detached)
        assertTrue(subPfd.closed)
        assertEquals(listOf(111), h.closedRawFds)
        assertNull(h.engine.lastLoadMediaArgs)
    }

    @Test
    fun loadMediaClosesBothDetachedRawFdsWhenEngineLoadMediaThrows() {
        val h = createHarness(preInitialized = true)
        h.engine.throwOnLoadMedia = RuntimeException("jni boom")
        val videoPfd = FakeDetachableFd(fdValue = 201)
        val subPfd = FakeDetachableFd(fdValue = 202)

        val result = h.controller.loadMedia(videoPfd, "movie.mp4", subPfd, "movie.srt")

        assertTrue(result.contains(LanStreamConstants.ERR_SAF_OPEN_FAILED))
        assertTrue(videoPfd.detached)
        assertTrue(subPfd.detached)
        assertFalse(videoPfd.closed)
        assertFalse(subPfd.closed)
        assertEquals(listOf(201, 202), h.closedRawFds)
    }

    @Test
    fun onTimeoutIgnoredBelowApi35() {
        val h = createHarness(preInitialized = true)
        h.controller.startServer(8080, 8090)

        h.controller.onTimeout(startId = 1, fgsType = 16, sdkInt = 34)

        assertTrue(h.engine.recordedEvents.isEmpty())
        assertEquals(0, h.engine.stopServerCalls)
        assertEquals(0, h.counters.stopSelfCount)
    }

    @Test
    fun onTimeoutOnApi35RecordsErrorStopsServerReleasesLocksAndCallsStopSelf() {
        val h = createHarness(preInitialized = true)
        h.controller.startServer(8080, 8090)
        h.controller.loadMedia(FakeDetachableFd(55), "video.mp4")

        h.controller.onTimeout(startId = 7, fgsType = 16, sdkInt = 35)

        assertEquals(1, h.engine.recordedEvents.size)
        assertEquals(LanStreamConstants.ERR_AND_FGS_TIMEOUT, h.engine.recordedEvents[0].first)
        assertEquals(1, h.engine.stopServerCalls)
        assertEquals(1, h.monitor.stopCount)
        assertFalse(h.wakeLock.held)
        assertFalse(h.wifiLock.held)
        assertEquals(1, h.counters.stopSelfCount)
        assertFalse(h.controller.isSessionActive)
    }

    @Test
    fun notificationDismissedRepostsOnlyWhileSessionIsActive() {
        val h = createHarness(preInitialized = true)

        // Inactive session -> do not repost
        h.controller.onNotificationDismissed()
        assertEquals(0, h.counters.repostCount)

        // Active session -> repost
        h.controller.startServer(8080, 8090)
        h.controller.onNotificationDismissed()
        assertEquals(1, h.counters.repostCount)

        // After stopServer -> do not repost
        h.controller.stopServer()
        h.controller.onNotificationDismissed()
        assertEquals(1, h.counters.repostCount)
    }

    @Test
    fun serviceDeclaresRequiredSecurityAndApi35Contracts() {
        val source = File("src/main/java/com/codekova/vid2local/LanStreamService.kt").readText()
        assertTrue(source.contains("PendingIntent.FLAG_IMMUTABLE"))
        assertTrue(source.contains("Context.RECEIVER_NOT_EXPORTED"))
        assertTrue(source.contains("Build.VERSION.SDK_INT >= 35"))
        assertTrue(source.contains(".setOngoing(true)"))
        assertTrue(source.contains("ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE"))
        assertFalse(source.contains("WIFI_MODE_FULL_HIGH_PERF"))
    }
}
