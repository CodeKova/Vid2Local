package com.codekova.vid2local

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat

/**
 * Actividad principal de la UI Compose en el proceso por defecto.
 * Se comunica con `:server` exclusivamente mediante Binder AIDL.
 */
class MainActivity : ComponentActivity() {

    private var uiState by mutableStateOf(LanStreamUiState())
    private var boundService: ILanStreamService? = null
    private var serviceBound: Boolean = false
    private var pendingNotificationDeniedEvent: Boolean = false
    private var pendingBatteryAudit: Boolean = false

    private lateinit var safHelper: SafDocumentHelper
    private lateinit var batteryAuditor: BatteryOptimizationAuditor
    private lateinit var telemetryPoller: TelemetryPoller
    private lateinit var pollerScheduler: ExecutorPollerScheduler

    private val serviceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val aidl = ILanStreamService.Stub.asInterface(service)
            boundService = aidl
            serviceBound = true
            uiState = uiState.copy(serviceConnected = true)

            runCatching { aidl.onUiForeground() }

            if (pendingNotificationDeniedEvent) {
                pendingNotificationDeniedEvent = false
                emitAndroidEvent(
                    LanStreamConstants.ERR_AND_NOTIFICATION_DENIED,
                    "WARN",
                    "Permiso POST_NOTIFICATIONS denegado por el usuario."
                )
            }
            if (pendingBatteryAudit) {
                pendingBatteryAudit = false
                refreshBatteryOptimizationStatus()
            }

            runCatching { aidl.activeLanUrl }.getOrNull()?.let { url ->
                if (url.isNotBlank()) {
                    uiState = uiState.copy(activeLanUrl = url)
                }
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            boundService = null
            serviceBound = false
            uiState = uiState.copy(serviceConnected = false)
        }
    }

    private val notificationPermissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        uiState = uiState.copy(
            notificationPermissionGranted = granted,
            notificationPermissionRequested = true
        )
        if (!granted) {
            emitOrQueueNotificationDenied()
        }
    }

    private val openDocumentLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        if (result.resultCode != RESULT_OK) {
            return@registerForActivityResult
        }
        val uri = result.data?.data ?: return@registerForActivityResult
        val pickResult = safHelper.persistReadPermission(uri.toString())
        uiState = uiState.copy(
            selectedUriString = pickResult.uriString,
            selectedFileName = pickResult.displayName,
            selectedUriPersisted = pickResult.isPersisted,
            warnings = (uiState.warnings + pickResult.warnings).takeLast(12)
        )
        sendSelectedMediaToService(
            videoUriString = pickResult.uriString,
            videoPreviouslyPersisted = pickResult.isPersisted,
            subUriString = uiState.subtitleUriString,
            subPreviouslyPersisted = uiState.subtitleUriPersisted
        )
    }

    private val openSubtitleLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        if (result.resultCode != RESULT_OK) {
            return@registerForActivityResult
        }
        val uri = result.data?.data ?: return@registerForActivityResult
        val pickResult = safHelper.persistReadPermission(uri.toString())
        uiState = uiState.copy(
            subtitleUriString = pickResult.uriString,
            subtitleFileName = pickResult.displayName,
            subtitleUriPersisted = pickResult.isPersisted,
            warnings = (uiState.warnings + pickResult.warnings).takeLast(12)
        )
        val videoUri = uiState.selectedUriString
        if (!videoUri.isNullOrBlank()) {
            sendSelectedMediaToService(
                videoUriString = videoUri,
                videoPreviouslyPersisted = uiState.selectedUriPersisted,
                subUriString = pickResult.uriString,
                subPreviouslyPersisted = pickResult.isPersisted
            )
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        CrashReporter.readLastCrash(this)?.let { previousCrash ->
            setContentView(
                CrashReporter.buildFallbackView(this, previousCrash) {
                    recreate()
                }
            )
            return
        }

        try {
            runCatching { enableEdgeToEdge() }

            safHelper = SafDocumentHelper(
                resolver = AndroidSafResolver(this),
                onWarning = { warning ->
                    runOnUiThread {
                        uiState = uiState.copy(
                            warnings = (uiState.warnings + warning).takeLast(12)
                        )
                    }
                }
            )

            batteryAuditor = BatteryOptimizationAuditor.forAndroid(this) { code, level, detail ->
                emitAndroidEvent(code, level, detail)
            }

            pollerScheduler = ExecutorPollerScheduler()
            telemetryPoller = TelemetryPoller(
                requestedIntervalMs = LanStreamConstants.POLL_INTERVAL_DEFAULT_MS,
                fetchSnapshotJson = { sinceSeq ->
                    runCatching { boundService?.pollTelemetrySnapshot(sinceSeq) }.getOrNull().orEmpty()
                },
                onSnapshot = { snapshot, nextSinceSeq ->
                    val activeUrl = runCatching { boundService?.activeLanUrl }.getOrNull()
                    runOnUiThread {
                        val mergedEvents = if (snapshot.events.isNotEmpty()) {
                            (uiState.events + snapshot.events)
                                .distinctBy { it.seq }
                                .takeLast(40)
                        } else {
                            uiState.events
                        }
                        uiState = uiState.copy(
                            sessionState = snapshot.sessionState,
                            activeMediaConns = snapshot.activeMediaConns,
                            droppedCount = snapshot.droppedCount,
                            lastSeq = nextSinceSeq,
                            events = mergedEvents,
                            activeLanUrl = activeUrl?.takeIf { it.isNotBlank() } ?: uiState.activeLanUrl
                        )
                    }
                },
                scheduler = pollerScheduler
            )

            val notificationGranted = hasNotificationPermission()
            uiState = uiState.copy(notificationPermissionGranted = notificationGranted)

            setContent {
                MaterialTheme {
                    Vid2LocalScreen(
                        state = uiState,
                        onStartServer = { startLanServer() },
                        onStopServer = { stopLanServer() },
                        onPickVideo = { openDocumentLauncher.launch(SafDocumentHelper.createOpenDocumentIntent()) },
                        onPickSubtitle = { openSubtitleLauncher.launch(SafDocumentHelper.createOpenDocumentIntent()) },
                        onClearSubtitle = { clearSelectedSubtitle() },
                        onCopyUrl = { url -> copyToClipboard(url) },
                        onOpenBatterySettings = { launchBatteryOptimizationSettings() },
                        onRequestNotificationPermission = {
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                runCatching {
                                    notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                                }
                            }
                        }
                    )
                }
            }

            window.decorView.post {
                runCatching { bindLanStreamService() }.onFailure { ex ->
                    uiState = uiState.copy(
                        lastErrorCode = LanStreamConstants.ERR_INTERNAL,
                        lastErrorMessage = ex.message ?: "No se pudo enlazar el servicio :server."
                    )
                }
                if (!notificationGranted && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    runCatching {
                        notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                    }
                }
            }
        } catch (t: Throwable) {
            CrashReporter.saveCrash(this, "MainActivity.onCreate", t)
            val report = CrashReporter.readLastCrash(this) ?: t.stackTraceToString()
            setContentView(
                CrashReporter.buildFallbackView(this, report) {
                    recreate()
                }
            )
        }
    }

    override fun onStart() {
        super.onStart()
        if (::telemetryPoller.isInitialized) {
            telemetryPoller.start()
        }
        runCatching { boundService?.onUiForeground() }
        refreshBatteryOptimizationStatus()
    }

    override fun onStop() {
        if (::telemetryPoller.isInitialized) {
            telemetryPoller.stop()
        }
        super.onStop()
    }

    override fun onDestroy() {
        if (::telemetryPoller.isInitialized) {
            telemetryPoller.stop()
        }
        if (::pollerScheduler.isInitialized) {
            pollerScheduler.shutdown()
        }
        if (serviceBound) {
            runCatching { unbindService(serviceConnection) }
            serviceBound = false
        }
        boundService = null
        super.onDestroy()
    }

    private fun bindLanStreamService() {
        val intent = Intent(this, LanStreamService::class.java)
        bindService(intent, serviceConnection, Context.BIND_AUTO_CREATE)
    }

    private fun startLanServer() {
        val serviceIntent = Intent(this, LanStreamService::class.java)
        ContextCompat.startForegroundService(this, serviceIntent)
        val service = boundService
        if (service == null) {
            uiState = uiState.copy(
                lastErrorCode = LanStreamConstants.ERR_INTERNAL,
                lastErrorMessage = "Servicio :server aún no conectado."
            )
            return
        }

        val responseJson = runCatching {
            service.startServer(
                LanStreamConstants.DEFAULT_PORT_START,
                LanStreamConstants.DEFAULT_PORT_END
            )
        }.getOrElse { ex ->
            uiState = uiState.copy(
                lastErrorCode = LanStreamConstants.ERR_INTERNAL,
                lastErrorMessage = ex.message ?: "Error al iniciar el servidor LAN."
            )
            return
        }

        val port = Regex(""""bound_port"\s*:\s*(\d+)""").find(responseJson)?.groupValues?.get(1)?.toIntOrNull()
        val ok = Regex(""""ok"\s*:\s*true""").containsMatchIn(responseJson)
        val errCode = Regex(""""error_code"\s*:\s*"([^"]+)"""").find(responseJson)?.groupValues?.get(1)
        val activeUrl = runCatching { service.activeLanUrl }.getOrNull()

        uiState = uiState.copy(
            serverRunning = ok,
            boundPort = port ?: uiState.boundPort,
            activeLanUrl = activeUrl?.takeIf { it.isNotBlank() } ?: uiState.activeLanUrl,
            lastErrorCode = if (ok) null else (errCode ?: LanStreamConstants.ERR_INTERNAL),
            lastErrorMessage = if (ok) null else responseJson
        )
        refreshBatteryOptimizationStatus()
    }

    private fun stopLanServer() {
        val service = boundService ?: return
        runCatching { service.stopServer() }
        uiState = uiState.copy(
            serverRunning = false,
            boundPort = null,
            activeLanUrl = null,
            sessionState = "Empty",
            activeMediaConns = 0
        )
    }

    private fun clearSelectedSubtitle() {
        uiState = uiState.copy(
            subtitleUriString = null,
            subtitleFileName = null,
            subtitleUriPersisted = false
        )
        val videoUri = uiState.selectedUriString
        if (!videoUri.isNullOrBlank()) {
            sendSelectedMediaToService(
                videoUriString = videoUri,
                videoPreviouslyPersisted = uiState.selectedUriPersisted,
                subUriString = null,
                subPreviouslyPersisted = false
            )
        }
    }

    private fun sendSelectedMediaToService(
        videoUriString: String,
        videoPreviouslyPersisted: Boolean,
        subUriString: String? = null,
        subPreviouslyPersisted: Boolean = false
    ) {
        val service = boundService
        if (service == null) {
            uiState = uiState.copy(
                lastErrorCode = LanStreamConstants.ERR_INTERNAL,
                lastErrorMessage = "Conectá el servicio :server antes de cargar el video."
            )
            return
        }

        val openResult = safHelper.openAndSendParcelFds(
            videoUriString = videoUriString,
            videoPreviouslyPersisted = videoPreviouslyPersisted,
            subUriString = subUriString,
            subPreviouslyPersisted = subPreviouslyPersisted
        ) { videoPfd, videoName, subPfd, subName ->
            service.loadMedia(videoPfd, videoName, subPfd, subName)
        }

        when (openResult) {
            is SafOpenResult.Success -> {
                uiState = uiState.copy(
                    selectedFileName = openResult.displayName,
                    lastErrorCode = null,
                    lastErrorMessage = null
                )
            }

            is SafOpenResult.Error -> {
                emitAndroidEvent(openResult.errorCode, "ERROR", openResult.message)
                uiState = uiState.copy(
                    lastErrorCode = openResult.errorCode,
                    lastErrorMessage = openResult.message
                )
            }
        }
    }

    private fun refreshBatteryOptimizationStatus() {
        if (!::batteryAuditor.isInitialized) {
            return
        }
        if (boundService == null) {
            pendingBatteryAudit = true
            val restricted = getSystemService(android.os.PowerManager::class.java)
                ?.let { !it.isIgnoringBatteryOptimizations(packageName) }
                ?: false
            uiState = uiState.copy(batteryOptimizationRestricted = restricted)
            return
        }
        val ignoring = batteryAuditor.audit()
        uiState = uiState.copy(batteryOptimizationRestricted = !ignoring)
    }

    private fun launchBatteryOptimizationSettings() {
        val intent = batteryAuditor.buildIntent { candidate ->
            candidate.resolveActivity(packageManager) != null
        }
        runCatching { startActivity(intent) }
    }

    private fun hasNotificationPermission(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return true
        }
        return ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.POST_NOTIFICATIONS
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun emitOrQueueNotificationDenied() {
        if (boundService != null) {
            emitAndroidEvent(
                LanStreamConstants.ERR_AND_NOTIFICATION_DENIED,
                "WARN",
                "Permiso POST_NOTIFICATIONS denegado por el usuario."
            )
        } else {
            pendingNotificationDeniedEvent = true
        }
    }

    private fun emitAndroidEvent(code: String, level: String, detail: String) {
        runCatching {
            boundService?.recordAndroidEvent(code, level, detail)
        }
    }

    private fun copyToClipboard(url: String) {
        val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        clipboard.setPrimaryClip(ClipData.newPlainText("Vid2Local LAN URL", url))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Vid2LocalScreen(
    state: LanStreamUiState,
    onStartServer: () -> Unit,
    onStopServer: () -> Unit,
    onPickVideo: () -> Unit,
    onPickSubtitle: () -> Unit,
    onClearSubtitle: () -> Unit,
    onCopyUrl: (String) -> Unit,
    onOpenBatterySettings: () -> Unit,
    onRequestNotificationPermission: () -> Unit
) {
    Scaffold(
        modifier = Modifier.fillMaxSize(),
        topBar = {
            TopAppBar(
                title = { Text("Vid2Local LAN") }
            )
        }
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(12.dp)) {
                    Text(
                        text = "Estado :server: ${if (state.serverRunning) "Activo" else "Detenido"}",
                        style = MaterialTheme.typography.titleMedium
                    )
                    Text(
                        text = "Sesión: ${state.sessionState} | Conexiones: ${state.activeMediaConns} | seq: ${state.lastSeq}",
                        style = MaterialTheme.typography.bodySmall
                    )
                    Spacer(modifier = Modifier.height(6.dp))
                    val urlText = state.activeLanUrl ?: "Sin URL Wi-Fi LAN disponible"
                    Text(text = urlText, style = MaterialTheme.typography.bodyMedium)
                    state.activeLanUrl?.let { url ->
                        Spacer(modifier = Modifier.height(6.dp))
                        OutlinedButton(onClick = { onCopyUrl(url) }) {
                            Text("Copiar URL")
                        }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Button(
                    onClick = onStartServer,
                    modifier = Modifier.weight(1f),
                    enabled = !state.serverRunning
                ) {
                    Text("Iniciar servidor")
                }
                OutlinedButton(
                    onClick = onStopServer,
                    modifier = Modifier.weight(1f),
                    enabled = state.serverRunning
                ) {
                    Text("Detener")
                }
            }

            Button(
                onClick = onPickVideo,
                modifier = Modifier.fillMaxWidth()
            ) {
                Text(state.selectedFileName?.let { "Video: $it" } ?: "Seleccionar video SAF")
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedButton(
                    onClick = onPickSubtitle,
                    modifier = Modifier.weight(1f)
                ) {
                    Text(state.subtitleFileName?.let { "Sub: $it" } ?: "Subtítulo opcional SAF")
                }
                if (state.subtitleUriString != null) {
                    OutlinedButton(onClick = onClearSubtitle) {
                        Text("Quitar")
                    }
                }
            }

            if (state.batteryOptimizationRestricted) {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(
                        containerColor = MaterialTheme.colorScheme.errorContainer
                    )
                ) {
                    Column(modifier = Modifier.padding(12.dp)) {
                        Text(
                            text = LanStreamConstants.ERR_AND_BATTERY_RESTRICTED,
                            style = MaterialTheme.typography.titleSmall
                        )
                        Text(
                            text = "La optimización de batería One UI puede cortar el streaming en segundo plano.",
                            style = MaterialTheme.typography.bodySmall
                        )
                        Spacer(modifier = Modifier.height(6.dp))
                        OutlinedButton(onClick = onOpenBatterySettings) {
                            Text("Ajustar batería")
                        }
                    }
                }
            }

            if (!state.notificationPermissionGranted) {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(
                        containerColor = MaterialTheme.colorScheme.secondaryContainer
                    )
                ) {
                    Column(modifier = Modifier.padding(12.dp)) {
                        Text(
                            text = "POST_NOTIFICATIONS pendiente/denegado",
                            style = MaterialTheme.typography.titleSmall
                        )
                        Spacer(modifier = Modifier.height(6.dp))
                        OutlinedButton(onClick = onRequestNotificationPermission) {
                            Text("Permitir notificaciones")
                        }
                    }
                }
            }

            state.lastErrorCode?.let { code ->
                Text(
                    text = "Último error: $code ${state.lastErrorMessage.orEmpty()}",
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall
                )
            }

            Text(
                text = "Telemetría / Eventos",
                style = MaterialTheme.typography.titleSmall
            )
            LazyColumn(
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                items(state.events, key = { it.seq }) { event ->
                    Text(
                        text = "[${event.seq}] ${event.level} ${event.code}: ${event.detail}",
                        style = MaterialTheme.typography.bodySmall
                    )
                }
            }
        }
    }
}
