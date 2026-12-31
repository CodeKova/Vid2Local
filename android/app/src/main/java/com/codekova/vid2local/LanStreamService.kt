package com.codekova.vid2local

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import androidx.core.app.NotificationCompat
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * Minimal closable wrapper over [ParcelFileDescriptor] so [LanStreamServiceController]
 * can verify initialization and guarantee close-on-error in pure JVM unit tests.
 */
interface DetachableFd : AutoCloseable {
    fun detachFd(): Int
}

/**
 * Pure Kotlin controller backing [LanStreamService] inside the `:server` process.
 *
 * Encapsulates engine initialization checks, Binder FD ownership transfer rules,
 * maintenance tick delegation, notification re-posting on dismissal, and API 35
 * `onTimeout` cleanup without requiring Android framework stubs in unit tests.
 */
class LanStreamServiceController(
    private val engine: NativeEnginePort,
    private val isEngineInitialized: () -> Boolean,
    private val lockManager: WakeAndWifiLockManager,
    private val networkMonitor: NetworkMonitorPort,
    private val repostNotification: () -> Unit,
    private val stopSelfAction: () -> Unit,
    private val pollLastHttpActivityEpochMs: () -> Long = {
        LanStreamBridge.parseLastHttpActivityEpochMs(engine.pollTelemetrySnapshot(0L))
    },
    private val closeRawFd: (Int) -> Unit = { fd ->
        if (fd >= 0) {
            runCatching { ParcelFileDescriptor.adoptFd(fd).close() }
        }
    }
) {
    @Volatile
    var isSessionActive: Boolean = false
        private set

    fun ensureInitialized(logLevel: Int = DEFAULT_LOG_LEVEL): Int {
        if (isEngineInitialized()) {
            return 0
        }
        return engine.init(logLevel)
    }

    fun startServer(portStart: Int, portEnd: Int): String {
        val initRc = ensureInitialized()
        if (initRc != 0) {
            return errorJson(
                LanStreamConstants.ERR_INTERNAL,
                "Failed to initialize native engine (rc=$initRc)"
            )
        }

        lockManager.acquireWifiLock()
        val resultJson = engine.startServer(
            LanStreamConstants.DEFAULT_BIND_ADDR,
            portStart,
            portEnd
        )
        val boundPort = parseBoundPort(resultJson)
        if (boundPort != null) {
            isSessionActive = true
            networkMonitor.start(boundPort)
        }
        return resultJson
    }

    /**
     * Transfers ownership of [videoPfd] (and optional [subPfd]) to the native engine
     * only after verifying that the engine is initialized. Any early return or failure
     * closes un-detached PFDs, and if `videoPfd.detachFd()` succeeded before a later
     * failure (`subPfd.detachFd()` or `engine.loadMedia(...)` throwing), the detached
     * raw FDs are closed explicitly via [closeRawFd] so no file descriptor leaks.
     */
    fun loadMedia(
        videoPfd: DetachableFd?,
        fileName: String,
        subPfd: DetachableFd? = null,
        subFileName: String? = null
    ): String {
        if (videoPfd == null) {
            subPfd?.let(::safeClose)
            return errorJson(
                LanStreamConstants.ERR_SAF_OPEN_FAILED,
                "Video ParcelFileDescriptor is null"
            )
        }

        if (!isEngineInitialized()) {
            safeClose(videoPfd)
            subPfd?.let(::safeClose)
            return errorJson(
                LanStreamConstants.ERR_INTERNAL,
                "Native engine is not initialized"
            )
        }

        var videoDetached = false
        var subDetached = false
        var videoFd = -1
        var subFd = -1
        var transferredToNative = false
        return try {
            videoFd = videoPfd.detachFd()
            videoDetached = true
            val effectiveSubFileName: String? = if (subPfd != null) {
                subFd = subPfd.detachFd()
                subDetached = true
                subFileName
            } else {
                null
            }
            val resultJson = engine.loadMedia(videoFd, fileName, subFd, effectiveSubFileName)
            transferredToNative = true
            if (isJsonOk(resultJson)) {
                isSessionActive = true
                lockManager.onMediaLoaded()
            }
            resultJson
        } catch (t: Throwable) {
            if (!videoDetached) {
                safeClose(videoPfd)
            } else if (!transferredToNative && videoFd >= 0) {
                runCatching { closeRawFd(videoFd) }
            }
            if (subPfd != null) {
                if (!subDetached) {
                    safeClose(subPfd)
                } else if (!transferredToNative && subFd >= 0) {
                    runCatching { closeRawFd(subFd) }
                }
            }
            errorJson(
                LanStreamConstants.ERR_SAF_OPEN_FAILED,
                t.message ?: "Failed to load media descriptor"
            )
        }
    }

    fun unloadMedia(): Int {
        return engine.unloadMedia()
    }

    fun stopServer(): Int {
        isSessionActive = false
        networkMonitor.stop()
        lockManager.releaseAll()
        return engine.stopServer()
    }

    fun pollTelemetrySnapshot(sinceSeq: Long): String {
        return engine.pollTelemetrySnapshot(sinceSeq)
    }

    fun recordAndroidEvent(code: String, level: String, detail: String): Int {
        return engine.recordAndroidEvent(code, level, detail)
    }

    fun getActiveLanUrl(): String {
        return networkMonitor.currentState().activeLanUrl ?: ""
    }

    fun onUiForeground() {
        lockManager.onUiForeground()
    }

    fun onMaintenanceTick(): WakeAndWifiLockManager.TickAction {
        val lastActivityMs = pollLastHttpActivityEpochMs()
        return lockManager.onMaintenanceTick(lastActivityMs)
    }

    fun onNotificationDismissed() {
        if (isSessionActive) {
            repostNotification()
        }
    }

    /**
     * Handles `Service.onTimeout(startId, fgsType)` on API 35+:
     * records [LanStreamConstants.ERR_AND_FGS_TIMEOUT], stops the native server,
     * releases all locks, stops the Wi-Fi monitor, and calls `stopSelf()`.
     */
    fun onTimeout(startId: Int, fgsType: Int, sdkInt: Int) {
        if (sdkInt < API_35) {
            return
        }
        engine.recordAndroidEvent(
            LanStreamConstants.ERR_AND_FGS_TIMEOUT,
            "ERROR",
            "Foreground service timeout (startId=$startId, fgsType=$fgsType)"
        )
        stopServer()
        stopSelfAction()
    }

    fun onDestroy() {
        isSessionActive = false
        networkMonitor.stop()
        lockManager.releaseAll()
    }

    private fun safeClose(closeable: AutoCloseable) {
        runCatching { closeable.close() }
    }

    companion object {
        const val API_35: Int = 35
        const val DEFAULT_LOG_LEVEL: Int = 2

        private val BOUND_PORT_REGEX = Regex(""""bound_port"\s*:\s*(\d+)""")
        private val OK_TRUE_REGEX = Regex(""""ok"\s*:\s*true\b""")

        fun parseBoundPort(json: String): Int? {
            return BOUND_PORT_REGEX.find(json)?.groupValues?.getOrNull(1)?.toIntOrNull()
        }

        fun isJsonOk(json: String): Boolean {
            return OK_TRUE_REGEX.containsMatchIn(json)
        }

        fun errorJson(code: String, message: String): String {
            val escaped = message
                .replace("\\", "\\\\")
                .replace("\"", "\\\"")
                .replace("\n", " ")
                .replace("\r", " ")
            return """{"ok":false,"error_code":"$code","message":"$escaped"}"""
        }
    }
}

/**
 * Foreground service running inside the isolated `:server` process.
 * Hosts [LanStreamBridge], [WakeAndWifiLockManager], and [WifiNetworkMonitor].
 */
class LanStreamService : Service() {

    private lateinit var bridge: LanStreamBridge
    private lateinit var lockManager: WakeAndWifiLockManager
    private lateinit var networkMonitor: WifiNetworkMonitor
    private lateinit var controller: LanStreamServiceController

    private var maintenanceExecutor: ScheduledExecutorService? = null
    private var receiverRegistered: Boolean = false

    private val notificationDismissReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action == ACTION_NOTIFICATION_DISMISSED) {
                controller.onNotificationDismissed()
            }
        }
    }

    private val binder = object : ILanStreamService.Stub() {
        override fun startServer(portStart: Int, portEnd: Int): String {
            return controller.startServer(portStart, portEnd)
        }

        override fun loadMedia(
            videoPfd: ParcelFileDescriptor?,
            fileName: String?,
            subPfd: ParcelFileDescriptor?,
            subFileName: String?
        ): String {
            val wrappedVideo = videoPfd?.let(::ParcelFileDescriptorAdapter)
            val wrappedSub = subPfd?.let(::ParcelFileDescriptorAdapter)
            return controller.loadMedia(wrappedVideo, fileName ?: "", wrappedSub, subFileName)
        }

        override fun unloadMedia(): Int {
            return controller.unloadMedia()
        }

        override fun stopServer(): Int {
            return controller.stopServer()
        }

        override fun pollTelemetrySnapshot(sinceSeq: Long): String {
            return controller.pollTelemetrySnapshot(sinceSeq)
        }

        override fun recordAndroidEvent(code: String?, level: String?, detail: String?): Int {
            return controller.recordAndroidEvent(code ?: "", level ?: "INFO", detail ?: "")
        }

        override fun getActiveLanUrl(): String {
            return controller.getActiveLanUrl()
        }

        override fun onUiForeground() {
            controller.onUiForeground()
        }
    }

    override fun onCreate() {
        super.onCreate()
        bridge = LanStreamBridge()
        lockManager = WakeAndWifiLockManager.fromContext(
            context = this,
            clock = SystemClockPort
        )
        networkMonitor = WifiNetworkMonitor.forAndroid(
            context = this,
            onEvent = { code, level, detail ->
                bridge.recordAndroidEvent(code, level, detail)
            },
            onStateChanged = {
                if (::controller.isInitialized && controller.isSessionActive) {
                    postOngoingNotification()
                }
            }
        )
        controller = LanStreamServiceController(
            engine = bridge,
            isEngineInitialized = { bridge.isInitialized() },
            lockManager = lockManager,
            networkMonitor = networkMonitor,
            repostNotification = { postOngoingNotification() },
            stopSelfAction = { stopSelf() },
            pollLastHttpActivityEpochMs = { bridge.pollLastHttpActivityEpochMs() }
        )

        ensureNotificationChannel()
        registerDismissReceiver()
        startMaintenanceLoop()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        runCatching { startForegroundCompat() }.onFailure { ex ->
            bridge.recordAndroidEvent(
                LanStreamConstants.ERR_INTERNAL,
                "ERROR",
                "Failed to promote LanStreamService to foreground: ${ex.message}"
            )
        }
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onTimeout(startId: Int, fgsType: Int) {
        if (Build.VERSION.SDK_INT >= 35) {
            controller.onTimeout(startId, fgsType, Build.VERSION.SDK_INT)
        }
    }

    override fun onDestroy() {
        stopMaintenanceLoop()
        unregisterDismissReceiver()
        if (::controller.isInitialized) {
            controller.onDestroy()
        }
        super.onDestroy()
    }

    private fun startForegroundCompat() {
        val notification = buildOngoingNotification()
        startForeground(
            NOTIFICATION_ID,
            notification,
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE
        )
    }

    private fun postOngoingNotification() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        runCatching {
            manager.notify(NOTIFICATION_ID, buildOngoingNotification())
        }
    }

    private fun buildOngoingNotification(): Notification {
        val openAppIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val contentPendingIntent = PendingIntent.getActivity(
            this,
            REQUEST_CODE_OPEN_APP,
            openAppIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val dismissIntent = Intent(ACTION_NOTIFICATION_DISMISSED).setPackage(packageName)
        val deletePendingIntent = PendingIntent.getBroadcast(
            this,
            REQUEST_CODE_DISMISS,
            dismissIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val activeUrl = if (::controller.isInitialized) controller.getActiveLanUrl() else ""
        val contentText = if (activeUrl.isNotBlank()) {
            getString(R.string.notification_text_serving, activeUrl)
        } else {
            getString(R.string.notification_text_waiting)
        }
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentTitle(getString(R.string.notification_title))
            .setContentText(contentText)
            .setContentIntent(contentPendingIntent)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setDeleteIntent(deletePendingIntent)
            .build()
    }

    private fun ensureNotificationChannel() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.notification_channel_name),
            NotificationManager.IMPORTANCE_LOW
        )
        manager.createNotificationChannel(channel)
    }

    private fun registerDismissReceiver() {
        if (receiverRegistered) {
            return
        }
        val filter = IntentFilter(ACTION_NOTIFICATION_DISMISSED)
        registerReceiver(notificationDismissReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
        receiverRegistered = true
    }

    private fun unregisterDismissReceiver() {
        if (!receiverRegistered) {
            return
        }
        runCatching {
            unregisterReceiver(notificationDismissReceiver)
        }
        receiverRegistered = false
    }

    private fun startMaintenanceLoop() {
        stopMaintenanceLoop()
        val executor = Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "Vid2Local-WakeMaintenance").apply { isDaemon = true }
        }
        executor.scheduleAtFixedRate(
            {
                runCatching {
                    controller.onMaintenanceTick()
                }
            },
            LanStreamConstants.WAKE_LOCK_TICK_MS,
            LanStreamConstants.WAKE_LOCK_TICK_MS,
            TimeUnit.MILLISECONDS
        )
        maintenanceExecutor = executor
    }

    private fun stopMaintenanceLoop() {
        maintenanceExecutor?.shutdownNow()
        maintenanceExecutor = null
    }

    private object SystemClockPort : ClockPort {
        override fun nowEpochMs(): Long = System.currentTimeMillis()
    }

    private class ParcelFileDescriptorAdapter(
        private val pfd: ParcelFileDescriptor
    ) : DetachableFd {
        override fun detachFd(): Int = pfd.detachFd()
        override fun close() = pfd.close()
    }

    companion object {
        const val CHANNEL_ID: String = "vid2local_lan_stream"
        const val NOTIFICATION_ID: Int = 1001
        const val ACTION_NOTIFICATION_DISMISSED: String =
            "com.codekova.vid2local.ACTION_NOTIFICATION_DISMISSED"
        private const val REQUEST_CODE_DISMISS: Int = 101
        private const val REQUEST_CODE_OPEN_APP: Int = 102
    }
}
