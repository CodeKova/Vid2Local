use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::io::IntoRawFd;
use std::sync::Mutex;
use std::time::Duration;

use lanstream::mpegts_mux::{PID_PAT, PID_PMT, TS_PACKET_SIZE, TS_SYNC_BYTE};
use lanstream::{
    core_init, core_load_media, core_start_server, core_stop_server, core_unload_media, runtime,
    ErrorCode, ErrorDto, MediaMode, ProbeResponse, SessionDto, SessionState, WarnCode,
    MAX_HLS_SEGMENT_RAM_BYTES,
};
use tempfile::NamedTempFile;

// EBML Element IDs
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_CUES: u32 = 0x1C53_BB6B;
const ID_CUE_POINT: u32 = 0xBB;
const ID_CUE_TIME: u32 = 0xB3;
const ID_CUE_TRACK_POSITIONS: u32 = 0xB7;
const ID_CUE_TRACK: u32 = 0xF7;
const ID_CUE_CLUSTER_POSITION: u32 = 0xF1;

static MKV_TEST_LOCK: Mutex<()> = Mutex::new(());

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

fn send_raw_http(port: u16, request: &[u8], read_timeout_secs: u64) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(read_timeout_secs)))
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
    let mut body = raw[sep + 4..].to_vec();
    let is_chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
    });
    if is_chunked {
        body = decode_chunked(&body);
    }
    HttpResponse {
        status,
        headers,
        body,
    }
}

fn decode_chunked(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let Some(rel_crlf) = data[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = std::str::from_utf8(&data[pos..pos + rel_crlf]).expect("chunk size utf-8");
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16).expect("parse chunk size hex");
        pos += rel_crlf + 2;
        if size == 0 {
            break;
        }
        out.extend_from_slice(&data[pos..pos + size]);
        pos += size + 2; // skip trailing CRLF
    }
    out
}

fn http_get(port: u16, path: &str) -> HttpResponse {
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    send_raw_http(port, req.as_bytes(), 15)
}

fn http_get_range(port: u16, path: &str, range: &str) -> HttpResponse {
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nRange: {range}\r\nConnection: close\r\n\r\n"
    );
    send_raw_http(port, req.as_bytes(), 15)
}

fn http_head(port: u16, path: &str) -> HttpResponse {
    let req =
        format!("HEAD {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    send_raw_http(port, req.as_bytes(), 15)
}

fn http_post_json(port: u16, path: &str, json: &str) -> HttpResponse {
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    send_raw_http(port, req.as_bytes(), 15)
}

// --- Synthetic EBML/MKV builders ---

fn ebml_id(id: u32) -> Vec<u8> {
    let bytes = id.to_be_bytes();
    let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(3);
    bytes[first_nz..].to_vec()
}

fn ebml_size(size: u64) -> Vec<u8> {
    if size < 0x7F {
        vec![0x80 | (size as u8)]
    } else if size < 0x3FFF {
        vec![0x40 | ((size >> 8) as u8), size as u8]
    } else if size < 0x1F_FFFF {
        vec![
            0x20 | ((size >> 16) as u8),
            (size >> 8) as u8,
            size as u8,
        ]
    } else {
        vec![
            0x10 | ((size >> 24) as u8),
            (size >> 16) as u8,
            (size >> 8) as u8,
            size as u8,
        ]
    }
}

fn ebml_elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = ebml_id(id);
    out.extend_from_slice(&ebml_size(payload.len() as u64));
    out.extend_from_slice(payload);
    out
}

fn ebml_uint(id: u32, val: u64) -> Vec<u8> {
    let bytes = val.to_be_bytes();
    let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    ebml_elem(id, &bytes[first_nz..])
}

fn ebml_str(id: u32, s: &str) -> Vec<u8> {
    ebml_elem(id, s.as_bytes())
}

fn ebml_float64(id: u32, val: f64) -> Vec<u8> {
    ebml_elem(id, &val.to_be_bytes())
}

fn make_avcc(profile_idc: u8, level_idc: u8) -> Vec<u8> {
    let sps = [0x67, profile_idc, 0x00, level_idc];
    let pps = [0x68, 0xCE, 0x3C, 0x80];
    let mut out = vec![1, profile_idc, 0x00, level_idc, 0xFF, 0xE1];
    out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    out.extend_from_slice(&sps);
    out.push(1);
    out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    out.extend_from_slice(&pps);
    out
}

fn make_aac_asc(aot: u8, freq_idx: u8, channels: u8) -> Vec<u8> {
    let b0 = (aot << 3) | (freq_idx >> 1);
    let b1 = ((freq_idx & 1) << 7) | (channels << 3);
    vec![b0, b1]
}

fn make_avcc_nal(nal_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + 1 + payload.len());
    out.extend_from_slice(&((1 + payload.len()) as u32).to_be_bytes());
    out.push(nal_type);
    out.extend_from_slice(payload);
    out
}

fn make_video_track(track_num: u64) -> Vec<u8> {
    let mut video = Vec::new();
    video.extend_from_slice(&ebml_uint(0xB0, 1280));
    video.extend_from_slice(&ebml_uint(0xBA, 720));

    let mut te = Vec::new();
    te.extend_from_slice(&ebml_uint(0xD7, track_num));
    te.extend_from_slice(&ebml_uint(0x73C5, track_num * 100));
    te.extend_from_slice(&ebml_uint(0x83, 1));
    te.extend_from_slice(&ebml_str(0x86, "V_MPEG4/ISO/AVC"));
    te.extend_from_slice(&ebml_elem(0x63A2, &make_avcc(66, 31)));
    te.extend_from_slice(&ebml_elem(0xE0, &video));
    ebml_elem(0xAE, &te)
}

fn make_audio_track(track_num: u64, codec_id: &str, codec_private: Option<&[u8]>) -> Vec<u8> {
    let mut audio = Vec::new();
    audio.extend_from_slice(&ebml_float64(0xB5, 48_000.0));
    audio.extend_from_slice(&ebml_uint(0x9F, 2));

    let mut te = Vec::new();
    te.extend_from_slice(&ebml_uint(0xD7, track_num));
    te.extend_from_slice(&ebml_uint(0x73C5, track_num * 100));
    te.extend_from_slice(&ebml_uint(0x83, 2));
    te.extend_from_slice(&ebml_str(0x86, codec_id));
    if let Some(cp) = codec_private {
        te.extend_from_slice(&ebml_elem(0x63A2, cp));
    }
    te.extend_from_slice(&ebml_elem(0xE1, &audio));
    ebml_elem(0xAE, &te)
}

fn make_subtitle_track(track_num: u64, codec_id: &str, lang: &str) -> Vec<u8> {
    let mut te = Vec::new();
    te.extend_from_slice(&ebml_uint(0xD7, track_num));
    te.extend_from_slice(&ebml_uint(0x73C5, track_num * 100));
    te.extend_from_slice(&ebml_uint(0x83, 17));
    te.extend_from_slice(&ebml_str(0x22B59C, lang));
    te.extend_from_slice(&ebml_str(0x86, codec_id));
    ebml_elem(0xAE, &te)
}

fn make_simple_block(track_num: u8, rel_ts: i16, keyframe: bool, payload: &[u8]) -> Vec<u8> {
    let mut data = Vec::with_capacity(4 + payload.len());
    data.push(0x80 | track_num);
    data.extend_from_slice(&rel_ts.to_be_bytes());
    data.push(if keyframe { 0x80 } else { 0x00 });
    data.extend_from_slice(payload);
    ebml_elem(0xA3, &data)
}

fn make_block_group_with_duration(
    track_num: u8,
    rel_ts: i16,
    duration_ms: u64,
    payload: &[u8],
) -> Vec<u8> {
    let mut data = Vec::with_capacity(4 + payload.len());
    data.push(0x80 | track_num);
    data.extend_from_slice(&rel_ts.to_be_bytes());
    data.push(0x00);
    data.extend_from_slice(payload);

    let mut grp = Vec::new();
    grp.extend_from_slice(&ebml_elem(0xA1, &data));
    grp.extend_from_slice(&ebml_uint(0x9B, duration_ms));
    ebml_elem(0xA0, &grp)
}

fn build_mkv_clusters(
    tracks_payload: &[u8],
    clusters: &[(u64, Vec<Vec<u8>>)],
    duration_ms: f64,
    with_cues: bool,
) -> Vec<u8> {
    let mut header = Vec::new();
    header.extend_from_slice(&ebml_uint(0x4286, 1));
    header.extend_from_slice(&ebml_uint(0x42F7, 1));
    header.extend_from_slice(&ebml_uint(0x42F2, 4));
    header.extend_from_slice(&ebml_uint(0x42F3, 8));
    header.extend_from_slice(&ebml_str(0x4282, "matroska"));
    header.extend_from_slice(&ebml_uint(0x4287, 4));
    header.extend_from_slice(&ebml_uint(0x4285, 2));
    let ebml_hdr = ebml_elem(0x1A45_DFA3, &header);

    let mut info = Vec::new();
    info.extend_from_slice(&ebml_uint(0x2AD7B1, 1_000_000));
    info.extend_from_slice(&ebml_float64(0x4489, duration_ms));
    info.extend_from_slice(&ebml_str(0x4D80, "vid2local-it"));
    info.extend_from_slice(&ebml_str(0x5741, "vid2local-it"));
    let info_elem = ebml_elem(0x1549_A966, &info);

    let tracks_elem = ebml_elem(0x1654_AE6B, tracks_payload);

    let mut seg_body = Vec::new();
    seg_body.extend_from_slice(&info_elem);
    seg_body.extend_from_slice(&tracks_elem);

    let mut cue_points = Vec::new();
    for (cluster_ts_ms, blocks) in clusters {
        let cluster_rel_offset = seg_body.len() as u64;
        let mut cluster_body = ebml_uint(0xE7, *cluster_ts_ms);
        for b in blocks {
            cluster_body.extend_from_slice(b);
        }
        seg_body.extend_from_slice(&ebml_elem(ID_CLUSTER, &cluster_body));

        if with_cues {
            let mut tp = Vec::new();
            tp.extend_from_slice(&ebml_uint(ID_CUE_TRACK, 1));
            tp.extend_from_slice(&ebml_uint(ID_CUE_CLUSTER_POSITION, cluster_rel_offset));
            let mut cp = Vec::new();
            cp.extend_from_slice(&ebml_uint(ID_CUE_TIME, *cluster_ts_ms));
            cp.extend_from_slice(&ebml_elem(ID_CUE_TRACK_POSITIONS, &tp));
            cue_points.extend_from_slice(&ebml_elem(ID_CUE_POINT, &cp));
        }
    }

    if with_cues {
        seg_body.extend_from_slice(&ebml_elem(ID_CUES, &cue_points));
    }

    let seg_elem = ebml_elem(ID_SEGMENT, &seg_body);
    let mut out = ebml_hdr;
    out.extend_from_slice(&seg_elem);
    out
}

fn write_temp_mkv(bytes: &[u8]) -> NamedTempFile {
    let mut tmp = NamedTempFile::new().expect("create temp mkv");
    tmp.write_all(bytes).expect("write temp mkv");
    tmp.flush().expect("flush temp mkv");
    tmp
}

fn pid_of(packet: &[u8]) -> u16 {
    (((packet[1] & 0x1F) as u16) << 8) | (packet[2] as u16)
}

#[test]
fn mkv_with_cues_serves_hls_v3_playlist_ts_segment_and_range_mkv() {
    let _g = MKV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let mut tracks = make_video_track(1);
    tracks.extend_from_slice(&make_audio_track(2, "A_AAC", Some(&make_aac_asc(2, 3, 2))));
    tracks.extend_from_slice(&make_subtitle_track(3, "S_TEXT/UTF8", "spa"));

    let idr = make_avcc_nal(0x65, &[0xAA; 24]);
    let p_frame = make_avcc_nal(0x41, &[0xBB; 16]);
    let aac_frame = [0x21u8; 16];

    let clusters = vec![
        (
            0u64,
            vec![
                make_simple_block(1, 0, true, &idr),
                make_simple_block(2, 0, true, &aac_frame),
                make_simple_block(1, 1000, false, &p_frame),
                make_block_group_with_duration(3, 500, 2000, b"Hola desde MKV"),
            ],
        ),
        (
            4000u64,
            vec![
                make_simple_block(1, 0, true, &idr),
                make_simple_block(2, 0, true, &aac_frame),
            ],
        ),
    ];

    let mkv_bytes = build_mkv_clusters(&tracks, &clusters, 8000.0, true);
    let tmp = write_temp_mkv(&mkv_bytes);
    let fd = tmp.reopen().expect("reopen").into_raw_fd();

    let load = core_load_media(fd, "sample.mkv", -1, None);
    assert!(load.ok, "expected MKV load to succeed: {load:?}");
    assert_eq!(
        load.mode.as_deref(),
        Some(MediaMode::VirtualHlsV3.as_str())
    );
    let sid = load.session_id.expect("session_id");

    // Verify SessionDto fields exposed by runtime
    let dto: SessionDto = runtime().current_session_dto();
    assert_eq!(dto.has_cues, Some(true));
    assert_eq!(dto.duration_ms, Some(8000));
    assert_eq!(dto.base_time_offset_ms, Some(0));
    assert_eq!(dto.hls_url.as_deref(), Some(format!("/media/{sid}/master.m3u8").as_str()));
    assert_eq!(dto.mkv_url.as_deref(), Some(format!("/media/{sid}/video.mkv").as_str()));
    assert_eq!(dto.fmp4_url.as_deref(), Some(format!("/media/{sid}/stream.mp4").as_str()));
    assert!(dto.error.is_none());

    // 1. master.m3u8 HLS v3 without forbidden tags
    let m3u8 = http_get(srv.port, &format!("/media/{sid}/master.m3u8"));
    assert_eq!(m3u8.status, 200);
    assert_eq!(
        m3u8.header("content-type"),
        Some("application/vnd.apple.mpegurl")
    );
    assert_eq!(m3u8.header("cache-control"), Some("no-store"));
    let playlist = String::from_utf8(m3u8.body).expect("utf-8 m3u8");
    assert!(playlist.starts_with("#EXTM3U\n"));
    assert!(playlist.contains("#EXT-X-VERSION:3"));
    assert!(playlist.contains("#EXT-X-PLAYLIST-TYPE:VOD"));
    assert!(playlist.contains("seg_0.ts"));
    assert!(playlist.contains("#EXT-X-ENDLIST"));
    assert!(!playlist.contains("EXT-X-MEDIA\n") && !playlist.contains("EXT-X-MEDIA:"));
    assert!(!playlist.contains("EXT-X-INDEPENDENT-SEGMENTS"));

    // 2. seg_0.ts: multiple of 188 B, sync 0x47, starts with PAT + PMT
    let seg0 = http_get(srv.port, &format!("/media/{sid}/seg_0.ts"));
    assert_eq!(seg0.status, 200);
    assert_eq!(seg0.header("content-type"), Some("video/mp2t"));
    assert!(seg0.body.len() >= TS_PACKET_SIZE * 2);
    assert_eq!(seg0.body.len() % TS_PACKET_SIZE, 0);
    for chunk in seg0.body.chunks_exact(TS_PACKET_SIZE) {
        assert_eq!(chunk[0], TS_SYNC_BYTE);
    }
    assert_eq!(pid_of(&seg0.body[..TS_PACKET_SIZE]), PID_PAT);
    assert_eq!(
        pid_of(&seg0.body[TS_PACKET_SIZE..TS_PACKET_SIZE * 2]),
        PID_PMT
    );

    // 3. video.mkv supports Range: bytes=0-15 -> 206 Partial Content
    let range_resp = http_get_range(srv.port, &format!("/media/{sid}/video.mkv"), "bytes=0-15");
    assert_eq!(range_resp.status, 206);
    assert_eq!(range_resp.header("content-type"), Some("video/x-matroska"));
    assert_eq!(range_resp.header("accept-ranges"), Some("bytes"));
    assert_eq!(range_resp.body, &mkv_bytes[..16]);

    // 4. HEAD stream.mp4?t=5 snaps to CuePoint <= 5s (4000ms) WITHOUT consuming hls_remux_sem
    let held1 = runtime().hls_remux_sem.clone().try_acquire_owned().expect("permit 1");
    let held2 = runtime().hls_remux_sem.clone().try_acquire_owned().expect("permit 2");
    assert_eq!(runtime().hls_remux_sem.available_permits(), 0);

    let head_fmp4 = http_head(srv.port, &format!("/media/{sid}/stream.mp4?t=5"));
    assert_eq!(head_fmp4.status, 200);
    assert_eq!(head_fmp4.header("content-type"), Some("video/mp4"));
    assert_eq!(head_fmp4.header("accept-ranges"), Some("none"));
    assert_eq!(head_fmp4.header("x-vid2local-base-offset-ms"), Some("4000"));
    assert!(head_fmp4.body.is_empty());

    drop(held1);
    drop(held2);

    // 5. Embedded S_TEXT/UTF8 subtitle served at /media/{sid}/subs.json
    let subs = http_get(srv.port, &format!("/media/{sid}/subs.json"));
    assert_eq!(subs.status, 200);
    let subs_text = String::from_utf8(subs.body).expect("utf-8 subs json");
    assert!(subs_text.contains("Hola desde MKV"));
}

#[test]
fn mkv_without_cues_warns_non_fatal_and_streams_fmp4_from_zero() {
    let _g = MKV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let mut tracks = make_video_track(1);
    tracks.extend_from_slice(&make_audio_track(2, "A_AAC", Some(&make_aac_asc(2, 3, 2))));

    let idr = make_avcc_nal(0x65, &[0xCC; 20]);
    let clusters = vec![(0u64, vec![make_simple_block(1, 0, true, &idr)])];

    let mkv_bytes = build_mkv_clusters(&tracks, &clusters, 5000.0, false);
    let tmp = write_temp_mkv(&mkv_bytes);
    let fd = tmp.reopen().expect("reopen").into_raw_fd();

    let load = core_load_media(fd, "nocues.mkv", -1, None);
    assert!(load.ok, "MKV without Cues must load non-fatally: {load:?}");
    assert_eq!(
        load.mode.as_deref(),
        Some(MediaMode::Fmp4Progressive.as_str())
    );
    assert!(
        load.warnings
            .iter()
            .any(|w| w.code == ErrorCode::ErrMediaMkvNoCues.as_str()),
        "expected ERR_MEDIA_MKV_NO_CUES in warnings: {:?}",
        load.warnings
    );

    let sid = load.session_id.expect("session_id");
    let dto = runtime().current_session_dto();
    assert!(dto.error.is_none(), "error must be None when Cues absent");
    assert_eq!(dto.has_cues, Some(false));
    assert!(dto.hls_url.is_none());

    // master.m3u8 returns 404 ERR_MEDIA_MKV_NO_CUES
    let m3u8 = http_get(srv.port, &format!("/media/{sid}/master.m3u8"));
    assert_eq!(m3u8.status, 404);
    let err: ErrorDto = serde_json::from_slice(&m3u8.body).expect("ErrorDto JSON");
    assert_eq!(err.code, ErrorCode::ErrMediaMkvNoCues.as_str());

    // GET /media/{sid}/stream.mp4?t=30 ignores t>0, returns 200 with offset 0
    let fmp4 = http_get(srv.port, &format!("/media/{sid}/stream.mp4?t=30"));
    assert_eq!(fmp4.status, 200);
    assert_eq!(fmp4.header("content-type"), Some("video/mp4"));
    assert_eq!(fmp4.header("accept-ranges"), Some("none"));
    assert_eq!(fmp4.header("x-vid2local-base-offset-ms"), Some("0"));
    assert!(fmp4.body.len() > 16);
    assert_eq!(&fmp4.body[4..8], b"ftyp");
}

#[test]
fn hls_remux_semaphore_returns_503_when_saturated() {
    let _g = MKV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let mut tracks = make_video_track(1);
    tracks.extend_from_slice(&make_audio_track(2, "A_AAC", Some(&make_aac_asc(2, 3, 2))));
    let idr = make_avcc_nal(0x65, &[0xDD; 16]);
    let mkv_bytes = build_mkv_clusters(
        &tracks,
        &[(0u64, vec![make_simple_block(1, 0, true, &idr)])],
        4000.0,
        true,
    );
    let tmp = write_temp_mkv(&mkv_bytes);
    let fd = tmp.reopen().expect("reopen").into_raw_fd();
    let sid = core_load_media(fd, "sat.mkv", -1, None)
        .session_id
        .expect("session_id");

    let p1 = runtime().hls_remux_sem.clone().try_acquire_owned().expect("permit 1");
    let p2 = runtime().hls_remux_sem.clone().try_acquire_owned().expect("permit 2");

    let resp = http_get(srv.port, &format!("/media/{sid}/seg_0.ts"));
    assert_eq!(resp.status, 503);
    assert_eq!(resp.header("retry-after"), Some("1"));
    let err: ErrorDto = serde_json::from_slice(&resp.body).expect("ErrorDto JSON");
    assert_eq!(err.code, ErrorCode::ErrHttpMaxConns.as_str());

    drop(p1);
    drop(p2);
}

#[test]
fn hls_segment_over_15mb_returns_413_payload_too_large() {
    let _g = MKV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let tracks = make_video_track(1);
    let oversized_payload = vec![0x55u8; MAX_HLS_SEGMENT_RAM_BYTES + 1024];
    let big_idr = make_avcc_nal(0x65, &oversized_payload);
    let mkv_bytes = build_mkv_clusters(
        &tracks,
        &[(0u64, vec![make_simple_block(1, 0, true, &big_idr)])],
        4000.0,
        true,
    );
    let tmp = write_temp_mkv(&mkv_bytes);
    let fd = tmp.reopen().expect("reopen").into_raw_fd();
    let sid = core_load_media(fd, "huge.mkv", -1, None)
        .session_id
        .expect("session_id");

    let resp = http_get(srv.port, &format!("/media/{sid}/seg_0.ts"));
    assert_eq!(resp.status, 413);
    let err: ErrorDto = serde_json::from_slice(&resp.body).expect("ErrorDto JSON");
    assert_eq!(err.code, ErrorCode::ErrMediaMkvSegmentTooLarge.as_str());
}

#[test]
fn ac3_only_mkv_rejected_by_probe_returns_415_on_all_media_routes() {
    let _g = MKV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let mut tracks = make_video_track(1);
    tracks.extend_from_slice(&make_audio_track(2, "A_AC3", None));
    let idr = make_avcc_nal(0x65, &[0xEE; 16]);
    let mkv_bytes = build_mkv_clusters(
        &tracks,
        &[(0u64, vec![make_simple_block(1, 0, true, &idr)])],
        4000.0,
        true,
    );
    let tmp = write_temp_mkv(&mkv_bytes);
    let fd = tmp.reopen().expect("reopen").into_raw_fd();

    let load = core_load_media(fd, "ac3.mkv", -1, None);
    assert!(load.ok, "AC-3 MKV should load provisionally: {load:?}");
    assert!(
        load.warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnPendingCapabilityProbe.as_str()),
        "expected WARN_PENDING_CAPABILITY_PROBE: {:?}",
        load.warnings
    );
    let sid = load.session_id.expect("session_id");

    let probe_json = format!(
        r#"{{
            "type": "CAPABILITY_PROBE",
            "session_id": "{sid}",
            "ua": "Mozilla/5.0 (SmartTV; Legacy)",
            "viewport": {{ "w": 1920, "h": 1080 }},
            "canPlay": {{
                "h264_bp": "probably",
                "h264_hp": "probably",
                "aac": "probably",
                "mp3": "maybe",
                "ac3": "",
                "eac3": "",
                "hevc": "",
                "vp9_mp4": "",
                "mkv": "maybe",
                "hls_native": "maybe"
            }},
            "apis": {{ "fullscreen": true, "textTracks": true, "xhrTimeout": true }}
        }}"#
    );
    let probe_resp = http_post_json(srv.port, "/api/telemetry", &probe_json);
    assert_eq!(probe_resp.status, 200);
    let parsed: ProbeResponse = serde_json::from_slice(&probe_resp.body).expect("ProbeResponse");
    assert_eq!(parsed.session.state, SessionState::Negotiated);
    assert_eq!(
        parsed.session.error.as_ref().map(|e| e.code.as_str()),
        Some(ErrorCode::ErrMediaAudioCodecUnsupported.as_str())
    );

    for path in [
        format!("/media/{sid}/master.m3u8"),
        format!("/media/{sid}/seg_0.ts"),
        format!("/media/{sid}/video.mkv"),
        format!("/media/{sid}/stream.mp4?t=0"),
    ] {
        let resp = http_get(srv.port, &path);
        assert_eq!(resp.status, 415, "expected 415 for {path}");
        let err: ErrorDto = serde_json::from_slice(&resp.body).expect("ErrorDto JSON");
        assert_eq!(err.code, ErrorCode::ErrMediaAudioCodecUnsupported.as_str());
    }
}
