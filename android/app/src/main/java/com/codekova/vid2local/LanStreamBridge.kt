package com.codekova.vid2local

/**
 * Pure Kotlin bridge over [NativeLanStream] implementing [NativeEnginePort].
 *
 * Ensures `liblanstream.so` is loaded and initialized at most once before
 * exposing [isInitialized] as `true`. Must only be used from the `:server`
 * process; the UI process communicates strictly over Binder AIDL.
 */
class LanStreamBridge(
    private val driver: NativeDriver = DefaultNativeDriver
) : NativeEnginePort {

    /**
     * Low-level driver wrapping the 7 JNI entrypoints of [NativeLanStream].
     * Abstracted so pure JVM tests can verify initialization and delegation
     * without loading the native `.so`.
     */
    interface NativeDriver {
        fun loadLibrary()
        fun nativeInit(logLevel: Int): Int
        fun nativeStartServer(bindAddr: String?, portStart: Int, portEnd: Int): String
        fun nativeLoadMedia(
            videoFd: Int,
            fileName: String,
            subFd: Int,
            subFileName: String?
        ): String
        fun nativeUnloadMedia(): Int
        fun nativeStopServer(): Int
        fun nativePollTelemetrySnapshot(sinceSeq: Long): String
        fun nativeRecordAndroidEvent(code: String, level: String, detail: String): Int
    }

    @Volatile
    private var initialized: Boolean = false

    private val initLock = Any()

    fun isInitialized(): Boolean = initialized

    override fun init(logLevel: Int): Int {
        if (initialized) {
            return 0
        }
        synchronized(initLock) {
            if (initialized) {
                return 0
            }
            driver.loadLibrary()
            val result = driver.nativeInit(logLevel)
            if (result == 0) {
                initialized = true
            }
            return result
        }
    }

    override fun startServer(bindAddr: String?, portStart: Int, portEnd: Int): String {
        return driver.nativeStartServer(bindAddr, portStart, portEnd)
    }

    override fun loadMedia(
        videoFd: Int,
        fileName: String,
        subFd: Int,
        subFileName: String?
    ): String {
        return driver.nativeLoadMedia(videoFd, fileName, subFd, subFileName)
    }

    override fun unloadMedia(): Int {
        return driver.nativeUnloadMedia()
    }

    override fun stopServer(): Int {
        return driver.nativeStopServer()
    }

    override fun pollTelemetrySnapshot(sinceSeq: Long): String {
        return driver.nativePollTelemetrySnapshot(sinceSeq)
    }

    override fun recordAndroidEvent(code: String, level: String, detail: String): Int {
        return driver.nativeRecordAndroidEvent(code, level, detail)
    }

    /**
     * Polls the native telemetry snapshot and extracts `last_http_activity_epoch_ms`
     * without external JSON dependencies. Returns `0L` if missing or malformed.
     */
    fun pollLastHttpActivityEpochMs(): Long {
        val snapshotJson = pollTelemetrySnapshot(0L)
        return parseLastHttpActivityEpochMs(snapshotJson)
    }

    object DefaultNativeDriver : NativeDriver {
        override fun loadLibrary() {
            NativeLanStream.loadLibrary()
        }

        override fun nativeInit(logLevel: Int): Int {
            return NativeLanStream.nativeInit(logLevel)
        }

        override fun nativeStartServer(
            bindAddr: String?,
            portStart: Int,
            portEnd: Int
        ): String {
            return NativeLanStream.nativeStartServer(bindAddr, portStart, portEnd)
        }

        override fun nativeLoadMedia(
            videoFd: Int,
            fileName: String,
            subFd: Int,
            subFileName: String?
        ): String {
            return NativeLanStream.nativeLoadMedia(videoFd, fileName, subFd, subFileName)
        }

        override fun nativeUnloadMedia(): Int {
            return NativeLanStream.nativeUnloadMedia()
        }

        override fun nativeStopServer(): Int {
            return NativeLanStream.nativeStopServer()
        }

        override fun nativePollTelemetrySnapshot(sinceSeq: Long): String {
            return NativeLanStream.nativePollTelemetrySnapshot(sinceSeq)
        }

        override fun nativeRecordAndroidEvent(
            code: String,
            level: String,
            detail: String
        ): Int {
            return NativeLanStream.nativeRecordAndroidEvent(code, level, detail)
        }
    }

    companion object {
        private val LAST_HTTP_ACTIVITY_REGEX =
            Regex(""""last_http_activity_epoch_ms"\s*:\s*(\d+)""")

        fun parseLastHttpActivityEpochMs(snapshotJson: String): Long {
            if (snapshotJson.isBlank()) {
                return 0L
            }
            val match = LAST_HTTP_ACTIVITY_REGEX.find(snapshotJson) ?: return 0L
            return match.groupValues.getOrNull(1)?.toLongOrNull() ?: 0L
        }
    }
}
