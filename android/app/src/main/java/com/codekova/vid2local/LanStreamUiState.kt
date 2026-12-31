package com.codekova.vid2local

/**
 * Estado inmutable de la UI Compose en el proceso principal.
 * Solo se sincroniza mediante IPC Binder con `:server`.
 */
data class LanStreamUiState(
    val serviceConnected: Boolean = false,
    val serverRunning: Boolean = false,
    val boundPort: Int? = null,
    val activeLanUrl: String? = null,
    val selectedUriString: String? = null,
    val selectedFileName: String? = null,
    val selectedUriPersisted: Boolean = false,
    val subtitleUriString: String? = null,
    val subtitleFileName: String? = null,
    val subtitleUriPersisted: Boolean = false,
    val sessionState: String = "Empty",
    val activeMediaConns: Int = 0,
    val batteryOptimizationRestricted: Boolean = false,
    val notificationPermissionGranted: Boolean = false,
    val notificationPermissionRequested: Boolean = false,
    val warnings: List<DiagnosticWarningDto> = emptyList(),
    val events: List<TelemetryEventDto> = emptyList(),
    val lastErrorCode: String? = null,
    val lastErrorMessage: String? = null,
    val lastSeq: Long = 0L,
    val droppedCount: Long = 0L,
    val pollIntervalMs: Long = LanStreamConstants.POLL_INTERVAL_DEFAULT_MS
)
