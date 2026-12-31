package com.codekova.vid2local

object LanStreamConstants {
    const val DEFAULT_BIND_ADDR: String = "0.0.0.0"
    const val DEFAULT_PORT_START: Int = 8080
    const val DEFAULT_PORT_END: Int = 8090

    const val WAKE_LOCK_LEASE_MS: Long = 1_800_000L
    const val WAKE_LOCK_TICK_MS: Long = 60_000L
    const val HTTP_ACTIVITY_RENEW_WINDOW_MS: Long = 300_000L
    const val HTTP_ACTIVITY_RELEASE_IDLE_MS: Long = 900_000L

    const val POLL_INTERVAL_MIN_MS: Long = 250L
    const val POLL_INTERVAL_MAX_MS: Long = 500L
    const val POLL_INTERVAL_DEFAULT_MS: Long = 400L

    const val MAX_SUBTITLE_BYTES: Int = 10_485_760

    const val ERR_AND_NOTIFICATION_DENIED: String = "ERR_AND_NOTIFICATION_DENIED"
    const val ERR_AND_FGS_TIMEOUT: String = "ERR_AND_FGS_TIMEOUT"
    const val ERR_AND_BATTERY_RESTRICTED: String = "ERR_AND_BATTERY_RESTRICTED"
    const val ERR_NET_WIFI_DROPPED: String = "ERR_NET_WIFI_DROPPED"
    const val ERR_SAF_PERMISSION_REVOKED: String = "ERR_SAF_PERMISSION_REVOKED"
    const val ERR_SAF_OPEN_FAILED: String = "ERR_SAF_OPEN_FAILED"
    const val ERR_SAF_FD_NOT_REGULAR: String = "ERR_SAF_FD_NOT_REGULAR"
    const val ERR_SUB_TOO_LARGE: String = "ERR_SUB_TOO_LARGE"
    const val ERR_SUB_ENCODING_FALLBACK: String = "ERR_SUB_ENCODING_FALLBACK"
    const val ERR_SUB_PARSE_EMPTY: String = "ERR_SUB_PARSE_EMPTY"
    const val ERR_SUB_IMAGE_FORMAT_UNSUPPORTED: String = "ERR_SUB_IMAGE_FORMAT_UNSUPPORTED"
    const val ERR_SUB_TRACK_IGNORED_BY_TV: String = "ERR_SUB_TRACK_IGNORED_BY_TV"
    const val ERR_HTTP_PORT_EXHAUSTED: String = "ERR_HTTP_PORT_EXHAUSTED"
    const val ERR_INTERNAL: String = "ERR_INTERNAL"

    const val WARN_SAF_NON_PERSISTABLE: String = "WARN_SAF_NON_PERSISTABLE"
    const val WARN_SUB_IGNORED_IN_ACTIVE: String = "WARN_SUB_IGNORED_IN_ACTIVE"
    const val WARN_SUB_MICRODVD_FPS_FALLBACK: String = "WARN_SUB_MICRODVD_FPS_FALLBACK"
}

data class DiagnosticWarningDto(
    val code: String,
    val detail: String
)

data class StartServerResult(
    val ok: Boolean,
    val boundPort: Int? = null,
    val errorCode: String? = null,
    val message: String? = null
)

data class LoadMediaResult(
    val ok: Boolean,
    val sessionId: String? = null,
    val mode: String? = null,
    val codecSummary: String? = null,
    val warnings: List<DiagnosticWarningDto> = emptyList(),
    val errorCode: String? = null,
    val message: String? = null
)

data class TelemetryEventDto(
    val seq: Long,
    val epochMs: Long,
    val level: String,
    val code: String,
    val detail: String
)

data class TelemetrySnapshotDto(
    val oldestSeq: Long = 0L,
    val droppedCount: Long = 0L,
    val activeMediaConns: Int = 0,
    val lastHttpActivityEpochMs: Long = 0L,
    val sessionState: String = "Empty",
    val latestProbeJson: String? = null,
    val events: List<TelemetryEventDto> = emptyList()
)

data class WifiNetworkState(
    val networkId: String? = null,
    val ipv4: String? = null,
    val activeLanUrl: String? = null
)

interface NativeEnginePort {
    fun init(logLevel: Int): Int
    fun startServer(bindAddr: String?, portStart: Int, portEnd: Int): String
    fun loadMedia(videoFd: Int, fileName: String, subFd: Int, subFileName: String?): String
    fun unloadMedia(): Int
    fun stopServer(): Int
    fun pollTelemetrySnapshot(sinceSeq: Long): String
    fun recordAndroidEvent(code: String, level: String, detail: String): Int
}

interface WakeLockPort {
    fun setReferenceCounted(value: Boolean)
    fun acquire(timeoutMs: Long)
    fun release()
    fun isHeld(): Boolean
}

interface WifiLockPort {
    fun setReferenceCounted(value: Boolean)
    fun acquire()
    fun release()
    fun isHeld(): Boolean
}

interface NetworkMonitorPort {
    fun start(boundPort: Int)
    fun stop()
    fun currentState(): WifiNetworkState
}

interface BatteryStatusPort {
    fun isIgnoringBatteryOptimizations(): Boolean
}

interface SafResolverPort {
    fun takePersistableReadPermission(uriString: String)
    fun openReadOnlyFd(uriString: String): AutoCloseable?
    fun queryDisplayName(uriString: String): String?
}

interface ClockPort {
    fun nowEpochMs(): Long
}
