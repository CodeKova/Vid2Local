use std::fmt;
use std::fs::File;
use std::sync::Arc;

use bytes::Bytes;
use serde::{Deserialize, Serialize};

pub const INDEX_SESSION_PLACEHOLDER: &str = "/*__VID2LOCAL_SESSION_JSON__*/null";
pub const MAX_MOOV_BYTES: u64 = 33_554_432;
pub const MAX_SUBTITLE_BYTES: usize = 10_485_760;
pub const MAX_TELEMETRY_BODY_BYTES: usize = 16_384;
pub const MAX_MEDIA_CONNS: usize = 8;
pub const CHUNK_SIZE_BYTES: usize = 262_144;
pub const CHUNK_POOL_SLOTS: usize = 12;
pub const TELEMETRY_RING_CAPACITY: usize = 500;
pub const TELEMETRY_DETAIL_MAX_BYTES: usize = 2_048;
pub const PROBE_TTL_MS: u64 = 600_000;
pub const MAX_HLS_REMUX_CONNS: usize = 2;
pub const HLS_REMUX_QUEUE_TIMEOUT_SECS: u64 = 10;
pub const MAX_HLS_SEGMENT_RAM_BYTES: usize = 15_728_640;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorCode {
    #[serde(rename = "ERR_SAF_FD_NOT_REGULAR")]
    ErrSafFdNotRegular,
    #[serde(rename = "ERR_MEDIA_CONTAINER_UNSUPPORTED")]
    ErrMediaContainerUnsupported,
    #[serde(rename = "ERR_MEDIA_MP4_MOOV_TOO_LARGE")]
    ErrMediaMp4MoovTooLarge,
    #[serde(rename = "ERR_MEDIA_MP4_PARSE_FAILED")]
    ErrMediaMp4ParseFailed,
    #[serde(rename = "ERR_MEDIA_MKV_NO_CUES")]
    ErrMediaMkvNoCues,
    #[serde(rename = "ERR_MEDIA_MKV_PARSE_FAILED")]
    ErrMediaMkvParseFailed,
    #[serde(rename = "ERR_MEDIA_MKV_SEGMENT_TOO_LARGE")]
    ErrMediaMkvSegmentTooLarge,
    #[serde(rename = "ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED")]
    ErrMediaVideoCodecUnsupported,
    #[serde(rename = "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED")]
    ErrMediaAudioCodecUnsupported,
    #[serde(rename = "ERR_SUB_TOO_LARGE")]
    ErrSubTooLarge,
    #[serde(rename = "ERR_SUB_ENCODING_FALLBACK")]
    ErrSubEncodingFallback,
    #[serde(rename = "ERR_SUB_PARSE_EMPTY")]
    ErrSubParseEmpty,
    #[serde(rename = "ERR_SUB_IMAGE_FORMAT_UNSUPPORTED")]
    ErrSubImageFormatUnsupported,
    #[serde(rename = "ERR_HTTP_PORT_EXHAUSTED")]
    ErrHttpPortExhausted,
    #[serde(rename = "ERR_HTTP_MAX_CONNS")]
    ErrHttpMaxConns,
    #[serde(rename = "CLIENT_SEEK_ABORT")]
    ClientSeekAbort,
    #[serde(rename = "ERR_INTERNAL")]
    ErrInternal,
}

impl ErrorCode {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::ErrSafFdNotRegular => "ERR_SAF_FD_NOT_REGULAR",
            Self::ErrMediaContainerUnsupported => "ERR_MEDIA_CONTAINER_UNSUPPORTED",
            Self::ErrMediaMp4MoovTooLarge => "ERR_MEDIA_MP4_MOOV_TOO_LARGE",
            Self::ErrMediaMp4ParseFailed => "ERR_MEDIA_MP4_PARSE_FAILED",
            Self::ErrMediaMkvNoCues => "ERR_MEDIA_MKV_NO_CUES",
            Self::ErrMediaMkvParseFailed => "ERR_MEDIA_MKV_PARSE_FAILED",
            Self::ErrMediaMkvSegmentTooLarge => "ERR_MEDIA_MKV_SEGMENT_TOO_LARGE",
            Self::ErrMediaVideoCodecUnsupported => "ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED",
            Self::ErrMediaAudioCodecUnsupported => "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED",
            Self::ErrSubTooLarge => "ERR_SUB_TOO_LARGE",
            Self::ErrSubEncodingFallback => "ERR_SUB_ENCODING_FALLBACK",
            Self::ErrSubParseEmpty => "ERR_SUB_PARSE_EMPTY",
            Self::ErrSubImageFormatUnsupported => "ERR_SUB_IMAGE_FORMAT_UNSUPPORTED",
            Self::ErrHttpPortExhausted => "ERR_HTTP_PORT_EXHAUSTED",
            Self::ErrHttpMaxConns => "ERR_HTTP_MAX_CONNS",
            Self::ClientSeekAbort => "CLIENT_SEEK_ABORT",
            Self::ErrInternal => "ERR_INTERNAL",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WarnCode {
    #[serde(rename = "WARN_SUB_IGNORED_IN_ACTIVE")]
    WarnSubIgnoredInActive,
    #[serde(rename = "WARN_SUB_MICRODVD_FPS_FALLBACK")]
    WarnSubMicrodvdFpsFallback,
    #[serde(rename = "WARN_MEDIA_HIGH_PROFILE_OR_FPS")]
    WarnMediaHighProfileOrFps,
    #[serde(rename = "WARN_PENDING_CAPABILITY_PROBE")]
    WarnPendingCapabilityProbe,
}

impl WarnCode {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::WarnSubIgnoredInActive => "WARN_SUB_IGNORED_IN_ACTIVE",
            Self::WarnSubMicrodvdFpsFallback => "WARN_SUB_MICRODVD_FPS_FALLBACK",
            Self::WarnMediaHighProfileOrFps => "WARN_MEDIA_HIGH_PROFILE_OR_FPS",
            Self::WarnPendingCapabilityProbe => "WARN_PENDING_CAPABILITY_PROBE",
        }
    }
}

impl fmt::Display for WarnCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EventLevel {
    #[serde(rename = "DEBUG")]
    Debug,
    #[serde(rename = "INFO")]
    Info,
    #[serde(rename = "WARN")]
    Warn,
    #[serde(rename = "ERROR")]
    Error,
}

impl EventLevel {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s {
            "DEBUG" => Some(Self::Debug),
            "INFO" => Some(Self::Info),
            "WARN" => Some(Self::Warn),
            "ERROR" => Some(Self::Error),
            _ => None,
        }
    }
}

impl fmt::Display for EventLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaMode {
    #[serde(rename = "direct_mp4")]
    DirectMp4,
    #[serde(rename = "virtual_faststart_mp4")]
    VirtualFaststartMp4,
    #[serde(rename = "virtual_hls_v3")]
    VirtualHlsV3,
    #[serde(rename = "direct_mkv")]
    DirectMkv,
    #[serde(rename = "fmp4_progressive")]
    Fmp4Progressive,
}

impl MediaMode {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::DirectMp4 => "direct_mp4",
            Self::VirtualFaststartMp4 => "virtual_faststart_mp4",
            Self::VirtualHlsV3 => "virtual_hls_v3",
            Self::DirectMkv => "direct_mkv",
            Self::Fmp4Progressive => "fmp4_progressive",
        }
    }
}

impl fmt::Display for MediaMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionState {
    #[serde(rename = "Empty")]
    Empty,
    #[serde(rename = "LoadedProvisional")]
    LoadedProvisional,
    #[serde(rename = "Negotiated")]
    Negotiated,
}

impl SessionState {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::LoadedProvisional => "LoadedProvisional",
            Self::Negotiated => "Negotiated",
        }
    }
}

impl fmt::Display for SessionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarningDto {
    pub code: String,
    pub detail: String,
}

impl WarningDto {
    pub fn new(code: WarnCode, detail: impl Into<String>) -> Self {
        Self {
            code: code.as_str().to_string(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDto {
    pub code: String,
    pub detail: String,
}

impl ErrorDto {
    pub fn new(code: ErrorCode, detail: impl Into<String>) -> Self {
        Self {
            code: code.as_str().to_string(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDto {
    pub state: SessionState,
    pub active: bool,
    pub session_id: Option<String>,
    pub mode: Option<String>,
    pub video_url: Option<String>,
    pub subs_json_url: Option<String>,
    pub subs_vtt_url: Option<String>,
    pub codec_summary: Option<String>,
    pub warnings: Vec<WarningDto>,
    pub error: Option<ErrorDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_time_offset_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_cues: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mkv_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hls_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fmp4_url: Option<String>,
}

impl SessionDto {
    pub fn empty() -> Self {
        Self {
            state: SessionState::Empty,
            active: false,
            session_id: None,
            mode: None,
            video_url: None,
            subs_json_url: None,
            subs_vtt_url: None,
            codec_summary: None,
            warnings: Vec::new(),
            error: None,
            base_time_offset_ms: None,
            duration_ms: None,
            has_cues: None,
            mkv_url: None,
            hls_url: None,
            fmp4_url: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewportDto {
    #[serde(default)]
    pub w: Option<u32>,
    #[serde(default)]
    pub h: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanPlayDto {
    #[serde(default)]
    pub h264_bp: Option<String>,
    #[serde(default)]
    pub h264_hp: Option<String>,
    #[serde(default)]
    pub aac: Option<String>,
    #[serde(default)]
    pub mp3: Option<String>,
    #[serde(default)]
    pub ac3: Option<String>,
    #[serde(default)]
    pub eac3: Option<String>,
    #[serde(default)]
    pub hevc: Option<String>,
    #[serde(default)]
    pub vp9_mp4: Option<String>,
    #[serde(default)]
    pub mkv: Option<String>,
    #[serde(default)]
    pub hls_native: Option<String>,
}

impl CanPlayDto {
    pub fn is_supported(value: Option<&str>) -> bool {
        matches!(value, Some("probably") | Some("maybe"))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApisDto {
    #[serde(default)]
    pub fullscreen: Option<bool>,
    #[serde(default, rename = "textTracks")]
    pub text_tracks: Option<bool>,
    #[serde(default, rename = "xhrTimeout")]
    pub xhr_timeout: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbePayload {
    #[serde(default)]
    pub session_id: Option<String>,
    pub ua: String,
    #[serde(default)]
    pub viewport: ViewportDto,
    #[serde(default, rename = "canPlay")]
    pub can_play: CanPlayDto,
    #[serde(default)]
    pub apis: ApisDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProbe {
    pub received_epoch_ms: u64,
    pub session_id: Option<String>,
    pub ua: String,
    pub viewport: ViewportDto,
    #[serde(rename = "canPlay")]
    pub can_play: CanPlayDto,
    pub apis: ApisDto,
}

impl StoredProbe {
    pub fn from_payload(payload: ProbePayload, received_epoch_ms: u64) -> Self {
        Self {
            received_epoch_ms,
            session_id: payload.session_id,
            ua: payload.ua,
            viewport: payload.viewport,
            can_play: payload.can_play,
            apis: payload.apis,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaErrorInfo {
    #[serde(default)]
    pub error_code: Option<i64>,
    #[serde(default)]
    pub network_state: Option<i64>,
    #[serde(default)]
    pub ready_state: Option<i64>,
    #[serde(default)]
    pub current_time: Option<f64>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum TelemetryRequest {
    #[serde(rename = "CAPABILITY_PROBE")]
    CapabilityProbe(ProbePayload),
    #[serde(rename = "EVENT")]
    Event {
        #[serde(default)]
        session_id: Option<String>,
        code: String,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        media: Option<MediaErrorInfo>,
    },
    #[serde(rename = "ERROR")]
    Error {
        #[serde(default)]
        session_id: Option<String>,
        code: String,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        media: Option<MediaErrorInfo>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub seq: u64,
    pub epoch_ms: u64,
    pub level: EventLevel,
    pub code: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub oldest_seq: u64,
    pub dropped_count: u64,
    pub active_media_conns: usize,
    pub last_http_activity_epoch_ms: u64,
    pub session_state: SessionState,
    pub latest_probe: Option<StoredProbe>,
    pub events: Vec<TelemetryEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartServerResponse {
    pub ok: bool,
    pub bound_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl StartServerResponse {
    pub fn ok(bound_port: u16) -> Self {
        Self {
            ok: true,
            bound_port: Some(bound_port),
            error_code: None,
            message: None,
        }
    }

    pub fn err(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            bound_port: None,
            error_code: Some(code.as_str().to_string()),
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadMediaResponse {
    pub ok: bool,
    pub session_id: Option<String>,
    pub mode: Option<String>,
    pub codec_summary: Option<String>,
    pub warnings: Vec<WarningDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl LoadMediaResponse {
    pub fn ok(
        session_id: String,
        mode: MediaMode,
        codec_summary: String,
        warnings: Vec<WarningDto>,
    ) -> Self {
        Self {
            ok: true,
            session_id: Some(session_id),
            mode: Some(mode.as_str().to_string()),
            codec_summary: Some(codec_summary),
            warnings,
            error_code: None,
            message: None,
        }
    }

    pub fn err(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            session_id: None,
            mode: None,
            codec_summary: None,
            warnings: Vec::new(),
            error_code: Some(code.as_str().to_string()),
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeResponse {
    pub ok: bool,
    pub session: SessionDto,
}

#[derive(Debug, Clone)]
pub struct VirtualFileLayout {
    pub mode: MediaMode,
    pub segment0: Bytes,
    pub file: Arc<File>,
    pub segment1_start: u64,
    pub segment1_end: u64,
    pub virtual_len: u64,
}

impl VirtualFileLayout {
    pub fn etag(&self, sid: &str) -> String {
        format!("\"{}-{}-{}\"", sid, self.virtual_len, self.mode.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleDocument {
    pub cues: Vec<SubtitleCue>,
    pub json_bytes: Vec<u8>,
}

impl SubtitleDocument {
    pub fn new(cues: Vec<SubtitleCue>) -> Self {
        let compact: Vec<(u64, u64, &str)> = cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        let payload = serde_json::json!({ "cues": compact });
        let json_bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{\"cues\":[]}".to_vec());
        Self { cues, json_bytes }
    }

    pub fn to_json_bytes(&self) -> &[u8] {
        &self.json_bytes
    }

    pub fn to_vtt_bytes(&self, offset_ms: i64) -> Vec<u8> {
        let mut out = String::from("WEBVTT\n\n");
        for cue in &self.cues {
            let start = shift_ms_saturating(cue.start_ms, offset_ms);
            let end = shift_ms_saturating(cue.end_ms, offset_ms).max(start);
            out.push_str(&format_vtt_timestamp(start));
            out.push_str(" --> ");
            out.push_str(&format_vtt_timestamp(end));
            out.push('\n');
            out.push_str(&cue.text);
            out.push_str("\n\n");
        }
        out.into_bytes()
    }
}

fn shift_ms_saturating(base_ms: u64, offset_ms: i64) -> u64 {
    if offset_ms >= 0 {
        base_ms.saturating_add(offset_ms as u64)
    } else {
        base_ms.saturating_sub(offset_ms.unsigned_abs())
    }
}

fn format_vtt_timestamp(total_ms: u64) -> String {
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;
    format!("{hours:02}:{mins:02}:{secs:02}.{ms:03}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Tx3gTrackInfo {
    pub track_id: u32,
    pub language: String,
    pub sample_offsets: Vec<u64>,
    pub sample_sizes: Vec<u32>,
    pub sample_times_ms: Vec<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MkvAudioCodec {
    AacLc,
    Mp3,
    Ac3,
    Eac3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvHeaderStripping {
    pub prefix: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvCuePoint {
    pub time_ns: u64,
    pub cluster_pos: u64,
    pub relative_pos: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvEmbeddedSubtitle {
    pub track_number: u64,
    pub codec_id: String,
    pub language: Option<String>,
    pub codec_private: Vec<u8>,
    pub header_stripping: Option<MkvHeaderStripping>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvVideoTrackInfo {
    pub track_number: u64,
    pub codec_id: String,
    pub width: u32,
    pub height: u32,
    pub profile_idc: u8,
    pub level_idc: u8,
    pub nal_length_size: u8,
    pub sps_list: Vec<Vec<u8>>,
    pub pps_list: Vec<Vec<u8>>,
    pub max_num_reorder_frames: Option<u8>,
    pub avcc_raw: Vec<u8>,
    pub header_stripping: Option<MkvHeaderStripping>,
    pub default_duration_ns: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvAudioTrackInfo {
    pub track_number: u64,
    pub codec: MkvAudioCodec,
    pub codec_id: String,
    pub language: Option<String>,
    pub sample_rate: u32,
    pub channels: u8,
    pub audio_specific_config: Vec<u8>,
    pub sampling_frequency_index: Option<u8>,
    pub header_stripping: Option<MkvHeaderStripping>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvMetadata {
    pub timestamp_scale_ns: u64,
    pub duration_ms: Option<u64>,
    pub video: MkvVideoTrackInfo,
    pub audio: Option<MkvAudioTrackInfo>,
    pub cues: Vec<MkvCuePoint>,
    pub embedded_subtitle: Option<MkvEmbeddedSubtitle>,
    pub warnings: Vec<WarningDto>,
    pub codec_summary: String,
    pub needs_ac3_check: bool,
    pub needs_eac3_check: bool,
    pub needs_hevc_check: bool,
    pub needs_vp9_check: bool,
    pub pending_probe_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsSegmentSpec {
    pub index: u32,
    pub start_time_ns: u64,
    pub end_time_ns: u64,
    pub duration_ms: u64,
    pub start_cluster_pos: u64,
    pub end_cluster_pos: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct MkvSession {
    pub file: Arc<File>,
    pub file_size: u64,
    pub metadata: MkvMetadata,
    pub segments: Vec<HlsSegmentSpec>,
    pub has_cues: bool,
    pub codec_summary: String,
}

#[derive(Debug, Clone)]
pub enum SessionPayload {
    Mp4(VirtualFileLayout),
    Mkv(Arc<MkvSession>),
}

#[derive(Debug, Clone)]
pub struct ActiveSession {
    pub session_id: String,
    /// Kept alongside `payload` for backwards compatibility with protected BDD tests (`tests/bdd/steps.rs:113`).
    pub layout: VirtualFileLayout,
    pub payload: SessionPayload,
    pub codec_summary: String,
    pub warnings: Vec<WarningDto>,
    pub pending_probe_reason: Option<String>,
    pub state: SessionState,
    pub error: Option<ErrorDto>,
    pub negotiated_ua: Option<String>,
    pub needs_ac3_check: bool,
    pub needs_eac3_check: bool,
    pub needs_hevc_check: bool,
    pub needs_vp9_check: bool,
    pub subtitles: Option<Arc<SubtitleDocument>>,
}

impl ActiveSession {
    pub fn mp4_layout(&self) -> Option<&VirtualFileLayout> {
        match &self.payload {
            SessionPayload::Mp4(layout) => Some(layout),
            SessionPayload::Mkv(_) => None,
        }
    }

    pub fn mkv_session(&self) -> Option<&Arc<MkvSession>> {
        match &self.payload {
            SessionPayload::Mp4(_) => None,
            SessionPayload::Mkv(mkv) => Some(mkv),
        }
    }

    pub fn mode(&self) -> MediaMode {
        match &self.payload {
            SessionPayload::Mp4(layout) => layout.mode,
            SessionPayload::Mkv(mkv) => {
                if mkv.has_cues {
                    MediaMode::VirtualHlsV3
                } else {
                    MediaMode::Fmp4Progressive
                }
            }
        }
    }

    pub fn to_dto(&self) -> SessionDto {
        let subs_json_url = self
            .subtitles
            .as_ref()
            .map(|_| format!("/media/{}/subs.json", self.session_id));
        let subs_vtt_url = self
            .subtitles
            .as_ref()
            .map(|_| format!("/media/{}/subs.vtt", self.session_id));

        match &self.payload {
            SessionPayload::Mp4(layout) => SessionDto {
                state: self.state,
                active: self.state != SessionState::Empty,
                session_id: Some(self.session_id.clone()),
                mode: Some(layout.mode.as_str().to_string()),
                video_url: Some(format!("/media/{}/video.mp4", self.session_id)),
                subs_json_url,
                subs_vtt_url,
                codec_summary: Some(self.codec_summary.clone()),
                warnings: self.warnings.clone(),
                error: self.error.clone(),
                base_time_offset_ms: None,
                duration_ms: None,
                has_cues: None,
                mkv_url: None,
                hls_url: None,
                fmp4_url: None,
            },
            SessionPayload::Mkv(mkv) => SessionDto {
                state: self.state,
                active: self.state != SessionState::Empty,
                session_id: Some(self.session_id.clone()),
                mode: Some(self.mode().as_str().to_string()),
                video_url: None,
                subs_json_url,
                subs_vtt_url,
                codec_summary: Some(self.codec_summary.clone()),
                warnings: self.warnings.clone(),
                error: self.error.clone(),
                base_time_offset_ms: Some(0),
                duration_ms: mkv.metadata.duration_ms,
                has_cues: Some(mkv.has_cues),
                mkv_url: Some(format!("/media/{}/video.mkv", self.session_id)),
                hls_url: if mkv.has_cues {
                    Some(format!("/media/{}/master.m3u8", self.session_id))
                } else {
                    None
                },
                fmp4_url: Some(format!("/media/{}/stream.mp4", self.session_id)),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInspection {
    pub file_size: u64,
    pub ftyp_start: u64,
    pub ftyp_len: u64,
    pub moov_start: u64,
    pub moov_len: u64,
    pub mdat_start: u64,
    pub mdat_header_len: u64,
    pub mdat_payload_start: u64,
    pub mdat_payload_end: u64,
    pub moov_before_mdat: bool,
    pub force_faststart: bool,
    pub selected_audio_track_id: Option<u32>,
    pub drop_track_ids: Vec<u32>,
    pub codec_summary: String,
    pub warnings: Vec<WarningDto>,
    pub needs_ac3_check: bool,
    pub needs_eac3_check: bool,
    pub needs_hevc_check: bool,
    pub needs_vp9_check: bool,
    pub pending_probe_reason: Option<String>,
    pub nominal_fps_milli: Option<u32>,
    pub is_vfr: bool,
    pub tx3g_tracks: Vec<Mp4Tx3gTrackInfo>,
}

pub trait ServerControlPort: Send + Sync {
    fn start_server(
        &self,
        bind_addr: Option<&str>,
        port_start: u16,
        port_end: u16,
    ) -> StartServerResponse;
    fn stop_server(&self) -> i32;
}
