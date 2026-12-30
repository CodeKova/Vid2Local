package com.codekova.vid2local

import android.provider.Settings
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BatteryOptimizationAuditorTest {

    private class FakeBatteryStatusPort(var ignoring: Boolean) : BatteryStatusPort {
        override fun isIgnoringBatteryOptimizations(): Boolean = ignoring
    }

    @Test
    fun emitsBatteryRestrictedEventWhenOptimizationIsEnabled() {
        val events = mutableListOf<Triple<String, String, String>>()
        val auditor = BatteryOptimizationAuditor(
            batteryStatus = FakeBatteryStatusPort(ignoring = false),
            packageName = "com.codekova.vid2local",
            recordEvent = { code, level, detail -> events.add(Triple(code, level, detail)) }
        )

        val ignoring = auditor.audit()
        assertFalse(ignoring)
        assertEquals(1, events.size)
        assertEquals(LanStreamConstants.ERR_AND_BATTERY_RESTRICTED, events[0].first)
        assertEquals("WARN", events[0].second)
    }

    @Test
    fun doesNotEmitEventWhenIgnoringBatteryOptimizations() {
        val events = mutableListOf<Triple<String, String, String>>()
        val auditor = BatteryOptimizationAuditor(
            batteryStatus = FakeBatteryStatusPort(ignoring = true),
            packageName = "com.codekova.vid2local",
            recordEvent = { code, level, detail -> events.add(Triple(code, level, detail)) }
        )

        val ignoring = auditor.audit()
        assertTrue(ignoring)
        assertTrue(events.isEmpty())
    }

    @Test
    fun buildsPrimaryIntentAndFallsBackToSettingsIntent() {
        val auditor = BatteryOptimizationAuditor(
            batteryStatus = FakeBatteryStatusPort(ignoring = false),
            packageName = "com.codekova.vid2local",
            recordEvent = { _, _, _ -> }
        )

        val primary = auditor.primaryIntentSpec()
        assertEquals(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, primary.action)
        assertEquals("package:com.codekova.vid2local", primary.dataUri)

        val fallback = auditor.fallbackIntentSpec()
        assertEquals(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS, fallback.action)
        assertNull(fallback.dataUri)

        val resolvedPrimary = auditor.resolveIntentSpec { true }
        assertEquals(primary, resolvedPrimary)

        val resolvedFallback = auditor.resolveIntentSpec { false }
        assertEquals(fallback, resolvedFallback)
    }
}
