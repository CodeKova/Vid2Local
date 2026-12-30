package com.codekova.vid2local

import android.content.Context
import android.net.wifi.WifiManager
import android.os.PowerManager

/**
 * Manages PARTIAL_WAKE_LOCK (with 30-minute lease and 60-second maintenance ticks)
 * and WIFI_MODE_FULL_LOW_LATENCY WifiLock inside the `:server` process.
 *
 * Uses pure ports so all renewal, idle-release, re-acquisition, and idempotent cleanup
 * rules can be exercised directly in JVM unit tests.
 */
class WakeAndWifiLockManager(
    private val wakeLock: WakeLockPort,
    private val wifiLock: WifiLockPort,
    private val clock: ClockPort,
    private val leaseMs: Long = LanStreamConstants.WAKE_LOCK_LEASE_MS,
    private val renewWindowMs: Long = LanStreamConstants.HTTP_ACTIVITY_RENEW_WINDOW_MS,
    private val releaseIdleMs: Long = LanStreamConstants.HTTP_ACTIVITY_RELEASE_IDLE_MS
) {
    enum class TickAction {
        NONE,
        ACQUIRED,
        RENEWED,
        RELEASED
    }

    private var lastExplicitAcquireEpochMs: Long? = null

    init {
        wakeLock.setReferenceCounted(false)
        wifiLock.setReferenceCounted(false)
    }

    @Synchronized
    fun onMediaLoaded() {
        acquireWakeLockLocked()
    }

    @Synchronized
    fun onUiForeground() {
        acquireWakeLockLocked()
    }

    @Synchronized
    fun acquireWifiLock() {
        if (!wifiLock.isHeld()) {
            wifiLock.acquire()
        }
    }

    /**
     * Evaluated every [LanStreamConstants.WAKE_LOCK_TICK_MS] (60 s):
     * - Renews or re-acquires the wake lock when `now - lastActivity <= 5 min`.
     * - Releases the wake lock when `now - lastActivity > 15 min`.
     * - Leaves state unchanged inside the (5 min, 15 min] deadband.
     */
    @Synchronized
    fun onMaintenanceTick(lastHttpActivityEpochMs: Long): TickAction {
        val now = clock.nowEpochMs()
        val effectiveLastActivity = when {
            lastHttpActivityEpochMs > 0L -> lastHttpActivityEpochMs
            lastExplicitAcquireEpochMs != null -> lastExplicitAcquireEpochMs!!
            else -> return TickAction.NONE
        }

        val idleMs = (now - effectiveLastActivity).coerceAtLeast(0L)
        return when {
            idleMs <= renewWindowMs -> {
                val wasHeld = wakeLock.isHeld()
                wakeLock.acquire(leaseMs)
                if (wasHeld) TickAction.RENEWED else TickAction.ACQUIRED
            }
            idleMs > releaseIdleMs -> {
                if (wakeLock.isHeld()) {
                    wakeLock.release()
                    TickAction.RELEASED
                } else {
                    TickAction.NONE
                }
            }
            else -> TickAction.NONE
        }
    }

    @Synchronized
    fun releaseWakeLock() {
        if (wakeLock.isHeld()) {
            wakeLock.release()
        }
    }

    @Synchronized
    fun releaseAll() {
        if (wakeLock.isHeld()) {
            wakeLock.release()
        }
        if (wifiLock.isHeld()) {
            wifiLock.release()
        }
        lastExplicitAcquireEpochMs = null
    }

    @Synchronized
    fun isWakeLockHeld(): Boolean = wakeLock.isHeld()

    @Synchronized
    fun isWifiLockHeld(): Boolean = wifiLock.isHeld()

    private fun acquireWakeLockLocked() {
        lastExplicitAcquireEpochMs = clock.nowEpochMs()
        wakeLock.acquire(leaseMs)
    }

    companion object {
        private const val WAKE_LOCK_TAG = "Vid2Local:LanStreamWakeLock"
        private const val WIFI_LOCK_TAG = "Vid2Local:LanStreamWifiLock"

        fun fromContext(context: Context, clock: ClockPort): WakeAndWifiLockManager {
            val appContext = context.applicationContext
            val powerManager = appContext.getSystemService(Context.POWER_SERVICE) as PowerManager
            val wifiManager = appContext.getSystemService(Context.WIFI_SERVICE) as WifiManager

            val androidWakeLock = powerManager.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG)
            val androidWifiLock = wifiManager.createWifiLock(
                WifiManager.WIFI_MODE_FULL_LOW_LATENCY,
                WIFI_LOCK_TAG
            )

            return WakeAndWifiLockManager(
                wakeLock = AndroidWakeLockAdapter(androidWakeLock),
                wifiLock = AndroidWifiLockAdapter(androidWifiLock),
                clock = clock
            )
        }
    }
}

private class AndroidWakeLockAdapter(
    private val delegate: PowerManager.WakeLock
) : WakeLockPort {
    override fun setReferenceCounted(value: Boolean) {
        delegate.setReferenceCounted(value)
    }

    override fun acquire(timeoutMs: Long) {
        delegate.acquire(timeoutMs)
    }

    override fun release() {
        delegate.release()
    }

    override fun isHeld(): Boolean = delegate.isHeld
}

private class AndroidWifiLockAdapter(
    private val delegate: WifiManager.WifiLock
) : WifiLockPort {
    override fun setReferenceCounted(value: Boolean) {
        delegate.setReferenceCounted(value)
    }

    override fun acquire() {
        delegate.acquire()
    }

    override fun release() {
        delegate.release()
    }

    override fun isHeld(): Boolean = delegate.isHeld
}
