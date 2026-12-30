package com.codekova.vid2local

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.provider.Settings

/**
 * Pure descriptor for battery optimization settings intents, enabling
 * deterministic JVM unit testing without Robolectric.
 */
data class BatterySettingsIntentSpec(
    val action: String,
    val dataUri: String? = null
)

/**
 * Single emitter of [LanStreamConstants.ERR_AND_BATTERY_RESTRICTED].
 *
 * Queries [BatteryStatusPort.isIgnoringBatteryOptimizations] and builds
 * the primary `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` intent with
 * fallback to `ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS`.
 */
class BatteryOptimizationAuditor(
    private val batteryStatus: BatteryStatusPort,
    private val packageName: String,
    private val recordEvent: (code: String, level: String, detail: String) -> Unit
) {

    /**
     * Checks battery optimization status. When restricted, emits
     * [LanStreamConstants.ERR_AND_BATTERY_RESTRICTED] via [recordEvent].
     *
     * @return `true` if battery optimizations are ignored, `false` otherwise.
     */
    fun audit(): Boolean {
        val ignoring = batteryStatus.isIgnoringBatteryOptimizations()
        if (!ignoring) {
            recordEvent(
                LanStreamConstants.ERR_AND_BATTERY_RESTRICTED,
                "WARN",
                "Battery optimization is enabled for $packageName; background streaming may be throttled"
            )
        }
        return ignoring
    }

    fun primaryIntentSpec(): BatterySettingsIntentSpec {
        return BatterySettingsIntentSpec(
            action = Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            dataUri = "package:$packageName"
        )
    }

    fun fallbackIntentSpec(): BatterySettingsIntentSpec {
        return BatterySettingsIntentSpec(
            action = Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS,
            dataUri = null
        )
    }

    fun resolveIntentSpec(canHandle: (BatterySettingsIntentSpec) -> Boolean): BatterySettingsIntentSpec {
        val primary = primaryIntentSpec()
        return if (canHandle(primary)) primary else fallbackIntentSpec()
    }

    fun buildPrimaryIntent(): Intent {
        return Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:$packageName")
        }
    }

    fun buildFallbackIntent(): Intent {
        return Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
    }

    fun buildIntent(canHandle: (Intent) -> Boolean): Intent {
        val primary = buildPrimaryIntent()
        return if (canHandle(primary)) primary else buildFallbackIntent()
    }

    class AndroidBatteryStatusPort(
        private val powerManager: PowerManager,
        private val packageName: String
    ) : BatteryStatusPort {
        override fun isIgnoringBatteryOptimizations(): Boolean {
            return powerManager.isIgnoringBatteryOptimizations(packageName)
        }
    }

    companion object {
        fun forAndroid(
            context: Context,
            recordEvent: (code: String, level: String, detail: String) -> Unit
        ): BatteryOptimizationAuditor {
            val pm = context.getSystemService(PowerManager::class.java)
            return BatteryOptimizationAuditor(
                batteryStatus = AndroidBatteryStatusPort(pm, context.packageName),
                packageName = context.packageName,
                recordEvent = recordEvent
            )
        }
    }
}
