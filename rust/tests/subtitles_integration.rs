use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::io::IntoRawFd;
use std::sync::Mutex;
use std::time::Duration;

use lanstream::{
    core_init, core_load_media, core_poll_telemetry_snapshot, core_start_server, core_stop_server,
    core_unload_media, runtime, ErrorCode, TelemetrySnapshot, WarnCode, MAX_MEDIA_CONNS,
    MAX_SUBTITLE_BYTES,
};
use tempfile::NamedTempFile;

static INTEG_LOCK: Mutex<()> = Mutex::new(());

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

fn pack_iso639_lang(lang: &[u8; 3]) -> u16 {
    let c0 = (lang[0] - 0x60) as u16;
    let c1 = (lang[1] - 0x60) as u16;
    let c2 = (lang[2] - 0x60) as u16;
    (c0 << 10) | (c1 << 5) | c2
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
    p.extend_from_slice(&5000u32.to_be_bytes());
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
        b"tx3g" => make_box(b"tx3g", &[0u8; 32]),
        _ => make_box(fourcc, &[0u8; 16]),
    }
}

fn make_trak(
    track_id: u32,
    handler: &[u8; 4],
    sample_entry_fourcc: &[u8; 4],
    lang: &[u8; 3],
    offset: u32,
    sample_size: u32,
    duration: u32,
) -> Vec<u8> {
    let mut tkhd_p = Vec::new();
    tkhd_p.extend_from_slice(&0u32.to_be_bytes());
    tkhd_p.extend_from_slice(&0u32.to_be_bytes());
    tkhd_p.extend_from_slice(&track_id.to_be_bytes());
    tkhd_p.extend_from_slice(&0u32.to_be_bytes());
    tkhd_p.extend_from_slice(&duration.to_be_bytes());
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
    mdhd_p.extend_from_slice(&duration.to_be_bytes());
    mdhd_p.extend_from_slice(&pack_iso639_lang(lang).to_be_bytes());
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
    stts_p.extend_from_slice(&duration.to_be_bytes());
    let stts = make_full_box(b"stts", 0, 0, &stts_p);

    let mut stsc_p = Vec::new();
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    let stsc = make_full_box(b"stsc", 0, 0, &stsc_p);

    let mut stsz_p = Vec::new();
    stsz_p.extend_from_slice(&sample_size.to_be_bytes());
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

fn make_tx3g_sample(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut s = Vec::with_capacity(2 + bytes.len());
    s.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    s.extend_from_slice(bytes);
    s
}

fn make_valid_mp4_with_tx3g(eng_text: Option<&str>, spa_text: Option<&str>) -> NamedTempFile {
    let ftyp = make_ftyp();
    let mut mdat_payload = vec![1u8, 2, 3, 4];
    let eng_rel = if let Some(t) = eng_text {
        let rel = mdat_payload.len();
        mdat_payload.extend_from_slice(&make_tx3g_sample(t));
        Some((rel, make_tx3g_sample(t).len() as u32))
    } else {
        None
    };
    let spa_rel = if let Some(t) = spa_text {
        let rel = mdat_payload.len();
        mdat_payload.extend_from_slice(&make_tx3g_sample(t));
        Some((rel, make_tx3g_sample(t).len() as u32))
    } else {
        None
    };

    let build_moov = |base_off: u32| {
        let mut tracks = vec![
            make_trak(1, b"vide", b"avc1", b"und", base_off, 4, 5000),
            make_trak(2, b"soun", b"mp4a", b"und", base_off, 4, 5000),
        ];
        if let Some((rel, sz)) = eng_rel {
            tracks.push(make_trak(
                3,
                b"sbtl",
                b"tx3g",
                b"eng",
                base_off + rel as u32,
                sz,
                3000,
            ));
        }
        if let Some((rel, sz)) = spa_rel {
            tracks.push(make_trak(
                4,
                b"sbtl",
                b"tx3g",
                b"spa",
                base_off + rel as u32,
                sz,
                3000,
            ));
        }
        let mut body = make_mvhd();
        for tr in tracks {
            body.extend_from_slice(&tr);
        }
        make_box(b"moov", &body)
    };

    let template_moov = build_moov(0);
    let mdat_payload_offset = (ftyp.len() + template_moov.len() + 8) as u32;
    let moov = build_moov(mdat_payload_offset);
    let mdat = make_box(b"mdat", &mdat_payload);

    let mut tmp = NamedTempFile::new().expect("create temp mp4");
    tmp.write_all(&ftyp).expect("write ftyp");
    tmp.write_all(&moov).expect("write moov");
    tmp.write_all(&mdat).expect("write mdat");
    tmp.flush().expect("flush mp4");
    tmp
}

fn make_temp_file(bytes: &[u8]) -> NamedTempFile {
    let mut tmp = NamedTempFile::new().expect("create temp file");
    tmp.write_all(bytes).expect("write temp file");
    tmp.flush().expect("flush temp file");
    tmp
}

#[test]
fn external_srt_bom_serves_json_and_shifted_vtt_with_nosniff_and_no_ignored_warning() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let server = ServerGuard::start();

    let mp4 = make_valid_mp4_with_tx3g(Some("English track"), Some("Pista embebida"));
    let mut srt = vec![0xEF, 0xBB, 0xBF];
    srt.extend_from_slice(
        b"1\n00:00:01,000 --> 00:00:02,500\nSubtitulo externo\n\n2\n00:00:03,000 --> 00:00:04,000\nSegunda linea\n",
    );
    let sub = make_temp_file(&srt);

    let resp = core_load_media(
        mp4.reopen().unwrap().into_raw_fd(),
        "movie.mp4",
        sub.reopen().unwrap().into_raw_fd(),
        Some("movie.srt"),
    );
    assert!(resp.ok, "load failed: {resp:?}");
    assert!(
        !resp
            .warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnSubIgnoredInActive.as_str()),
        "must not emit WARN_SUB_IGNORED_IN_ACTIVE"
    );
    let sid = resp.session_id.expect("session_id");
    let dto = runtime().current_session_dto();
    assert_eq!(dto.subs_json_url.as_deref(), Some(format!("/media/{sid}/subs.json").as_str()));
    assert_eq!(dto.subs_vtt_url.as_deref(), Some(format!("/media/{sid}/subs.vtt").as_str()));

    // Verify subs.json
    let req_json = format!("GET /media/{sid}/subs.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let res_json = send_raw_http(server.port, req_json.as_bytes());
    assert_eq!(res_json.status, 200);
    assert_eq!(res_json.header("content-type"), Some("application/json; charset=utf-8"));
    assert_eq!(res_json.header("cache-control"), Some("no-store"));
    assert_eq!(res_json.header("x-content-type-options"), Some("nosniff"));
    assert!(!res_json.body.starts_with(&[0xEF, 0xBB, 0xBF]), "JSON must not start with BOM");
    let body_json = String::from_utf8(res_json.body).expect("utf8 json");
    assert!(body_json.contains("Subtitulo externo"), "external must override tx3g");
    assert!(!body_json.contains("Pista embebida"));

    // Verify subs.vtt positive offset (+500ms)
    let req_vtt = format!("GET /media/{sid}/subs.vtt?offset_ms=500 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let res_vtt = send_raw_http(server.port, req_vtt.as_bytes());
    assert_eq!(res_vtt.status, 200);
    assert_eq!(res_vtt.header("content-type"), Some("text/vtt; charset=utf-8"));
    assert_eq!(res_vtt.header("cache-control"), Some("no-store"));
    assert_eq!(res_vtt.header("x-content-type-options"), Some("nosniff"));
    let body_vtt = String::from_utf8(res_vtt.body).expect("utf8 vtt");
    assert!(body_vtt.starts_with("WEBVTT\n\n"));
    assert!(body_vtt.contains("00:00:01.500 --> 00:00:03.000"), "got: {body_vtt}");
    assert!(body_vtt.contains("00:00:03.500 --> 00:00:04.500"), "got: {body_vtt}");

    // Verify subs.vtt negative offset saturates cleanly to 00:00:00.000
    let req_vtt_neg = format!("GET /media/{sid}/subs.vtt?offset_ms=-5000 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let res_vtt_neg = send_raw_http(server.port, req_vtt_neg.as_bytes());
    assert_eq!(res_vtt_neg.status, 200);
    let body_vtt_neg = String::from_utf8(res_vtt_neg.body).expect("utf8 vtt neg");
    assert!(body_vtt_neg.contains("00:00:00.000 --> 00:00:00.000"), "got: {body_vtt_neg}");

    // Verify 405 on POST
    let req_post = format!("POST /media/{sid}/subs.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert_eq!(send_raw_http(server.port, req_post.as_bytes()).status, 405);

    // Verify 410 Gone on obsolete sid
    let req_gone_json = "GET /media/deadbeefdeadbeef/subs.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    let req_gone_vtt = "GET /media/deadbeefdeadbeef/subs.vtt HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    assert_eq!(send_raw_http(server.port, req_gone_json.as_bytes()).status, 410);
    assert_eq!(send_raw_http(server.port, req_gone_vtt.as_bytes()).status, 410);

    assert_eq!(core_unload_media(), 0);
}

#[test]
fn embedded_tx3g_prefers_spa_over_eng_when_no_external_sub() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let server = ServerGuard::start();

    let mp4 = make_valid_mp4_with_tx3g(Some("English fallback"), Some("Hola desde MP4"));
    let resp = core_load_media(mp4.reopen().unwrap().into_raw_fd(), "movie.mp4", -1, None);
    assert!(resp.ok, "load failed: {resp:?}");
    let sid = resp.session_id.expect("session_id");

    let req_json = format!("GET /media/{sid}/subs.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let res_json = send_raw_http(server.port, req_json.as_bytes());
    assert_eq!(res_json.status, 200);
    let body_json = String::from_utf8(res_json.body).expect("utf8 json");
    assert!(body_json.contains("Hola desde MP4"), "expected spa tx3g, got: {body_json}");
    assert!(!body_json.contains("English fallback"));

    assert_eq!(core_unload_media(), 0);
}

#[test]
fn external_subtitle_errors_keep_video_playable_and_report_codes() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let server = ServerGuard::start();
    let mp4 = make_valid_mp4_with_tx3g(None, None);

    // 1. Windows-1252 fallback -> WARN/ERR_SUB_ENCODING_FALLBACK, still loads subtitle & video
    let mut win1252 = b"1\r\n00:00:00,500 --> 00:00:02,000\r\nCanci".to_vec();
    win1252.push(0xF3);
    win1252.extend_from_slice(b"n de ma");
    win1252.push(0xF1);
    win1252.extend_from_slice(b"ana\r\n");
    let sub_w1252 = make_temp_file(&win1252);
    let resp_w = core_load_media(
        mp4.reopen().unwrap().into_raw_fd(),
        "w.mp4",
        sub_w1252.reopen().unwrap().into_raw_fd(),
        Some("w.srt"),
    );
    assert!(resp_w.ok);
    assert!(
        resp_w
            .warnings
            .iter()
            .any(|w| w.code == ErrorCode::ErrSubEncodingFallback.as_str()),
        "expected ERR_SUB_ENCODING_FALLBACK, got {:?}",
        resp_w.warnings
    );

    // 2. VobSub/PGS magic bytes -> ERR_SUB_IMAGE_FORMAT_UNSUPPORTED, subtitles None, video 200
    let pgs = b"PG\x00\x00\x00\x01\x00\x00\x00\x00\x16\x00\x00";
    let sub_pgs = make_temp_file(pgs);
    let resp_pgs = core_load_media(
        mp4.reopen().unwrap().into_raw_fd(),
        "pgs.mp4",
        sub_pgs.reopen().unwrap().into_raw_fd(),
        Some("pgs.sup"),
    );
    assert!(resp_pgs.ok);
    assert!(resp_pgs
        .warnings
        .iter()
        .any(|w| w.code == ErrorCode::ErrSubImageFormatUnsupported.as_str()));
    let dto_pgs = runtime().current_session_dto();
    assert!(dto_pgs.subs_json_url.is_none());
    assert!(dto_pgs.subs_vtt_url.is_none());
    let sid_pgs = resp_pgs.session_id.expect("sid");
    assert_eq!(
        send_raw_http(
            server.port,
            format!("GET /media/{sid_pgs}/subs.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes()
        )
        .status,
        404
    );
    assert_eq!(
        send_raw_http(
            server.port,
            format!("GET /media/{sid_pgs}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes()
        )
        .status,
        200
    );

    // 3. > 10 MB -> ERR_SUB_TOO_LARGE, video still playable
    let big = vec![b'a'; MAX_SUBTITLE_BYTES + 1];
    let sub_big = make_temp_file(&big);
    let resp_big = core_load_media(
        mp4.reopen().unwrap().into_raw_fd(),
        "big.mp4",
        sub_big.reopen().unwrap().into_raw_fd(),
        Some("big.srt"),
    );
    assert!(resp_big.ok);
    assert!(resp_big
        .warnings
        .iter()
        .any(|w| w.code == ErrorCode::ErrSubTooLarge.as_str()));
    assert!(runtime().current_session_dto().subs_json_url.is_none());

    // 4. Empty subtitle -> ERR_SUB_PARSE_EMPTY, video still playable
    let sub_empty = make_temp_file(b"   \n\n");
    let resp_empty = core_load_media(
        mp4.reopen().unwrap().into_raw_fd(),
        "empty.mp4",
        sub_empty.reopen().unwrap().into_raw_fd(),
        Some("empty.srt"),
    );
    assert!(resp_empty.ok);
    assert!(resp_empty
        .warnings
        .iter()
        .any(|w| w.code == ErrorCode::ErrSubParseEmpty.as_str()));
    assert!(runtime().current_session_dto().subs_json_url.is_none());

    // Confirm codes recorded in telemetry ring
    let snap: TelemetrySnapshot =
        serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("snapshot");
    for code in [
        ErrorCode::ErrSubEncodingFallback,
        ErrorCode::ErrSubImageFormatUnsupported,
        ErrorCode::ErrSubTooLarge,
        ErrorCode::ErrSubParseEmpty,
    ] {
        assert!(
            snap.events.iter().any(|e| e.code == code.as_str()),
            "missing {} in telemetry ring",
            code.as_str()
        );
    }

    assert_eq!(core_unload_media(), 0);
}

#[test]
fn subs_endpoints_are_not_blocked_when_all_8_video_slots_are_saturated() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let server = ServerGuard::start();

    let mp4 = make_valid_mp4_with_tx3g(None, Some("Subtitulo concurrente"));
    let resp = core_load_media(mp4.reopen().unwrap().into_raw_fd(), "movie.mp4", -1, None);
    assert!(resp.ok);
    let sid = resp.session_id.expect("session_id");

    // Acquire all 8 permits from media_sem directly to simulate 8 active video streams.
    let mut permits = Vec::with_capacity(MAX_MEDIA_CONNS);
    for _ in 0..MAX_MEDIA_CONNS {
        permits.push(
            runtime()
                .media_sem
                .clone()
                .try_acquire_owned()
                .expect("acquire media permit"),
        );
    }
    assert_eq!(runtime().media_sem.available_permits(), 0);

    // Confirm video GET returns 503 when saturated.
    let video_res = send_raw_http(
        server.port,
        format!("GET /media/{sid}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes(),
    );
    assert_eq!(video_res.status, 503);

    // Confirm /subs.json and /subs.vtt bypass the 8-connection semaphore and return 200 OK.
    let json_res = send_raw_http(
        server.port,
        format!("GET /media/{sid}/subs.json HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes(),
    );
    assert_eq!(json_res.status, 200);
    assert!(String::from_utf8_lossy(&json_res.body).contains("Subtitulo concurrente"));

    let vtt_res = send_raw_http(
        server.port,
        format!("GET /media/{sid}/subs.vtt?offset_ms=250 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").as_bytes(),
    );
    assert_eq!(vtt_res.status, 200);
    assert!(vtt_res.body.starts_with(b"WEBVTT\n\n"));

    drop(permits);
    assert_eq!(core_unload_media(), 0);
}
