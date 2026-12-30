use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::types::{
    EventLevel, ProbePayload, SessionState, StoredProbe, TelemetryEvent, TelemetrySnapshot,
    PROBE_TTL_MS, TELEMETRY_DETAIL_MAX_BYTES, TELEMETRY_RING_CAPACITY,
};

struct RingState {
    events: VecDeque<TelemetryEvent>,
    next_seq: u64,
    oldest_seq: u64,
    dropped_count: u64,
    latest_probe: Option<StoredProbe>,
    last_known_probe: Option<(StoredProbe, Instant)>,
}

pub struct TelemetryRing {
    state: Mutex<RingState>,
    pub last_http_activity_epoch_ms: AtomicU64,
    pub active_media_conns: AtomicUsize,
}

impl TelemetryRing {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(RingState {
                events: VecDeque::with_capacity(TELEMETRY_RING_CAPACITY),
                next_seq: 1,
                oldest_seq: 0,
                dropped_count: 0,
                latest_probe: None,
                last_known_probe: None,
            }),
            last_http_activity_epoch_ms: AtomicU64::new(0),
            active_media_conns: AtomicUsize::new(0),
        }
    }

    pub fn record(&self, level: EventLevel, code: impl Into<String>, detail: impl Into<String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let seq = st.next_seq;
        st.next_seq = st.next_seq.saturating_add(1);
        let mut detail_str = detail.into();
        if detail_str.len() > TELEMETRY_DETAIL_MAX_BYTES {
            let mut end = TELEMETRY_DETAIL_MAX_BYTES;
            while end > 0 && !detail_str.is_char_boundary(end) {
                end -= 1;
            }
            detail_str.truncate(end);
        }
        if st.events.len() == TELEMETRY_RING_CAPACITY {
            st.events.pop_front();
            st.dropped_count = st.dropped_count.saturating_add(1);
        }
        st.events.push_back(TelemetryEvent {
            seq,
            epoch_ms: crate::now_epoch_ms(),
            level,
            code: code.into(),
            detail: detail_str,
        });
        st.oldest_seq = st.events.front().map(|e| e.seq).unwrap_or(0);
    }

    pub fn touch_http_activity(&self) {
        self.last_http_activity_epoch_ms
            .store(crate::now_epoch_ms(), Ordering::Relaxed);
    }

    pub fn set_latest_probe(&self, payload: ProbePayload) -> StoredProbe {
        let stored = StoredProbe::from_payload(payload, crate::now_epoch_ms());
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.latest_probe = Some(stored.clone());
        st.last_known_probe = Some((stored.clone(), Instant::now()));
        stored
    }

    pub fn set_last_known_probe(&self, payload: ProbePayload) -> StoredProbe {
        let stored = StoredProbe::from_payload(payload, crate::now_epoch_ms());
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_known_probe = Some((stored.clone(), Instant::now()));
        stored
    }

    pub fn latest_probe(&self) -> Option<StoredProbe> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.latest_probe.clone()
    }

    pub fn last_known_probe(&self) -> Option<StoredProbe> {
        self.last_known_probe_at(Instant::now())
    }

    fn last_known_probe_at(&self, now: Instant) -> Option<StoredProbe> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let ttl = Duration::from_millis(PROBE_TTL_MS);
        let valid = match st.last_known_probe.as_ref() {
            Some((_, recorded_at)) => now.saturating_duration_since(*recorded_at) <= ttl,
            None => false,
        };
        if valid {
            st.last_known_probe
                .as_ref()
                .map(|(probe, _)| probe.clone())
        } else {
            st.last_known_probe = None;
            None
        }
    }

    pub fn clear_latest_probe(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.latest_probe = None;
    }

    pub fn snapshot(&self, since_seq: u64, session_state: SessionState) -> TelemetrySnapshot {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let events = st
            .events
            .iter()
            .filter(|e| e.seq > since_seq)
            .cloned()
            .collect();
        TelemetrySnapshot {
            oldest_seq: st.oldest_seq,
            dropped_count: st.dropped_count,
            active_media_conns: self.active_media_conns.load(Ordering::Relaxed),
            last_http_activity_epoch_ms: self.last_http_activity_epoch_ms.load(Ordering::Relaxed),
            session_state,
            latest_probe: st.latest_probe.clone(),
            events,
        }
    }
}

impl Default for TelemetryRing {
    fn default() -> Self {
        Self::new()
    }
}

pub fn init_android_logger(_log_level: i32) {
    #[cfg(target_os = "android")]
    {
        let level = match _log_level {
            0 => log::LevelFilter::Error,
            1 => log::LevelFilter::Warn,
            2 => log::LevelFilter::Info,
            _ => log::LevelFilter::Debug,
        };
        android_logger::init_once(android_logger::Config::default().with_max_level(level));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ApisDto, CanPlayDto, ViewportDto};

    fn sample_probe(session_id: Option<&str>, ua: &str) -> ProbePayload {
        ProbePayload {
            session_id: session_id.map(str::to_string),
            ua: ua.to_string(),
            viewport: ViewportDto {
                w: Some(1920),
                h: Some(1080),
            },
            can_play: CanPlayDto::default(),
            apis: ApisDto::default(),
        }
    }

    #[test]
    fn empty_ring_snapshot_defaults() {
        let ring = TelemetryRing::new();
        let snap = ring.snapshot(0, SessionState::Empty);
        assert_eq!(snap.oldest_seq, 0);
        assert_eq!(snap.dropped_count, 0);
        assert_eq!(snap.active_media_conns, 0);
        assert_eq!(snap.last_http_activity_epoch_ms, 0);
        assert_eq!(snap.session_state, SessionState::Empty);
        assert!(snap.latest_probe.is_none());
        assert!(snap.events.is_empty());
    }

    #[test]
    fn ring_overflow_525_events_drops_oldest() {
        let ring = TelemetryRing::new();
        for i in 1..=525u64 {
            ring.record(EventLevel::Info, "TEST_CODE", format!("ev-{i}"));
        }
        let snap = ring.snapshot(0, SessionState::LoadedProvisional);
        assert_eq!(snap.events.len(), TELEMETRY_RING_CAPACITY);
        assert_eq!(snap.oldest_seq, 26);
        assert_eq!(snap.dropped_count, 25);
        assert_eq!(snap.events.first().map(|e| e.seq), Some(26));
        assert_eq!(snap.events.last().map(|e| e.seq), Some(525));
    }

    #[test]
    fn snapshot_filters_by_since_seq() {
        let ring = TelemetryRing::new();
        for i in 1..=10u64 {
            ring.record(EventLevel::Debug, "EVT", format!("d-{i}"));
        }
        let snap = ring.snapshot(7, SessionState::Negotiated);
        let seqs: Vec<u64> = snap.events.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![8, 9, 10]);
        assert_eq!(snap.oldest_seq, 1);
        assert_eq!(snap.dropped_count, 0);

        let empty_snap = ring.snapshot(10, SessionState::Negotiated);
        assert!(empty_snap.events.is_empty());
    }

    #[test]
    fn detail_truncates_on_utf8_char_boundary() {
        let ring = TelemetryRing::new();
        // 'é' occupies 2 bytes in UTF-8; repeating 1500 times yields 3000 bytes,
        // so byte 2048 is on a clean boundary; adding a 1-byte prefix shifts it mid-char.
        let mut detail = String::from("a");
        detail.push_str(&"é".repeat(1500));
        assert!(detail.len() > TELEMETRY_DETAIL_MAX_BYTES);

        ring.record(EventLevel::Warn, "UTF8_TEST", detail);
        let snap = ring.snapshot(0, SessionState::Empty);
        assert_eq!(snap.events.len(), 1);
        let recorded = &snap.events[0].detail;
        assert!(recorded.len() <= TELEMETRY_DETAIL_MAX_BYTES);
        assert_eq!(recorded.len(), TELEMETRY_DETAIL_MAX_BYTES - 1);
        assert!(recorded.starts_with('a'));
    }

    #[test]
    fn latest_probe_lifecycle_and_clear() {
        let ring = TelemetryRing::new();
        let stored = ring.set_latest_probe(sample_probe(Some("sid-1"), "LG webOS/3.0"));
        assert_eq!(stored.session_id.as_deref(), Some("sid-1"));
        assert_eq!(ring.latest_probe().as_ref(), Some(&stored));
        assert_eq!(
            ring.snapshot(0, SessionState::Negotiated)
                .latest_probe
                .as_ref(),
            Some(&stored)
        );

        ring.clear_latest_probe();
        assert!(ring.latest_probe().is_none());
        assert!(ring
            .snapshot(0, SessionState::Empty)
            .latest_probe
            .is_none());
        // last_known_probe stays warm for its TTL even after latest_probe is cleared
        assert_eq!(ring.last_known_probe().as_ref(), Some(&stored));
    }

    #[test]
    fn last_known_probe_respects_monotonic_ttl() {
        let ring = TelemetryRing::new();
        let stored = ring.set_last_known_probe(sample_probe(None, "Tizen/2.4"));
        let recorded_at = {
            let st = ring.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_known_probe
                .as_ref()
                .expect("last_known_probe present")
                .1
        };

        let at_limit = recorded_at + Duration::from_millis(PROBE_TTL_MS);
        assert_eq!(ring.last_known_probe_at(at_limit).as_ref(), Some(&stored));

        let expired = recorded_at + Duration::from_millis(PROBE_TTL_MS + 1);
        assert!(ring.last_known_probe_at(expired).is_none());
        // Expired entry is evicted lazily
        assert!(ring.last_known_probe_at(recorded_at).is_none());
    }

    #[test]
    fn level_parsing_and_code_roundtrip() {
        assert_eq!(EventLevel::parse_str("DEBUG"), Some(EventLevel::Debug));
        assert_eq!(EventLevel::parse_str("INFO"), Some(EventLevel::Info));
        assert_eq!(EventLevel::parse_str("WARN"), Some(EventLevel::Warn));
        assert_eq!(EventLevel::parse_str("ERROR"), Some(EventLevel::Error));
        assert_eq!(EventLevel::parse_str("info"), None);
        assert_eq!(EventLevel::parse_str("TRACE"), None);
        assert_eq!(EventLevel::parse_str(""), None);

        let ring = TelemetryRing::new();
        ring.record(EventLevel::Error, "ERR_TEST_CODE", "boom");
        let snap = ring.snapshot(0, SessionState::Empty);
        assert_eq!(snap.events[0].level, EventLevel::Error);
        assert_eq!(snap.events[0].code, "ERR_TEST_CODE");
        assert_eq!(snap.events[0].detail, "boom");
    }
}
