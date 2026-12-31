use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use lanstream::{
    core_init, core_poll_telemetry_snapshot, core_start_server, core_stop_server,
    core_unload_media, runtime, ActiveSession, ErrorCode, ErrorDto, MediaMode, ProbeResponse,
    SessionDto, SessionPayload, SessionState, TelemetrySnapshot, VirtualFileLayout, WarnCode,
    WarningDto, EMBEDDED_INDEX_HTML, INDEX_SESSION_PLACEHOLDER,
};
use tempfile::NamedTempFile;

static EMBED_LOCK: Mutex<()> = Mutex::new(());

struct ServerGuard {
    port: u16,
}

impl ServerGuard {
    fn start() -> Self {
        assert_eq!(core_init(2), 0);
        let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral probe port");
        let port = probe.local_addr().expect("local_addr").port();
        drop(probe);

        let resp = core_start_server(Some("127.0.0.1"), port as i32, port as i32);
        assert!(resp.ok, "core_start_server failed: {resp:?}");
        Self {
            port: resp.bound_port.expect("bound_port"),
        }
    }
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = core_unload_media();
        let _ = core_stop_server();
    }
}

struct SessionResetGuard;

impl Drop for SessionResetGuard {
    fn drop(&mut self) {
        let mut guard = runtime().session.write().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }
}

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<&str> {
        let target = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| k.to_ascii_lowercase() == target)
            .map(|(_, v)| v.as_str())
    }
}

fn send_raw_http(port: u16, request: &[u8]) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set_read_timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("set_write_timeout");
    stream.write_all(request).expect("write request");
    stream.flush().expect("flush request");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read full response");
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> HttpResponse {
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response missing CRLFCRLF header terminator");
    let head_str = String::from_utf8_lossy(&raw[..sep]);
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().expect("status line");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("parse status code");
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    HttpResponse {
        status,
        headers,
        body: raw[sep + 4..].to_vec(),
    }
}

fn http_get(port: u16, path: &str) -> HttpResponse {
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    send_raw_http(port, req.as_bytes())
}

fn http_post_json(port: u16, path: &str, json: &str) -> HttpResponse {
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    send_raw_http(port, req.as_bytes())
}

fn extract_injected_session_json(html: &str) -> &str {
    let marker = "var __VID2LOCAL__ = ";
    let after = html
        .split_once(marker)
        .map(|(_, rest)| rest)
        .expect("missing var __VID2LOCAL__ = assignment");
    let json = after
        .split_once(";\n")
        .or_else(|| after.split_once(';'))
        .map(|(j, _)| j.trim())
        .expect("missing semicolon after __VID2LOCAL__ assignment");
    json
}

fn assert_no_cache_html_headers(resp: &HttpResponse) {
    assert_eq!(resp.status, 200);
    assert_eq!(
        resp.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        resp.header("cache-control"),
        Some("no-store, no-cache, must-revalidate")
    );
    assert_eq!(resp.header("pragma"), Some("no-cache"));
}

fn assert_exactly_three_script_blocks(html: &str) {
    let opens = html.matches("<script").count();
    let closes = html.matches("</script>").count();
    assert_eq!(opens, 3, "expected exactly 3 <script> opening tags, got {opens}");
    assert_eq!(closes, 3, "expected exactly 3 </script> closing tags, got {closes}");
}

fn make_synthetic_session(
    session_id: &str,
    state: SessionState,
    codec_summary: &str,
    warnings: Vec<WarningDto>,
    error: Option<ErrorDto>,
    needs_ac3_check: bool,
) -> (ActiveSession, NamedTempFile) {
    let tmp = NamedTempFile::new().expect("create dummy backing file");
    let file = tmp.reopen().expect("reopen dummy backing file");
    let layout = VirtualFileLayout {
        mode: MediaMode::DirectMp4,
        segment0: Bytes::new(),
        file: Arc::new(file),
        segment1_start: 0,
        segment1_end: 0,
        virtual_len: 0,
    };
    let session = ActiveSession {
        session_id: session_id.to_string(),
        layout: layout.clone(),
        payload: SessionPayload::Mp4(layout),
        codec_summary: codec_summary.to_string(),
        warnings,
        pending_probe_reason: None,
        state,
        error,
        negotiated_ua: None,
        needs_ac3_check,
        needs_eac3_check: false,
        needs_hevc_check: false,
        needs_vp9_check: false,
        subtitles: None,
    };
    (session, tmp)
}

#[test]
fn embedded_index_html_matches_web_index_byte_for_byte() {
    let web_index_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/index.html");
    let disk_bytes = fs::read(&web_index_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", web_index_path.display()));

    assert_eq!(
        EMBEDDED_INDEX_HTML.as_bytes(),
        disk_bytes.as_slice(),
        "EMBEDDED_INDEX_HTML must match ../web/index.html byte for byte"
    );
    assert_eq!(
        EMBEDDED_INDEX_HTML.matches(INDEX_SESSION_PLACEHOLDER).count(),
        1,
        "embedded HTML must contain the session placeholder exactly once"
    );
    assert!(
        EMBEDDED_INDEX_HTML.contains(&format!("var __VID2LOCAL__ = {INDEX_SESSION_PLACEHOLDER};")),
        "embedded HTML must contain literal __VID2LOCAL__ placeholder assignment"
    );
    assert_exactly_three_script_blocks(EMBEDDED_INDEX_HTML);
}

#[test]
fn root_get_escapes_script_hazards_preserves_scripts_and_headers_and_api_session_404() {
    let _g = EMBED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();
    let _reset = SessionResetGuard;
    assert_eq!(core_unload_media(), 0);

    // 1. Empty session response and headers
    let empty_resp = http_get(srv.port, "/");
    assert_no_cache_html_headers(&empty_resp);
    let empty_html = String::from_utf8(empty_resp.body).expect("utf-8 html");
    assert!(!empty_html.contains(INDEX_SESSION_PLACEHOLDER));
    assert_exactly_three_script_blocks(&empty_html);
    let empty_json = extract_injected_session_json(&empty_html);
    let empty_dto: SessionDto = serde_json::from_str(empty_json).expect("parse empty SessionDto");
    assert_eq!(empty_dto.state, SessionState::Empty);
    assert!(!empty_dto.active);

    // 2. /api/session does not exist (404)
    let api_session = http_get(srv.port, "/api/session");
    assert_eq!(api_session.status, 404);

    // 3. Session containing <, >, U+2028, and U+2029 must be escaped in GET /
    let poison_codec = "H.264</script><script>alert(1)</script>\u{2028}line2\u{2029}line3";
    let poison_warn = "warn <tag> & > \u{2028} \u{2029}";
    let poison_err = "err </script>\u{2028}\u{2029}";
    let (session, _tmp) = make_synthetic_session(
        "sess-escape-01",
        SessionState::LoadedProvisional,
        poison_codec,
        vec![WarningDto::new(WarnCode::WarnPendingCapabilityProbe, poison_warn)],
        Some(ErrorDto::new(ErrorCode::ErrInternal, poison_err)),
        false,
    );
    {
        let mut guard = runtime().session.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(session);
    }

    let resp = http_get(srv.port, "/");
    assert_no_cache_html_headers(&resp);
    let html = String::from_utf8(resp.body).expect("utf-8 html");
    assert!(!html.contains(INDEX_SESSION_PLACEHOLDER));
    assert!(
        !html.contains("</script><script>alert(1)</script>"),
        "raw </script> breakout must not appear in GET / HTML"
    );
    assert!(
        !html.contains('\u{2028}') && !html.contains('\u{2029}'),
        "raw U+2028 / U+2029 must be escaped in GET / HTML"
    );
    assert_exactly_three_script_blocks(&html);

    let injected = extract_injected_session_json(&html);
    assert!(injected.contains(r"\u003c"), "expected escaped '<' as \\u003c");
    assert!(injected.contains(r"\u003e"), "expected escaped '>' as \\u003e");
    assert!(injected.contains(r"\u2028"), "expected escaped U+2028 as \\u2028");
    assert!(injected.contains(r"\u2029"), "expected escaped U+2029 as \\u2029");

    let dto: SessionDto = serde_json::from_str(injected).expect("parse escaped SessionDto");
    assert_eq!(dto.state, SessionState::LoadedProvisional);
    assert!(dto.active);
    assert_eq!(dto.session_id.as_deref(), Some("sess-escape-01"));
    assert_eq!(dto.codec_summary.as_deref(), Some(poison_codec));
    assert_eq!(dto.warnings[0].detail, poison_warn);
    assert_eq!(dto.error.as_ref().map(|e| e.detail.as_str()), Some(poison_err));
}

#[test]
fn telemetry_capability_probe_accepts_ten_can_play_keys_and_apis() {
    let _g = EMBED_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();
    let _reset = SessionResetGuard;

    let (session, _tmp) = make_synthetic_session(
        "sess-probe-01",
        SessionState::LoadedProvisional,
        "avc1 + ac-3",
        vec![WarningDto::new(
            WarnCode::WarnPendingCapabilityProbe,
            "pending probe",
        )],
        None,
        true,
    );
    {
        let mut guard = runtime().session.write().unwrap_or_else(|e| e.into_inner());
        *guard = Some(session);
    }

    let payload = r#"{
        "type": "CAPABILITY_PROBE",
        "session_id": "sess-probe-01",
        "ua": "Mozilla/5.0 (SmartTV; LG webOS 3.0)",
        "viewport": { "w": 1920, "h": 1080 },
        "canPlay": {
            "h264_bp": "probably",
            "h264_hp": "probably",
            "aac": "probably",
            "mp3": "maybe",
            "ac3": "",
            "eac3": "",
            "hevc": "",
            "vp9_mp4": "",
            "mkv": "",
            "hls_native": "maybe"
        },
        "apis": {
            "fullscreen": true,
            "textTracks": true,
            "xhrTimeout": false
        }
    }"#;

    let resp = http_post_json(srv.port, "/api/telemetry", payload);
    assert_eq!(resp.status, 200);
    assert_eq!(
        resp.header("content-type"),
        Some("application/json; charset=utf-8")
    );

    let probe_resp: ProbeResponse =
        serde_json::from_slice(&resp.body).expect("parse ProbeResponse JSON");
    assert!(probe_resp.ok);
    assert_eq!(probe_resp.session.state, SessionState::Negotiated);
    assert_eq!(
        probe_resp.session.session_id.as_deref(),
        Some("sess-probe-01")
    );
    assert_eq!(
        probe_resp.session.error.as_ref().map(|e| e.code.as_str()),
        Some(ErrorCode::ErrMediaAudioCodecUnsupported.as_str())
    );

    let snap: TelemetrySnapshot =
        serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("parse snapshot");
    let stored = snap.latest_probe.expect("latest_probe must be recorded");
    assert_eq!(stored.can_play.h264_bp.as_deref(), Some("probably"));
    assert_eq!(stored.can_play.h264_hp.as_deref(), Some("probably"));
    assert_eq!(stored.can_play.aac.as_deref(), Some("probably"));
    assert_eq!(stored.can_play.mp3.as_deref(), Some("maybe"));
    assert_eq!(stored.can_play.ac3.as_deref(), Some(""));
    assert_eq!(stored.can_play.eac3.as_deref(), Some(""));
    assert_eq!(stored.can_play.hevc.as_deref(), Some(""));
    assert_eq!(stored.can_play.vp9_mp4.as_deref(), Some(""));
    assert_eq!(stored.can_play.mkv.as_deref(), Some(""));
    assert_eq!(stored.can_play.hls_native.as_deref(), Some("maybe"));
    assert_eq!(stored.apis.fullscreen, Some(true));
    assert_eq!(stored.apis.text_tracks, Some(true));
    assert_eq!(stored.apis.xhr_timeout, Some(false));
}
