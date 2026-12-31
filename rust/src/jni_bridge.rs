use std::fs::File;
use std::io;
use std::net::IpAddr;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use bytes::Bytes;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;

use crate::saf_io::OwnedSafPair;
use crate::types::{
    ActiveSession, ErrorCode, EventLevel, LoadMediaResponse, MediaInspection, MediaMode,
    MkvMetadata, MkvSession, SessionPayload, SessionState, StartServerResponse, SubtitleDocument,
    VirtualFileLayout, WarnCode, WarningDto,
};

const START_SERVER_ERR_FALLBACK: &str =
    r#"{"ok":false,"bound_port":null,"error_code":"ERR_INTERNAL"}"#;
const LOAD_MEDIA_ERR_FALLBACK: &str = r#"{"ok":false,"session_id":null,"mode":null,"codec_summary":null,"warnings":[],"error_code":"ERR_INTERNAL"}"#;

pub fn core_init(log_level: i32) -> i32 {
    crate::telemetry_ring::init_android_logger(log_level);
    match crate::init_runtime() {
        Ok(_) => 0,
        Err(_) => -1,
    }
}

pub fn core_start_server(
    bind_addr: Option<&str>,
    port_start: i32,
    port_end: i32,
) -> StartServerResponse {
    if !(1..=65_535).contains(&port_start)
        || !(1..=65_535).contains(&port_end)
        || port_start > port_end
    {
        return StartServerResponse::err(
            ErrorCode::ErrHttpPortExhausted,
            format!("Invalid port range: {port_start}..={port_end}"),
        );
    }

    let normalized_bind = bind_addr.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });

    if let Some(addr) = normalized_bind {
        if addr.parse::<IpAddr>().is_err() {
            return StartServerResponse::err(
                ErrorCode::ErrHttpPortExhausted,
                format!("Invalid bind address: {addr}"),
            );
        }
    }

    let rt = match crate::init_runtime() {
        Ok(rt) => rt,
        Err(e) => return StartServerResponse::err(ErrorCode::ErrInternal, e),
    };
    let _guard = rt.lifecycle_mu.lock().unwrap_or_else(|e| e.into_inner());
    rt.server_controller()
        .start_server(normalized_bind, port_start as u16, port_end as u16)
}

pub fn core_load_media(
    video_fd: i32,
    file_name: &str,
    sub_fd: i32,
    sub_file_name: Option<&str>,
) -> LoadMediaResponse {
    let saf_pair = OwnedSafPair::adopt(video_fd, sub_fd);
    core_load_media_with_pair(saf_pair, file_name, sub_file_name)
}

enum EmbeddedSubtitleSource<'a> {
    Mp4Tx3g(&'a MediaInspection),
    MkvText {
        file: Arc<File>,
        file_size: u64,
        metadata: &'a MkvMetadata,
    },
}

fn read_magic_prefix(file: &File, out: &mut [u8]) -> io::Result<usize> {
    loop {
        match file.read_at(out, 0) {
            Ok(n) => return Ok(n),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn error_code_from_str(code: &str) -> ErrorCode {
    match code {
        "ERR_SAF_FD_NOT_REGULAR" => ErrorCode::ErrSafFdNotRegular,
        "ERR_MEDIA_CONTAINER_UNSUPPORTED" => ErrorCode::ErrMediaContainerUnsupported,
        "ERR_MEDIA_MP4_MOOV_TOO_LARGE" => ErrorCode::ErrMediaMp4MoovTooLarge,
        "ERR_MEDIA_MP4_PARSE_FAILED" => ErrorCode::ErrMediaMp4ParseFailed,
        "ERR_MEDIA_MKV_NO_CUES" => ErrorCode::ErrMediaMkvNoCues,
        "ERR_MEDIA_MKV_PARSE_FAILED" => ErrorCode::ErrMediaMkvParseFailed,
        "ERR_MEDIA_MKV_SEGMENT_TOO_LARGE" => ErrorCode::ErrMediaMkvSegmentTooLarge,
        "ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED" => ErrorCode::ErrMediaVideoCodecUnsupported,
        "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED" => ErrorCode::ErrMediaAudioCodecUnsupported,
        "ERR_SUB_TOO_LARGE" => ErrorCode::ErrSubTooLarge,
        "ERR_SUB_ENCODING_FALLBACK" => ErrorCode::ErrSubEncodingFallback,
        "ERR_SUB_PARSE_EMPTY" => ErrorCode::ErrSubParseEmpty,
        "ERR_SUB_IMAGE_FORMAT_UNSUPPORTED" => ErrorCode::ErrSubImageFormatUnsupported,
        "ERR_HTTP_PORT_EXHAUSTED" => ErrorCode::ErrHttpPortExhausted,
        "ERR_HTTP_MAX_CONNS" => ErrorCode::ErrHttpMaxConns,
        "CLIENT_SEEK_ABORT" => ErrorCode::ClientSeekAbort,
        _ => ErrorCode::ErrInternal,
    }
}

fn load_subtitles_non_fatal(
    sub_file: Option<Arc<File>>,
    sub_file_name: Option<&str>,
    video_file: &File,
    embedded: EmbeddedSubtitleSource<'_>,
) -> (Option<Arc<SubtitleDocument>>, Vec<WarningDto>) {
    let (nominal_fps_milli, is_vfr) = match &embedded {
        EmbeddedSubtitleSource::Mp4Tx3g(inspection) => {
            (inspection.nominal_fps_milli, inspection.is_vfr)
        }
        EmbeddedSubtitleSource::MkvText { .. } => (None, false),
    };

    if let Some(sf) = sub_file {
        let read_res = crate::subtitles::read_bounded_subtitle(&*sf);
        drop(sf);
        let raw = match read_res {
            Ok(bytes) => bytes,
            Err(err_dto) => {
                return (
                    None,
                    vec![WarningDto {
                        code: err_dto.code,
                        detail: err_dto.detail,
                    }],
                );
            }
        };
        return match crate::subtitles::normalize_subtitle_bytes(
            &raw,
            sub_file_name,
            nominal_fps_milli,
            is_vfr,
        ) {
            Ok(res) => (Some(Arc::new(res.document)), res.warnings),
            Err(err_dto) => (
                None,
                vec![WarningDto {
                    code: err_dto.code,
                    detail: err_dto.detail,
                }],
            ),
        };
    }

    match embedded {
        EmbeddedSubtitleSource::Mp4Tx3g(inspection) => {
            if let Some(track) =
                crate::mp4_inspector::select_preferred_tx3g_track(&inspection.tx3g_tracks)
            {
                let srt_bytes =
                    match crate::mp4_inspector::extract_tx3g_track_as_srt(video_file, track) {
                        Ok(bytes) => bytes,
                        Err(err_dto) => {
                            return (
                                None,
                                vec![WarningDto {
                                    code: err_dto.code,
                                    detail: err_dto.detail,
                                }],
                            );
                        }
                    };
                return match crate::subtitles::normalize_subtitle_bytes(
                    &srt_bytes,
                    None,
                    inspection.nominal_fps_milli,
                    inspection.is_vfr,
                ) {
                    Ok(res) => (Some(Arc::new(res.document)), res.warnings),
                    Err(err_dto) => (
                        None,
                        vec![WarningDto {
                            code: err_dto.code,
                            detail: err_dto.detail,
                        }],
                    ),
                };
            }
        }
        EmbeddedSubtitleSource::MkvText {
            file,
            file_size,
            metadata,
        } => {
            match crate::mkv_demux::extract_embedded_subtitle(file, file_size, metadata) {
                Ok(Some(res)) => return (Some(Arc::new(res.document)), res.warnings),
                Ok(None) => {}
                Err(err_dto) => {
                    return (
                        None,
                        vec![WarningDto {
                            code: err_dto.code,
                            detail: err_dto.detail,
                        }],
                    );
                }
            }
        }
    }

    (None, Vec::new())
}

fn core_load_media_with_pair(
    saf_pair: OwnedSafPair,
    file_name: &str,
    sub_file_name: Option<&str>,
) -> LoadMediaResponse {
    let rt = match crate::init_runtime() {
        Ok(rt) => rt,
        Err(e) => return LoadMediaResponse::err(ErrorCode::ErrInternal, e),
    };
    let _guard = rt.lifecycle_mu.lock().unwrap_or_else(|e| e.into_inner());

    let (file, file_size, sub_file, mut warnings) = match saf_pair.into_validated_files() {
        Ok(v) => v,
        Err((code, msg)) => {
            rt.telemetry.record(EventLevel::Warn, code.as_str(), &msg);
            return LoadMediaResponse::err(code, msg);
        }
    };

    let mut magic = [0u8; 4];
    let magic_len = match read_magic_prefix(&file, &mut magic) {
        Ok(n) => n,
        Err(e) => {
            let msg = format!("failed reading container magic bytes: {e}");
            rt.telemetry
                .record(EventLevel::Warn, ErrorCode::ErrMediaContainerUnsupported.as_str(), &msg);
            return LoadMediaResponse::err(ErrorCode::ErrMediaContainerUnsupported, msg);
        }
    };

    let is_mkv = crate::mkv_demux::is_ebml_magic(&magic[..magic_len]);

    let (active_session, mode, codec_summary, session_id) = if is_mkv {
        let metadata = match crate::mkv_demux::inspect_mkv(Arc::clone(&file), file_size) {
            Ok(m) => m,
            Err(err_dto) => {
                let code = error_code_from_str(&err_dto.code);
                rt.telemetry
                    .record(EventLevel::Warn, &err_dto.code, &err_dto.detail);
                return LoadMediaResponse::err(code, err_dto.detail);
            }
        };

        let (subtitles, sub_warnings) = load_subtitles_non_fatal(
            sub_file,
            sub_file_name,
            &file,
            EmbeddedSubtitleSource::MkvText {
                file: Arc::clone(&file),
                file_size,
                metadata: &metadata,
            },
        );

        let session_id = match generate_session_id() {
            Ok(sid) => sid,
            Err((code, msg)) => {
                rt.telemetry.record(EventLevel::Error, code.as_str(), &msg);
                return LoadMediaResponse::err(code, msg);
            }
        };

        let segments = crate::virtual_hls::build_hls_segments(&metadata);
        let has_cues = !metadata.cues.is_empty();
        let mode = if has_cues {
            MediaMode::VirtualHlsV3
        } else {
            MediaMode::Fmp4Progressive
        };
        let codec_summary = metadata.codec_summary.clone();
        let pending_probe_reason = metadata.pending_probe_reason.clone();
        let needs_ac3_check = metadata.needs_ac3_check;
        let needs_eac3_check = metadata.needs_eac3_check;
        let needs_hevc_check = metadata.needs_hevc_check;
        let needs_vp9_check = metadata.needs_vp9_check;

        warnings.extend(metadata.warnings.iter().cloned());
        warnings.extend(sub_warnings);

        let pending_code = WarnCode::WarnPendingCapabilityProbe.as_str();
        if (needs_ac3_check || needs_eac3_check || needs_hevc_check || needs_vp9_check)
            && !warnings.iter().any(|w| w.code == pending_code)
        {
            warnings.push(WarningDto::new(
                WarnCode::WarnPendingCapabilityProbe,
                pending_probe_reason
                    .clone()
                    .unwrap_or_else(|| "pending TV browser capability probe".to_string()),
            ));
        }

        for w in &warnings {
            let level = if w.code == ErrorCode::ErrMediaMkvNoCues.as_str() {
                EventLevel::Error
            } else {
                EventLevel::Warn
            };
            rt.telemetry.record(level, &w.code, &w.detail);
        }

        let compat_layout = VirtualFileLayout {
            mode,
            segment0: Bytes::new(),
            file: Arc::clone(&file),
            segment1_start: 0,
            segment1_end: file_size,
            virtual_len: file_size,
        };

        let mkv_session = Arc::new(MkvSession {
            file,
            file_size,
            metadata,
            segments,
            has_cues,
            codec_summary: codec_summary.clone(),
        });

        let active_session = ActiveSession {
            session_id: session_id.clone(),
            layout: compat_layout,
            payload: SessionPayload::Mkv(mkv_session),
            codec_summary: codec_summary.clone(),
            warnings: warnings.clone(),
            pending_probe_reason,
            state: SessionState::LoadedProvisional,
            error: None,
            negotiated_ua: None,
            needs_ac3_check,
            needs_eac3_check,
            needs_hevc_check,
            needs_vp9_check,
            subtitles,
        };

        (active_session, mode, codec_summary, session_id)
    } else {
        let inspection = match crate::mp4_inspector::inspect_mp4(&file, file_size, file_name) {
            Ok(i) => i,
            Err((code, msg)) => {
                rt.telemetry.record(EventLevel::Warn, code.as_str(), &msg);
                return LoadMediaResponse::err(code, msg);
            }
        };

        let layout = match crate::virtual_faststart::build_layout(Arc::clone(&file), &inspection) {
            Ok(l) => l,
            Err((code, msg)) => {
                rt.telemetry.record(EventLevel::Warn, code.as_str(), &msg);
                return LoadMediaResponse::err(code, msg);
            }
        };

        let (subtitles, sub_warnings) = load_subtitles_non_fatal(
            sub_file,
            sub_file_name,
            &file,
            EmbeddedSubtitleSource::Mp4Tx3g(&inspection),
        );

        let session_id = match generate_session_id() {
            Ok(sid) => sid,
            Err((code, msg)) => {
                rt.telemetry.record(EventLevel::Error, code.as_str(), &msg);
                return LoadMediaResponse::err(code, msg);
            }
        };

        warnings.extend(inspection.warnings);
        warnings.extend(sub_warnings);
        for w in &warnings {
            rt.telemetry.record(EventLevel::Warn, &w.code, &w.detail);
        }

        let mode = layout.mode;
        let codec_summary = inspection.codec_summary.clone();
        let active_session = ActiveSession {
            session_id: session_id.clone(),
            layout: layout.clone(),
            payload: SessionPayload::Mp4(layout),
            codec_summary: codec_summary.clone(),
            warnings: warnings.clone(),
            pending_probe_reason: inspection.pending_probe_reason,
            state: SessionState::LoadedProvisional,
            error: None,
            negotiated_ua: None,
            needs_ac3_check: inspection.needs_ac3_check,
            needs_eac3_check: inspection.needs_eac3_check,
            needs_hevc_check: inspection.needs_hevc_check,
            needs_vp9_check: inspection.needs_vp9_check,
            subtitles,
        };

        (active_session, mode, codec_summary, session_id)
    };

    // Atomic session swap: previous session remains untouched on any error above.
    {
        let mut session_guard = rt.session.write().unwrap_or_else(|e| e.into_inner());
        *session_guard = Some(active_session);
    }
    rt.telemetry.clear_latest_probe();
    rt.telemetry.record(
        EventLevel::Info,
        "MEDIA_LOADED",
        format!(
            "session_id={session_id} mode={} codecs={codec_summary}",
            mode.as_str()
        ),
    );

    LoadMediaResponse::ok(session_id, mode, codec_summary, warnings)
}

pub fn core_unload_media() -> i32 {
    let rt = match crate::init_runtime() {
        Ok(rt) => rt,
        Err(_) => return -1,
    };
    // Intentionally does not lock `lifecycle_mu` so `core_stop_server` -> `stop_server`
    // can safely invoke unload without re-entering the lifecycle mutex.
    {
        let mut session_guard = rt.session.write().unwrap_or_else(|e| e.into_inner());
        *session_guard = None;
    }
    rt.telemetry.clear_latest_probe();
    0
}

pub fn core_stop_server() -> i32 {
    let rt = match crate::init_runtime() {
        Ok(rt) => rt,
        Err(_) => return -1,
    };
    let _guard = rt.lifecycle_mu.lock().unwrap_or_else(|e| e.into_inner());
    let code = rt.server_controller().stop_server();
    if code == 0 {
        0
    } else {
        1
    }
}

pub fn core_poll_telemetry_snapshot(since_seq: i64) -> String {
    let rt = match crate::init_runtime() {
        Ok(rt) => rt,
        Err(_) => return "{}".to_string(),
    };
    let since = since_seq.max(0) as u64;
    let snap = rt.telemetry.snapshot(since, rt.current_session_state());
    serde_json::to_string(&snap).unwrap_or_else(|_| "{}".to_string())
}

pub fn core_record_android_event(code: &str, level: &str, detail: &str) -> i32 {
    if code.trim().is_empty() {
        return -1;
    }
    let Some(parsed_level) = EventLevel::parse_str(level) else {
        return -1;
    };
    let rt = match crate::init_runtime() {
        Ok(rt) => rt,
        Err(_) => return -1,
    };
    rt.telemetry.record(parsed_level, code, detail);
    0
}

fn generate_session_id() -> Result<String, (ErrorCode, String)> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| {
        (
            ErrorCode::ErrInternal,
            format!("CSPRNG failed generating session_id: {e}"),
        )
    })?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    Ok(out)
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativeInit(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
    log_level: jint,
) -> jint {
    std::panic::catch_unwind(|| core_init(log_level)).unwrap_or(-1)
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativeStartServer(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    bind_addr: JString<'_>,
    port_start: jint,
    port_end: jint,
) -> jstring {
    let json = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let bind = if bind_addr.is_null() {
            None
        } else {
            env.get_string(&bind_addr)
                .ok()
                .map(|s| s.to_string_lossy().into_owned())
        };
        let resp = core_start_server(bind.as_deref(), port_start, port_end);
        serde_json::to_string(&resp).unwrap_or_else(|_| START_SERVER_ERR_FALLBACK.to_string())
    }))
    .unwrap_or_else(|_| START_SERVER_ERR_FALLBACK.to_string());

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativeLoadMedia(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    video_fd: jint,
    file_name: JString<'_>,
    sub_fd: jint,
    sub_file_name: JString<'_>,
) -> jstring {
    // Adopt detached SAF descriptors BEFORE any JNI string extraction so they
    // cannot leak if `env.get_string` fails or unwinds.
    let saf_pair = OwnedSafPair::adopt(video_fd, sub_fd);
    let json = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let fname = if file_name.is_null() {
            String::new()
        } else {
            env.get_string(&file_name)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let sname = if sub_file_name.is_null() {
            None
        } else {
            env.get_string(&sub_file_name)
                .ok()
                .map(|s| s.to_string_lossy().into_owned())
        };
        let resp = core_load_media_with_pair(saf_pair, &fname, sname.as_deref());
        serde_json::to_string(&resp).unwrap_or_else(|_| LOAD_MEDIA_ERR_FALLBACK.to_string())
    }))
    .unwrap_or_else(|_| LOAD_MEDIA_ERR_FALLBACK.to_string());

    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativeUnloadMedia(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jint {
    std::panic::catch_unwind(core_unload_media).unwrap_or(-1)
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativeStopServer(
    _env: JNIEnv<'_>,
    _class: JClass<'_>,
) -> jint {
    std::panic::catch_unwind(core_stop_server).unwrap_or(-1)
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativePollTelemetrySnapshot(
    env: JNIEnv<'_>,
    _class: JClass<'_>,
    since_seq: jlong,
) -> jstring {
    let json = std::panic::catch_unwind(|| core_poll_telemetry_snapshot(since_seq))
        .unwrap_or_else(|_| "{}".to_string());
    env.new_string(json)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_codekova_vid2local_NativeLanStream_nativeRecordAndroidEvent(
    mut env: JNIEnv<'_>,
    _class: JClass<'_>,
    code: JString<'_>,
    level: JString<'_>,
    detail: JString<'_>,
) -> jint {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let c = if code.is_null() {
            String::new()
        } else {
            env.get_string(&code)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let l = if level.is_null() {
            String::new()
        } else {
            env.get_string(&level)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let d = if detail.is_null() {
            String::new()
        } else {
            env.get_string(&detail)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        core_record_android_event(&c, &l, &d)
    }))
    .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::io::Write;
    use std::os::unix::io::IntoRawFd;
    use std::sync::Mutex;
    use tempfile::NamedTempFile;

    use crate::types::{
        ApisDto, CanPlayDto, MediaMode, ProbePayload, TelemetrySnapshot, ViewportDto, WarnCode,
    };

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let total = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn make_full_box(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(4 + payload.len());
        body.push(version);
        body.extend_from_slice(&flags.to_be_bytes()[1..4]);
        body.extend_from_slice(payload);
        make_box(fourcc, &body)
    }

    fn make_ftyp() -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(b"isom");
        p.extend_from_slice(&512u32.to_be_bytes());
        p.extend_from_slice(b"isom");
        p.extend_from_slice(b"mp42");
        make_box(b"ftyp", &p)
    }

    fn make_mvhd() -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1000u32.to_be_bytes());
        p.extend_from_slice(&1000u32.to_be_bytes());
        p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        p.extend_from_slice(&0x0100u16.to_be_bytes());
        p.extend_from_slice(&[0u8; 10]);
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            p.extend_from_slice(&v.to_be_bytes());
        }
        p.extend_from_slice(&[0u8; 24]);
        p.extend_from_slice(&99u32.to_be_bytes());
        make_full_box(b"mvhd", 0, 0, &p)
    }

    fn make_stco(offsets: &[u32]) -> Vec<u8> {
        let mut p = Vec::with_capacity(4 + offsets.len() * 4);
        p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for &o in offsets {
            p.extend_from_slice(&o.to_be_bytes());
        }
        make_full_box(b"stco", 0, 0, &p)
    }

    fn make_sample_entry(fourcc: &[u8; 4]) -> Vec<u8> {
        match fourcc {
            b"avc1" => {
                let mut p = Vec::with_capacity(96);
                p.extend_from_slice(&[0u8; 6]);
                p.extend_from_slice(&1u16.to_be_bytes());
                p.extend_from_slice(&[0u8; 16]);
                p.extend_from_slice(&1920u16.to_be_bytes());
                p.extend_from_slice(&1080u16.to_be_bytes());
                p.extend_from_slice(&0x0048_0000u32.to_be_bytes());
                p.extend_from_slice(&0x0048_0000u32.to_be_bytes());
                p.extend_from_slice(&0u32.to_be_bytes());
                p.extend_from_slice(&1u16.to_be_bytes());
                p.extend_from_slice(&[0u8; 32]);
                p.extend_from_slice(&0x0018u16.to_be_bytes());
                p.extend_from_slice(&0xFFFFu16.to_be_bytes());
                let avcc = make_box(b"avcC", &[1, 66, 0, 31, 0xFF, 0xE0, 0x00]);
                p.extend_from_slice(&avcc);
                make_box(b"avc1", &p)
            }
            b"mp4a" => {
                let mut p = Vec::with_capacity(72);
                p.extend_from_slice(&[0u8; 6]);
                p.extend_from_slice(&1u16.to_be_bytes());
                p.extend_from_slice(&[0u8; 8]);
                p.extend_from_slice(&2u16.to_be_bytes());
                p.extend_from_slice(&16u16.to_be_bytes());
                p.extend_from_slice(&0u16.to_be_bytes());
                p.extend_from_slice(&0u16.to_be_bytes());
                p.extend_from_slice(&(48_000u32 << 16).to_be_bytes());
                let mut es = Vec::new();
                es.extend_from_slice(&[0x03, 25, 0x00, 0x01, 0x00]);
                es.extend_from_slice(&[0x04, 17, 0x40, 0x15, 0x00, 0x00, 0x00]);
                es.extend_from_slice(&128_000u32.to_be_bytes());
                es.extend_from_slice(&128_000u32.to_be_bytes());
                es.extend_from_slice(&[0x05, 2, 0x12, 0x10]);
                es.extend_from_slice(&[0x06, 1, 0x02]);
                let esds = make_full_box(b"esds", 0, 0, &es);
                p.extend_from_slice(&esds);
                make_box(b"mp4a", &p)
            }
            _ => make_box(fourcc, &[0u8; 16]),
        }
    }

    fn make_trak(track_id: u32, handler: &[u8; 4], sample_entry_fourcc: &[u8; 4], offset: u32) -> Vec<u8> {
        let mut tkhd_p = Vec::new();
        tkhd_p.extend_from_slice(&0u32.to_be_bytes());
        tkhd_p.extend_from_slice(&0u32.to_be_bytes());
        tkhd_p.extend_from_slice(&track_id.to_be_bytes());
        tkhd_p.extend_from_slice(&0u32.to_be_bytes());
        tkhd_p.extend_from_slice(&1000u32.to_be_bytes());
        tkhd_p.extend_from_slice(&[0u8; 8]);
        tkhd_p.extend_from_slice(&0i16.to_be_bytes());
        tkhd_p.extend_from_slice(&0i16.to_be_bytes());
        tkhd_p.extend_from_slice(&0x0100u16.to_be_bytes());
        tkhd_p.extend_from_slice(&0u16.to_be_bytes());
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            tkhd_p.extend_from_slice(&v.to_be_bytes());
        }
        tkhd_p.extend_from_slice(&0u32.to_be_bytes());
        tkhd_p.extend_from_slice(&0u32.to_be_bytes());
        let tkhd = make_full_box(b"tkhd", 0, 3, &tkhd_p);

        let mut mdhd_p = Vec::new();
        mdhd_p.extend_from_slice(&0u32.to_be_bytes());
        mdhd_p.extend_from_slice(&0u32.to_be_bytes());
        mdhd_p.extend_from_slice(&1000u32.to_be_bytes());
        mdhd_p.extend_from_slice(&1000u32.to_be_bytes());
        mdhd_p.extend_from_slice(&0x55C4u16.to_be_bytes());
        mdhd_p.extend_from_slice(&0u16.to_be_bytes());
        let mdhd = make_full_box(b"mdhd", 0, 0, &mdhd_p);

        let mut hdlr_p = Vec::new();
        hdlr_p.extend_from_slice(&0u32.to_be_bytes());
        hdlr_p.extend_from_slice(handler);
        hdlr_p.extend_from_slice(&[0u8; 12]);
        hdlr_p.push(0);
        let hdlr = make_full_box(b"hdlr", 0, 0, &hdlr_p);

        let url = make_full_box(b"url ", 0, 1, &[]);
        let mut dref_p = Vec::new();
        dref_p.extend_from_slice(&1u32.to_be_bytes());
        dref_p.extend_from_slice(&url);
        let dref = make_full_box(b"dref", 0, 0, &dref_p);
        let dinf = make_box(b"dinf", &dref);

        let entry = make_sample_entry(sample_entry_fourcc);
        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&entry);
        let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&1000u32.to_be_bytes());
        let stts = make_full_box(b"stts", 0, 0, &stts_p);

        let mut stsc_p = Vec::new();
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        let stsc = make_full_box(b"stsc", 0, 0, &stsc_p);

        let mut stsz_p = Vec::new();
        stsz_p.extend_from_slice(&4u32.to_be_bytes());
        stsz_p.extend_from_slice(&1u32.to_be_bytes());
        let stsz = make_full_box(b"stsz", 0, 0, &stsz_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stts);
        stbl_p.extend_from_slice(&stsc);
        stbl_p.extend_from_slice(&stsz);
        stbl_p.extend_from_slice(&make_stco(&[offset]));
        let stbl = make_box(b"stbl", &stbl_p);

        let mut minf_p = Vec::new();
        minf_p.extend_from_slice(&dinf);
        minf_p.extend_from_slice(&stbl);
        let minf = make_box(b"minf", &minf_p);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&mdhd);
        mdia_p.extend_from_slice(&hdlr);
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&tkhd);
        trak_p.extend_from_slice(&mdia);
        make_box(b"trak", &trak_p)
    }

    fn make_valid_mp4_tempfile() -> NamedTempFile {
        let ftyp = make_ftyp();
        let template_moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", b"avc1", 0),
                make_trak(2, b"soun", b"mp4a", 0),
            ]
            .concat(),
        );
        let mdat_payload_offset = (ftyp.len() + template_moov.len() + 8) as u32;
        let moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", b"avc1", mdat_payload_offset),
                make_trak(2, b"soun", b"mp4a", mdat_payload_offset),
            ]
            .concat(),
        );
        let mdat = make_box(b"mdat", &[1, 2, 3, 4]);

        let mut tmp = NamedTempFile::new().expect("create temp mp4");
        tmp.write_all(&ftyp).expect("write ftyp");
        tmp.write_all(&moov).expect("write moov");
        tmp.write_all(&mdat).expect("write mdat");
        tmp.flush().expect("flush mp4");
        tmp
    }

    fn fd_is_open(raw_fd: i32) -> bool {
        std::fs::metadata(format!("/proc/self/fd/{raw_fd}")).is_ok()
    }

    #[test]
    fn core_init_is_idempotent() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(core_init(0), 0);
        assert_eq!(core_init(1), 0);
        assert_eq!(core_init(2), 0);
        assert_eq!(core_init(3), 0);
    }

    #[test]
    fn core_start_server_validates_ports_and_bind_addr() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(core_init(2), 0);

        let r0 = core_start_server(None, 0, 8090);
        assert!(!r0.ok);
        assert_eq!(
            r0.error_code.as_deref(),
            Some(ErrorCode::ErrHttpPortExhausted.as_str())
        );

        let r_high = core_start_server(None, 8080, 70_000);
        assert!(!r_high.ok);
        assert_eq!(
            r_high.error_code.as_deref(),
            Some(ErrorCode::ErrHttpPortExhausted.as_str())
        );

        let r_inverted = core_start_server(None, 8090, 8080);
        assert!(!r_inverted.ok);
        assert_eq!(
            r_inverted.error_code.as_deref(),
            Some(ErrorCode::ErrHttpPortExhausted.as_str())
        );

        let r_bad_ip = core_start_server(Some("not-an-ip"), 8080, 8090);
        assert!(!r_bad_ip.ok);
        assert_eq!(
            r_bad_ip.error_code.as_deref(),
            Some(ErrorCode::ErrHttpPortExhausted.as_str())
        );
    }

    #[test]
    fn core_load_media_invalid_fds_preserve_previous_session() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(core_init(2), 0);

        let valid = make_valid_mp4_tempfile();
        let valid_fd = valid.reopen().expect("reopen valid mp4").into_raw_fd();
        let ok_resp = core_load_media(valid_fd, "movie.mp4", -1, None);
        assert!(ok_resp.ok, "expected valid mp4 load to succeed: {ok_resp:?}");
        assert_eq!(ok_resp.mode.as_deref(), Some(MediaMode::DirectMp4.as_str()));
        let first_sid = ok_resp.session_id.expect("session_id must be present");
        assert!(first_sid.len() >= 16);
        assert!(ok_resp.warnings.is_empty());

        // Negative video_fd fails and preserves previous session intact.
        let err_neg = core_load_media(-1, "bad.mp4", -1, None);
        assert!(!err_neg.ok);
        assert_eq!(
            err_neg.error_code.as_deref(),
            Some(ErrorCode::ErrSafFdNotRegular.as_str())
        );
        assert_eq!(
            crate::runtime().current_session_dto().session_id.as_deref(),
            Some(first_sid.as_str())
        );

        // Duplicate video_fd == sub_fd fails cleanly without double-close and preserves session.
        let dup_raw = valid.reopen().expect("reopen dup").into_raw_fd();
        let err_dup = core_load_media(dup_raw, "dup.mp4", dup_raw, Some("dup.srt"));
        assert!(!err_dup.ok);
        assert_eq!(
            err_dup.error_code.as_deref(),
            Some(ErrorCode::ErrSafFdNotRegular.as_str())
        );
        assert!(!fd_is_open(dup_raw));
        assert_eq!(
            crate::runtime().current_session_dto().session_id.as_deref(),
            Some(first_sid.as_str())
        );

        // Empty file fails and preserves previous session.
        let empty = NamedTempFile::new().expect("create empty");
        let empty_raw = empty.reopen().expect("reopen empty").into_raw_fd();
        let err_empty = core_load_media(empty_raw, "empty.mp4", -1, None);
        assert!(!err_empty.ok);
        assert_eq!(
            err_empty.error_code.as_deref(),
            Some(ErrorCode::ErrSafFdNotRegular.as_str())
        );
        assert!(!fd_is_open(empty_raw));
        assert_eq!(
            crate::runtime().current_session_dto().session_id.as_deref(),
            Some(first_sid.as_str())
        );

        assert_eq!(core_unload_media(), 0);
    }

    #[test]
    fn core_load_media_with_valid_sub_fd_loads_subtitles_and_closes_sub() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(core_init(2), 0);

        let mp4 = make_valid_mp4_tempfile();
        let mut sub = NamedTempFile::new().expect("create sub");
        sub.write_all(b"WEBVTT\n\n00:00:01.000 --> 00:00:02.500\nHola mundo\n")
            .expect("write sub");
        sub.flush().expect("flush sub");

        let video_raw = mp4.reopen().expect("reopen mp4").into_raw_fd();
        let sub_raw = sub.reopen().expect("reopen sub").into_raw_fd();

        let resp = core_load_media(video_raw, "movie.mp4", sub_raw, Some("movie.vtt"));
        assert!(resp.ok, "expected load with subFd to succeed: {resp:?}");
        assert!(!fd_is_open(sub_raw), "sub_fd must be closed after loading");
        assert!(
            !resp
                .warnings
                .iter()
                .any(|w| w.code == WarnCode::WarnSubIgnoredInActive.as_str()),
            "must not emit WARN_SUB_IGNORED_IN_ACTIVE when subtitle pipeline is active"
        );

        let dto = crate::runtime().current_session_dto();
        let sid = resp.session_id.expect("session_id");
        assert_eq!(dto.subs_json_url.as_deref(), Some(format!("/media/{sid}/subs.json").as_str()));
        assert_eq!(dto.subs_vtt_url.as_deref(), Some(format!("/media/{sid}/subs.vtt").as_str()));

        assert_eq!(core_unload_media(), 0);
    }

    #[test]
    fn core_unload_media_is_idempotent_and_clears_latest_probe() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(core_init(2), 0);

        let mp4 = make_valid_mp4_tempfile();
        let video_raw = mp4.reopen().expect("reopen mp4").into_raw_fd();
        let resp = core_load_media(video_raw, "movie.mp4", -1, None);
        assert!(resp.ok);

        crate::runtime().telemetry.set_latest_probe(ProbePayload {
            session_id: resp.session_id.clone(),
            ua: "LG webOS/3.0".to_string(),
            viewport: ViewportDto {
                w: Some(1920),
                h: Some(1080),
            },
            can_play: CanPlayDto::default(),
            apis: ApisDto::default(),
        });
        assert!(crate::runtime().telemetry.latest_probe().is_some());

        assert_eq!(core_unload_media(), 0);
        assert_eq!(crate::runtime().current_session_state(), SessionState::Empty);
        assert!(crate::runtime().telemetry.latest_probe().is_none());

        // Calling unload again stays idempotent.
        assert_eq!(core_unload_media(), 0);
        assert_eq!(crate::runtime().current_session_state(), SessionState::Empty);
    }

    #[test]
    fn core_record_android_event_validates_code_and_level() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(core_init(2), 0);

        assert_eq!(core_record_android_event("", "INFO", "empty code"), -1);
        assert_eq!(core_record_android_event("   ", "INFO", "blank code"), -1);
        assert_eq!(core_record_android_event("EVT", "info", "lowercase"), -1);
        assert_eq!(core_record_android_event("EVT", "TRACE", "unknown"), -1);
        assert_eq!(core_record_android_event("EVT", "", "empty level"), -1);

        assert_eq!(core_record_android_event("EVT_D", "DEBUG", "d"), 0);
        assert_eq!(core_record_android_event("EVT_I", "INFO", "i"), 0);
        assert_eq!(core_record_android_event("EVT_W", "WARN", "w"), 0);
        assert_eq!(core_record_android_event("EVT_E", "ERROR", "e"), 0);

        let snap_neg: TelemetrySnapshot =
            serde_json::from_str(&core_poll_telemetry_snapshot(-42)).expect("parse snapshot");
        assert!(snap_neg.events.iter().any(|e| e.code == "EVT_D"));
        assert!(snap_neg.events.iter().any(|e| e.code == "EVT_I"));
        assert!(snap_neg.events.iter().any(|e| e.code == "EVT_W"));
        assert!(snap_neg.events.iter().any(|e| e.code == "EVT_E"));
    }

    #[test]
    fn generate_session_id_is_hex_and_unique_at_least_16_chars() {
        let mut seen = HashSet::new();
        for _ in 0..64 {
            let sid = generate_session_id().expect("generate session_id");
            assert!(sid.len() >= 16, "session_id too short: {sid}");
            assert!(
                sid.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "session_id must be lowercase hex: {sid}"
            );
            assert!(seen.insert(sid), "duplicate session_id generated");
        }
    }
}
