package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class TelemetryPollerTest {

    private class FakePollerScheduler : PollerSchedulerPort {
        var lastIntervalMs: Long = -1L
        var activeTask: (() -> Unit)? = null
        var cancelCount: Int = 0
        var scheduleCount: Int = 0

        override fun scheduleAtFixedRate(intervalMs: Long, task: () -> Unit): AutoCloseable {
            lastIntervalMs = intervalMs
            activeTask = task
            scheduleCount += 1
            return AutoCloseable {
                cancelCount += 1
                activeTask = null
            }
        }

        fun fireTick() {
            activeTask?.invoke()
        }
    }

    @Test
    fun intervalIsClampedWithin250To500MsWithDefault400Ms() {
        val defaultPoller = TelemetryPoller(
            fetchSnapshotJson = { "{}" },
            onSnapshot = { _, _ -> },
            scheduler = FakePollerScheduler()
        )
        assertEquals(LanStreamConstants.POLL_INTERVAL_DEFAULT_MS, defaultPoller.effectiveIntervalMs)

        val lowPoller = TelemetryPoller(
            requestedIntervalMs = 50L,
            fetchSnapshotJson = { "{}" },
            onSnapshot = { _, _ -> },
            scheduler = FakePollerScheduler()
        )
        assertEquals(LanStreamConstants.POLL_INTERVAL_MIN_MS, lowPoller.effectiveIntervalMs)

        val highPoller = TelemetryPoller(
            requestedIntervalMs = 2000L,
            fetchSnapshotJson = { "{}" },
            onSnapshot = { _, _ -> },
            scheduler = FakePollerScheduler()
        )
        assertEquals(LanStreamConstants.POLL_INTERVAL_MAX_MS, highPoller.effectiveIntervalMs)
    }

    @Test
    fun startAndStopStrictlyControlPollingLifecycle() {
        val scheduler = FakePollerScheduler()
        var pollCount = 0

        val poller = TelemetryPoller(
            requestedIntervalMs = 400L,
            fetchSnapshotJson = {
                pollCount += 1
                """{"oldest_seq":0,"dropped_count":0,"active_media_conns":0,"last_http_activity_epoch_ms":0,"session_state":"Empty","events":[]}"""
            },
            onSnapshot = { _, _ -> },
            scheduler = scheduler
        )

        assertFalse(poller.isRunning())
        poller.start()
        assertTrue(poller.isRunning())
        assertEquals(400L, scheduler.lastIntervalMs)

        scheduler.fireTick()
        assertEquals(1, pollCount)

        // Calling start again while running is idempotent.
        poller.start()
        assertEquals(1, scheduler.scheduleCount)

        // onStop() must cancel scheduling strictly.
        poller.stop()
        assertFalse(poller.isRunning())
        assertEquals(1, scheduler.cancelCount)

        // No ticks execute after stop().
        scheduler.fireTick()
        assertEquals(1, pollCount)

        // Calling stop again is idempotent.
        poller.stop()
        assertEquals(1, scheduler.cancelCount)

        // Resuming in onStart() schedules again.
        poller.start()
        assertTrue(poller.isRunning())
        assertEquals(2, scheduler.scheduleCount)
        scheduler.fireTick()
        assertEquals(2, pollCount)
    }

    @Test
    fun sinceSeqAdvancesMonotonicallyAcrossSnapshots() {
        val scheduler = FakePollerScheduler()
        val requestedSeqs = mutableListOf<Long>()
        val responses = ArrayDeque(
            listOf(
                """{"oldest_seq":1,"dropped_count":0,"active_media_conns":1,"last_http_activity_epoch_ms":1000,"session_state":"Active","events":[{"seq":2,"epoch_ms":1001,"level":"INFO","code":"OK","detail":"ready"},{"seq":5,"epoch_ms":1002,"level":"WARN","code":"WARN_SAF_NON_PERSISTABLE","detail":"temp"}]}""",
                """{"oldest_seq":3,"dropped_count":0,"active_media_conns":1,"last_http_activity_epoch_ms":1100,"session_state":"Active","events":[{"seq":4,"epoch_ms":1003,"level":"INFO","code":"STALE","detail":"older"}]}""",
                """{"oldest_seq":8,"dropped_count":1,"active_media_conns":0,"last_http_activity_epoch_ms":1200,"session_state":"Active","events":[]}"""
            )
        )
        val deliveredSeqs = mutableListOf<Long>()

        val poller = TelemetryPoller(
            requestedIntervalMs = 300L,
            fetchSnapshotJson = { sinceSeq ->
                requestedSeqs += sinceSeq
                responses.removeFirst()
            },
            onSnapshot = { _, nextSeq ->
                deliveredSeqs += nextSeq
            },
            scheduler = scheduler
        )

        poller.start()
        scheduler.fireTick()
        scheduler.fireTick()
        scheduler.fireTick()
        poller.stop()

        assertEquals(listOf(0L, 5L, 5L), requestedSeqs)
        assertEquals(listOf(5L, 5L, 8L), deliveredSeqs)
        assertEquals(8L, poller.currentSinceSeq())
    }
}
