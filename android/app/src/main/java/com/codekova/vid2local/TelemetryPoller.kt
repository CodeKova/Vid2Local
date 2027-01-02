package com.codekova.vid2local

import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

interface PollerSchedulerPort {
    fun scheduleAtFixedRate(intervalMs: Long, task: () -> Unit): AutoCloseable
}

class ExecutorPollerScheduler : PollerSchedulerPort {
    private val executor: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { runnable ->
        Thread(runnable, "vid2local-telemetry-poller").apply {
            isDaemon = true
        }
    }

    override fun scheduleAtFixedRate(intervalMs: Long, task: () -> Unit): AutoCloseable {
        val future = executor.scheduleAtFixedRate(
            task,
            0L,
            intervalMs,
            TimeUnit.MILLISECONDS
        )
        return AutoCloseable {
            future.cancel(false)
        }
    }

    fun shutdown() {
        executor.shutdownNow()
    }
}

/**
 * Polling IPC de telemetría acotado a `250..500 ms` (default `400 ms`).
 * Solo corre entre `start()` (`onStart()`) y `stop()` (`onStop()`), y avanza
 * `sinceSeq` de forma estrictamente monotónica.
 */
class TelemetryPoller(
    requestedIntervalMs: Long = LanStreamConstants.POLL_INTERVAL_DEFAULT_MS,
    private val fetchSnapshotJson: (sinceSeq: Long) -> String,
    private val onSnapshot: (snapshot: TelemetrySnapshotDto, nextSinceSeq: Long) -> Unit,
    private val scheduler: PollerSchedulerPort = ExecutorPollerScheduler()
) {
    val effectiveIntervalMs: Long = requestedIntervalMs.coerceIn(
        LanStreamConstants.POLL_INTERVAL_MIN_MS,
        LanStreamConstants.POLL_INTERVAL_MAX_MS
    )

    private val running = AtomicBoolean(false)
    private val sinceSeq = AtomicLong(0L)
    private var activeTask: AutoCloseable? = null

    @Synchronized
    fun start() {
        if (running.get()) {
            return
        }
        running.set(true)
        activeTask = scheduler.scheduleAtFixedRate(effectiveIntervalMs) {
            if (running.get()) {
                pollOnce()
            }
        }
    }

    @Synchronized
    fun stop() {
        if (!running.compareAndSet(true, false)) {
            return
        }
        val task = activeTask
        activeTask = null
        try {
            task?.close()
        } catch (_: Exception) {
            // Best-effort cancellation on onStop().
        }
    }

    fun isRunning(): Boolean = running.get()

    fun currentSinceSeq(): Long = sinceSeq.get()

    fun pollOnce(): TelemetrySnapshotDto {
        val requestedSeq = sinceSeq.get()
        val rawJson = fetchSnapshotJson(requestedSeq)
        val snapshot = parseSnapshotJson(rawJson)

        val candidateSeq = maxOf(
            snapshot.events.maxOfOrNull { it.seq } ?: 0L,
            snapshot.oldestSeq
        )
        val updatedSeq = updateSinceSeqMonotonic(candidateSeq)
        onSnapshot(snapshot, updatedSeq)
        return snapshot
    }

    private fun updateSinceSeqMonotonic(candidateSeq: Long): Long {
        while (true) {
            val current = sinceSeq.get()
            if (candidateSeq <= current) {
                return current
            }
            if (sinceSeq.compareAndSet(current, candidateSeq)) {
                return candidateSeq
            }
        }
    }

    companion object {
        private val OLDEST_SEQ_REGEX = Regex(""""oldest_seq"\s*:\s*(\d+)""")
        private val DROPPED_COUNT_REGEX = Regex(""""dropped_count"\s*:\s*(\d+)""")
        private val ACTIVE_CONNS_REGEX = Regex(""""active_media_conns"\s*:\s*(\d+)""")
        private val LAST_HTTP_REGEX = Regex(""""last_http_activity_epoch_ms"\s*:\s*(\d+)""")
        private val SESSION_STATE_REGEX = Regex(""""session_state"\s*:\s*"([^"]*)"""")
        private val EVENTS_ARRAY_REGEX = Regex(""""events"\s*:\s*\[(.*)\]""", setOf(RegexOption.DOT_MATCHES_ALL))
        private val EVENT_OBJECT_REGEX = Regex("""\{[^{}]*\}""")
        private val SEQ_REGEX = Regex(""""seq"\s*:\s*(\d+)""")
        private val EPOCH_REGEX = Regex(""""epoch_ms"\s*:\s*(\d+)""")
        private val LEVEL_REGEX = Regex(""""level"\s*:\s*"([^"]*)"""")
        private val CODE_REGEX = Regex(""""code"\s*:\s*"([^"]*)"""")
        private val DETAIL_REGEX = Regex(""""detail"\s*:\s*"((?:\\.|[^"\\])*)"""")

        fun parseSnapshotJson(json: String): TelemetrySnapshotDto {
            val oldestSeq = OLDEST_SEQ_REGEX.find(json)?.groupValues?.get(1)?.toLongOrNull() ?: 0L
            val droppedCount = DROPPED_COUNT_REGEX.find(json)?.groupValues?.get(1)?.toLongOrNull() ?: 0L
            val activeConns = ACTIVE_CONNS_REGEX.find(json)?.groupValues?.get(1)?.toIntOrNull() ?: 0
            val lastHttpEpochMs = LAST_HTTP_REGEX.find(json)?.groupValues?.get(1)?.toLongOrNull() ?: 0L
            val sessionState = SESSION_STATE_REGEX.find(json)?.groupValues?.get(1) ?: "Empty"
            val events = parseEvents(json)

            return TelemetrySnapshotDto(
                oldestSeq = oldestSeq,
                droppedCount = droppedCount,
                activeMediaConns = activeConns,
                lastHttpActivityEpochMs = lastHttpEpochMs,
                sessionState = sessionState,
                latestProbeJson = null,
                events = events
            )
        }

        private fun parseEvents(json: String): List<TelemetryEventDto> {
            val arrayBody = EVENTS_ARRAY_REGEX.find(json)?.groupValues?.get(1) ?: return emptyList()
            if (arrayBody.isBlank()) {
                return emptyList()
            }
            return EVENT_OBJECT_REGEX.findAll(arrayBody).mapNotNull { match ->
                val obj = match.value
                val seq = SEQ_REGEX.find(obj)?.groupValues?.get(1)?.toLongOrNull() ?: return@mapNotNull null
                val epochMs = EPOCH_REGEX.find(obj)?.groupValues?.get(1)?.toLongOrNull() ?: 0L
                val level = LEVEL_REGEX.find(obj)?.groupValues?.get(1) ?: "INFO"
                val code = CODE_REGEX.find(obj)?.groupValues?.get(1) ?: ""
                val detail = DETAIL_REGEX.find(obj)?.groupValues?.get(1)
                    ?.replace("\\\"", "\"")
                    ?.replace("\\\\", "\\")
                    ?: ""
                TelemetryEventDto(
                    seq = seq,
                    epochMs = epochMs,
                    level = level,
                    code = code,
                    detail = detail
                )
            }.toList()
        }
    }
}
