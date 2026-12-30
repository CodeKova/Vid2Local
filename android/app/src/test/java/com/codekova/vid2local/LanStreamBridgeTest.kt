package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class LanStreamBridgeTest {

    private class FakeNativeDriver(
        var initReturnCode: Int = 0,
        var startServerReturn: String = """{"ok":true,"bound_port":8080}""",
        var loadMediaReturn: String = """{"ok":true,"session_id":"abc","mode":"direct"}""",
        var unloadMediaReturn: Int = 0,
        var stopServerReturn: Int = 0,
        var pollSnapshotReturn: String = """{"oldest_seq":1,"last_http_activity_epoch_ms":1700000001234,"events":[]}""",
        var recordEventReturn: Int = 0
    ) : LanStreamBridge.NativeDriver {
        var loadLibraryCalls: Int = 0
        var initCalls: Int = 0
        var lastInitLogLevel: Int? = null
        var lastStartArgs: Triple<String?, Int, Int>? = null
        var lastLoadArgs: List<Any?>? = null
        var unloadCalls: Int = 0
        var stopCalls: Int = 0
        var lastPollSinceSeq: Long? = null
        var lastRecordedEvent: Triple<String, String, String>? = null

        override fun loadLibrary() {
            loadLibraryCalls += 1
        }

        override fun nativeInit(logLevel: Int): Int {
            initCalls += 1
            lastInitLogLevel = logLevel
            return initReturnCode
        }

        override fun nativeStartServer(bindAddr: String?, portStart: Int, portEnd: Int): String {
            lastStartArgs = Triple(bindAddr, portStart, portEnd)
            return startServerReturn
        }

        override fun nativeLoadMedia(
            videoFd: Int,
            fileName: String,
            subFd: Int,
            subFileName: String?
        ): String {
            lastLoadArgs = listOf(videoFd, fileName, subFd, subFileName)
            return loadMediaReturn
        }

        override fun nativeUnloadMedia(): Int {
            unloadCalls += 1
            return unloadMediaReturn
        }

        override fun nativeStopServer(): Int {
            stopCalls += 1
            return stopServerReturn
        }

        override fun nativePollTelemetrySnapshot(sinceSeq: Long): String {
            lastPollSinceSeq = sinceSeq
            return pollSnapshotReturn
        }

        override fun nativeRecordAndroidEvent(code: String, level: String, detail: String): Int {
            lastRecordedEvent = Triple(code, level, detail)
            return recordEventReturn
        }
    }

    @Test
    fun initCallsLoadLibraryAndNativeInitOnlyOnceOnSuccess() {
        val driver = FakeNativeDriver(initReturnCode = 0)
        val bridge = LanStreamBridge(driver)

        assertFalse(bridge.isInitialized())
        assertEquals(0, driver.loadLibraryCalls)
        assertEquals(0, driver.initCalls)

        assertEquals(0, bridge.init(2))
        assertTrue(bridge.isInitialized())
        assertEquals(1, driver.loadLibraryCalls)
        assertEquals(1, driver.initCalls)
        assertEquals(2, driver.lastInitLogLevel)

        // Second init must be a no-op
        assertEquals(0, bridge.init(4))
        assertTrue(bridge.isInitialized())
        assertEquals(1, driver.loadLibraryCalls)
        assertEquals(1, driver.initCalls)
        assertEquals(2, driver.lastInitLogLevel)
    }

    @Test
    fun initKeepsInitializedFalseWhenNativeInitFails() {
        val driver = FakeNativeDriver(initReturnCode = -1)
        val bridge = LanStreamBridge(driver)

        assertEquals(-1, bridge.init(3))
        assertFalse(bridge.isInitialized())
        assertEquals(1, driver.initCalls)

        // Retry allowed when previous init failed
        driver.initReturnCode = 0
        assertEquals(0, bridge.init(3))
        assertTrue(bridge.isInitialized())
        assertEquals(2, driver.initCalls)
    }

    @Test
    fun delegatesAllSevenJniFunctionsWithExactArguments() {
        val driver = FakeNativeDriver()
        val bridge = LanStreamBridge(driver)

        assertEquals(0, bridge.init(1))

        val startJson = bridge.startServer("0.0.0.0", 8080, 8090)
        assertEquals(driver.startServerReturn, startJson)
        assertEquals(Triple("0.0.0.0", 8080, 8090), driver.lastStartArgs)

        val loadJson = bridge.loadMedia(42, "movie.mp4", -1, null)
        assertEquals(driver.loadMediaReturn, loadJson)
        assertEquals(listOf(42, "movie.mp4", -1, null), driver.lastLoadArgs)

        assertEquals(0, bridge.unloadMedia())
        assertEquals(1, driver.unloadCalls)

        assertEquals(0, bridge.stopServer())
        assertEquals(1, driver.stopCalls)

        val snap = bridge.pollTelemetrySnapshot(17L)
        assertEquals(driver.pollSnapshotReturn, snap)
        assertEquals(17L, driver.lastPollSinceSeq)

        assertEquals(
            0,
            bridge.recordAndroidEvent(
                LanStreamConstants.ERR_NET_WIFI_DROPPED,
                "WARN",
                "wifi lost"
            )
        )
        assertEquals(
            Triple(LanStreamConstants.ERR_NET_WIFI_DROPPED, "WARN", "wifi lost"),
            driver.lastRecordedEvent
        )
    }

    @Test
    fun pollLastHttpActivityEpochMsParsesSnapshotJsonWithoutExternalLibs() {
        val driver = FakeNativeDriver(
            pollSnapshotReturn = """{"oldest_seq":0,"dropped_count":0,"last_http_activity_epoch_ms": 1735600000123,"session_state":"Active"}"""
        )
        val bridge = LanStreamBridge(driver)

        assertEquals(1735600000123L, bridge.pollLastHttpActivityEpochMs())
        assertEquals(0L, driver.lastPollSinceSeq)

        assertEquals(0L, LanStreamBridge.parseLastHttpActivityEpochMs(""))
        assertEquals(0L, LanStreamBridge.parseLastHttpActivityEpochMs("{}"))
        assertEquals(
            0L,
            LanStreamBridge.parseLastHttpActivityEpochMs("""{"last_http_activity_epoch_ms":null}""")
        )
        assertEquals(
            0L,
            LanStreamBridge.parseLastHttpActivityEpochMs("""{"last_http_activity_epoch_ms":-5}""")
        )
        assertEquals(
            987654L,
            LanStreamBridge.parseLastHttpActivityEpochMs("""{"last_http_activity_epoch_ms":987654}""")
        )
    }

    @Test
    fun uiLayerFilesDoNotLoadNativeLibrary() {
        assertTrue(containsNativeLoad("System.loadLibrary(\"lanstream\")"))
        assertTrue(containsNativeLoad("NativeLanStream.loadLibrary()"))
        assertFalse(containsNativeLoad("class MainActivity { fun render() {} }"))

        val uiFileNames = listOf(
            "MainActivity.kt",
            "SafDocumentHelper.kt",
            "TelemetryPoller.kt",
            "BatteryOptimizationAuditor.kt"
        )
        val sourceDir = resolveMainSourceDir()
        uiFileNames.forEach { fileName ->
            val file = File(sourceDir, fileName)
            if (file.exists()) {
                val content = file.readText()
                assertFalse(
                    "UI-layer file $fileName must not load liblanstream.so directly",
                    containsNativeLoad(content)
                )
            }
        }
    }

    private fun containsNativeLoad(source: String): Boolean {
        return source.contains("System.loadLibrary") ||
            source.contains("NativeLanStream.loadLibrary")
    }

    private fun resolveMainSourceDir(): File {
        val candidates = listOf(
            File("src/main/java/com/codekova/vid2local"),
            File("android/app/src/main/java/com/codekova/vid2local")
        )
        return candidates.firstOrNull { it.isDirectory } ?: candidates.first()
    }
}
