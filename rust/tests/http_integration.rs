use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::io::IntoRawFd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lanstream::{
    core_init, core_load_media, core_poll_telemetry_snapshot, core_record_android_event,
    core_start_server, core_stop_server, core_unload_media, mp4_inspector, runtime,
    virtual_faststart, ErrorCode, MediaMode, ProbeResponse, SessionDto, SessionState,
    TelemetrySnapshot, WarnCode, CHUNK_POOL_SLOTS, CHUNK_SIZE_BYTES, INDEX_SESSION_PLACEHOLDER,
    MAX_MEDIA_CONNS, MAX_MOOV_BYTES,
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

    fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).expect("connect to server");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set_read_timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .expect("set_write_timeout");
        stream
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

fn read_headers_only(stream: &mut TcpStream) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp).expect("read header chunk");
        assert!(n > 0, "EOF before headers complete");
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head_str = String::from_utf8_lossy(&buf[..pos]);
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
            return (status, headers, buf[pos + 4..].to_vec());
        }
    }
}

fn http_get(port: u16, path: &str, extra_headers: &[(&str, &str)]) -> HttpResponse {
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    send_raw_http(port, req.as_bytes())
}

fn http_head(port: u16, path: &str, extra_headers: &[(&str, &str)]) -> HttpResponse {
    let mut req = format!("HEAD {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    send_raw_http(port, req.as_bytes())
}

fn http_post_json(port: u16, path: &str, json: &str) -> HttpResponse {
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json}",
        json.len()
    );
    send_raw_http(port, req.as_bytes())
}

fn wait_until<F: Fn() -> bool>(timeout: Duration, cond: F) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    cond()
}

// --- Synthetic MP4 builders (in-memory / tempfile, never rust/tests/fixtures/) ---

fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn make_box_64(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (16 + payload.len()) as u64;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(&total.to_be_bytes());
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

fn make_avc1_entry(profile_idc: u8, constraint_flags: u8, level_idc: u8) -> Vec<u8> {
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
    let avcc = make_box(b"avcC", &[1, profile_idc, constraint_flags, level_idc, 0xFF, 0xE0, 0x00]);
    p.extend_from_slice(&avcc);
    make_box(b"avc1", &p)
}

fn make_mp4a_entry(object_type_indication: u8, aot: u8) -> Vec<u8> {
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
    es.extend_from_slice(&[0x04, 17, object_type_indication, 0x15, 0x00, 0x00, 0x00]);
    es.extend_from_slice(&128_000u32.to_be_bytes());
    es.extend_from_slice(&128_000u32.to_be_bytes());
    let asc_b0 = (aot << 3) | (0x03 >> 1);
    let asc_b1 = ((0x03 & 0x01) << 7) | (0x02 << 3);
    es.extend_from_slice(&[0x05, 2, asc_b0, asc_b1]);
    es.extend_from_slice(&[0x06, 1, 0x02]);
    let esds = make_full_box(b"esds", 0, 0, &es);
    p.extend_from_slice(&esds);
    make_box(b"mp4a", &p)
}

fn make_ac3_entry() -> Vec<u8> {
    let mut p = Vec::with_capacity(40);
    p.extend_from_slice(&[0u8; 6]);
    p.extend_from_slice(&1u16.to_be_bytes());
    p.extend_from_slice(&[0u8; 8]);
    p.extend_from_slice(&2u16.to_be_bytes());
    p.extend_from_slice(&16u16.to_be_bytes());
    p.extend_from_slice(&0u16.to_be_bytes());
    p.extend_from_slice(&0u16.to_be_bytes());
    p.extend_from_slice(&(48_000u32 << 16).to_be_bytes());
    p.extend_from_slice(&make_box(b"dac3", &[0x00, 0x00, 0x00]));
    make_box(b"ac-3", &p)
}

fn make_trak_with_entry(
    track_id: u32,
    handler: &[u8; 4],
    entry: Vec<u8>,
    offsets: &[u32],
    extra_boxes: &[Vec<u8>],
) -> Vec<u8> {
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
    stsz_p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    let stsz = make_full_box(b"stsz", 0, 0, &stsz_p);

    let mut stbl_p = Vec::new();
    stbl_p.extend_from_slice(&stsd);
    stbl_p.extend_from_slice(&stts);
    stbl_p.extend_from_slice(&stsc);
    stbl_p.extend_from_slice(&stsz);
    stbl_p.extend_from_slice(&make_stco(offsets));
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
    for b in extra_boxes {
        trak_p.extend_from_slice(b);
    }
    make_box(b"trak", &trak_p)
}

fn write_temp(bytes: &[u8]) -> NamedTempFile {
    let mut tmp = NamedTempFile::new().expect("create tempfile");
    tmp.write_all(bytes).expect("write tempfile");
    tmp.flush().expect("flush tempfile");
    tmp
}

fn make_faststart_mp4(mdat_payload: &[u8]) -> NamedTempFile {
    let ftyp = make_ftyp();
    let template_moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[0], &[]),
            make_trak_with_entry(2, b"soun", make_mp4a_entry(0x40, 2), &[0], &[]),
        ]
        .concat(),
    );
    let mdat_off = (ftyp.len() + template_moov.len() + 8) as u32;
    let moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[mdat_off], &[]),
            make_trak_with_entry(2, b"soun", make_mp4a_entry(0x40, 2), &[mdat_off], &[]),
        ]
        .concat(),
    );
    let mdat = make_box(b"mdat", mdat_payload);
    write_temp(&[ftyp, moov, mdat].concat())
}

fn make_non_faststart_mp4_with_sentinel(mdat_payload: &[u8], sentinel: &[u8]) -> NamedTempFile {
    let ftyp = make_ftyp();
    let mdat = make_box(b"mdat", mdat_payload);
    let mdat_off = (ftyp.len() + 8) as u32;
    let free_sentinel = make_box(b"free", sentinel);
    let moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[mdat_off], &[]),
            make_trak_with_entry(2, b"soun", make_mp4a_entry(0x40, 2), &[mdat_off], &[]),
        ]
        .concat(),
    );
    write_temp(&[ftyp, mdat, free_sentinel, moov].concat())
}

fn make_ac3_only_mp4() -> NamedTempFile {
    let ftyp = make_ftyp();
    let template_moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[0], &[]),
            make_trak_with_entry(2, b"soun", make_ac3_entry(), &[0], &[]),
        ]
        .concat(),
    );
    let mdat_off = (ftyp.len() + template_moov.len() + 8) as u32;
    let moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[mdat_off], &[]),
            make_trak_with_entry(2, b"soun", make_ac3_entry(), &[mdat_off], &[]),
        ]
        .concat(),
    );
    let mdat = make_box(b"mdat", &vec![0x55u8; 4096]);
    write_temp(&[ftyp, moov, mdat].concat())
}

fn make_ac3_plus_aac_mp4() -> NamedTempFile {
    let ftyp = make_ftyp();
    let template_moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[0], &[]),
            make_trak_with_entry(2, b"soun", make_ac3_entry(), &[0], &[]),
            make_trak_with_entry(3, b"soun", make_mp4a_entry(0x40, 2), &[0], &[]),
        ]
        .concat(),
    );
    let mdat_off = (ftyp.len() + template_moov.len() + 8) as u32;
    let moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[mdat_off], &[]),
            make_trak_with_entry(2, b"soun", make_ac3_entry(), &[mdat_off], &[]),
            make_trak_with_entry(3, b"soun", make_mp4a_entry(0x40, 2), &[mdat_off], &[]),
        ]
        .concat(),
    );
    let mdat = make_box(b"mdat", &vec![0x42u8; 2048]);
    write_temp(&[ftyp, moov, mdat].concat())
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn root_html_injects_empty_session_without_cache_and_no_api_session() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();
    assert_eq!(core_unload_media(), 0);

    let resp = http_get(srv.port, "/", &[]);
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

    let html = String::from_utf8(resp.body).expect("utf-8 html");
    assert!(
        !html.contains(INDEX_SESSION_PLACEHOLDER),
        "session placeholder must be replaced"
    );
    let dto: SessionDto = serde_json::from_str(
        html.split("window.__VID2LOCAL_SESSION__")
            .nth(1)
            .and_then(|s| s.split_once('='))
            .map(|(_, rest)| rest.trim().trim_start())
            .and_then(|s| s.split(';').next())
            .map(str::trim)
            .unwrap_or(""),
    )
    .unwrap_or_else(|_| {
        // Fallback: assert literal JSON state present if embedded template differs
        assert!(html.contains("\"state\":\"Empty\""));
        SessionDto::empty()
    });
    assert_eq!(dto.state, SessionState::Empty);

    let api_session = http_get(srv.port, "/api/session", &[]);
    assert_eq!(api_session.status, 404);
}

#[test]
fn head_get_ranges_if_range_multipart_416_410_and_no_moov_sentinel_leak() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    // Part 1: direct_mp4 HEAD with strong and weak If-Range
    let direct_tmp = make_faststart_mp4(&vec![0xABu8; 4096]);
    let load_direct = core_load_media(
        direct_tmp.reopen().expect("reopen").into_raw_fd(),
        "direct.mp4",
        -1,
        None,
    );
    assert!(load_direct.ok, "{load_direct:?}");
    assert_eq!(load_direct.mode.as_deref(), Some(MediaMode::DirectMp4.as_str()));
    let sid_direct = load_direct.session_id.expect("sid");
    let media_path_direct = format!("/media/{sid_direct}/video.mp4");

    let head_plain = http_head(srv.port, &media_path_direct, &[]);
    assert_eq!(head_plain.status, 200);
    let etag = head_plain.header("etag").expect("etag").to_string();
    let total_len: u64 = head_plain
        .header("content-length")
        .expect("content-length")
        .parse()
        .expect("parse len");

    let head_strong = http_head(
        srv.port,
        &media_path_direct,
        &[("Range", "bytes=0-1023"), ("If-Range", &etag)],
    );
    assert_eq!(head_strong.status, 206);
    assert_eq!(head_strong.header("content-length"), Some("1024"));
    assert_eq!(
        head_strong.header("content-range"),
        Some(format!("bytes 0-1023/{total_len}").as_str())
    );
    assert!(head_strong.body.is_empty());
    assert_eq!(runtime().media_sem.available_permits(), MAX_MEDIA_CONNS);
    assert_eq!(runtime().pool.available_slots(), CHUNK_POOL_SLOTS);

    let weak_etag = format!("W/{etag}");
    let head_weak = http_head(
        srv.port,
        &media_path_direct,
        &[("Range", "bytes=0-1023"), ("If-Range", &weak_etag)],
    );
    assert_eq!(head_weak.status, 200);
    assert_eq!(
        head_weak.header("content-length"),
        Some(total_len.to_string().as_str())
    );
    assert!(head_weak.body.is_empty());
    assert_eq!(runtime().media_sem.available_permits(), MAX_MEDIA_CONNS);
    assert_eq!(runtime().pool.available_slots(), CHUNK_POOL_SLOTS);

    // Part 2: virtual_faststart_mp4 crossing moov -> mdat boundary without leaking original moov sentinel
    let sentinel = b"VID2LOCAL_ORIGINAL_MOOV_SENTINEL_9999";
    let mdat_payload = vec![0xCDu8; 4096];
    let vfs_tmp = make_non_faststart_mp4_with_sentinel(&mdat_payload, sentinel);
    let load_vfs = core_load_media(
        vfs_tmp.reopen().expect("reopen").into_raw_fd(),
        "non_faststart.mp4",
        -1,
        None,
    );
    assert!(load_vfs.ok, "{load_vfs:?}");
    assert_eq!(
        load_vfs.mode.as_deref(),
        Some(MediaMode::VirtualFaststartMp4.as_str())
    );
    let sid_vfs = load_vfs.session_id.expect("sid_vfs");
    let media_path_vfs = format!("/media/{sid_vfs}/video.mp4");

    // Previous session ID must return 410 Gone after replacement
    assert_eq!(http_get(srv.port, &media_path_direct, &[]).status, 410);

    // Full GET (invalid Range)
    let get_invalid = http_get(srv.port, &media_path_vfs, &[("Range", "items=0-10")]);
    assert_eq!(get_invalid.status, 200);
    assert!(get_invalid.header("content-encoding").is_none());
    assert!(!contains_subslice(&get_invalid.body, sentinel));
    let vfs_len = get_invalid.body.len() as u64;

    // > 16 non-mergeable sub-ranges -> 200 OK full
    let disjoint: Vec<String> = (0..17).map(|i| format!("{}-{}", i * 10, i * 10)).collect();
    let get_too_many = http_get(
        srv.port,
        &media_path_vfs,
        &[("Range", &format!("bytes={}", disjoint.join(",")))],
    );
    assert_eq!(get_too_many.status, 200);
    assert_eq!(get_too_many.body.len() as u64, vfs_len);
    assert!(!contains_subslice(&get_too_many.body, sentinel));

    // > 16 sub-ranges that coalesce into 2 disjoint ranges -> 206 multipart/byteranges
    let mut mergeable: Vec<String> = (0..10).map(|i| format!("{i}-{i}")).collect();
    mergeable.extend((100..108).map(|i| format!("{i}-{i}")));
    let get_multi = http_get(
        srv.port,
        &media_path_vfs,
        &[("Range", &format!("bytes={}", mergeable.join(",")))],
    );
    assert_eq!(get_multi.status, 206);
    assert!(get_multi
        .header("content-type")
        .unwrap_or("")
        .starts_with("multipart/byteranges; boundary="));
    assert!(get_multi.header("content-encoding").is_none());

    // Simple 206 range crossing segment0 -> segment1
    let get_simple = http_get(srv.port, &media_path_vfs, &[("Range", "bytes=0-2047")]);
    assert_eq!(get_simple.status, 206);
    assert_eq!(get_simple.body.len(), 2048);
    assert!(!contains_subslice(&get_simple.body, sentinel));

    // 416 Range Not Satisfiable
    let range_oob = format!("bytes={}-{}", vfs_len + 10, vfs_len + 50);
    let get_416 = http_get(srv.port, &media_path_vfs, &[("Range", &range_oob)]);
    assert_eq!(get_416.status, 416);
    assert_eq!(
        get_416.header("content-range"),
        Some(format!("bytes */{vfs_len}").as_str())
    );

    // Unload -> 410 Gone
    assert_eq!(core_unload_media(), 0);
    assert_eq!(http_get(srv.port, &media_path_vfs, &[]).status, 410);
}

#[test]
fn ninth_concurrent_get_returns_503_without_blocking_root_head_or_telemetry() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let large_payload = vec![0x77u8; 4 * 1024 * 1024]; // 4 MB so sockets stay open
    let mp4 = make_faststart_mp4(&large_payload);
    let loaded = core_load_media(mp4.reopen().expect("reopen").into_raw_fd(), "big.mp4", -1, None);
    assert!(loaded.ok);
    let sid = loaded.session_id.expect("sid");
    let path = format!("/media/{sid}/video.mp4");

    // Hold all 8 semaphore permits via real HTTP GET connections that stop reading.
    let mut conns = Vec::with_capacity(MAX_MEDIA_CONNS);
    for _ in 0..MAX_MEDIA_CONNS {
        let mut s = srv.connect();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            srv.port
        );
        s.write_all(req.as_bytes()).expect("write get");
        s.flush().expect("flush");
        let (status, _, _) = read_headers_only(&mut s);
        assert_eq!(status, 200);
        conns.push(s);
    }

    assert!(
        wait_until(Duration::from_secs(2), || {
            runtime().media_sem.available_permits() == 0
        }),
        "expected all 8 semaphore permits to be acquired"
    );

    // 9th GET must return 503 with Retry-After: 1 and record ERR_HTTP_MAX_CONNS
    let ninth = http_get(srv.port, &path, &[]);
    assert_eq!(ninth.status, 503);
    assert_eq!(ninth.header("retry-after"), Some("1"));

    let snap: TelemetrySnapshot =
        serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("snapshot json");
    assert!(snap
        .events
        .iter()
        .any(|e| e.code == ErrorCode::ErrHttpMaxConns.as_str()));

    // Root, HEAD, and telemetry must remain unblocked
    assert_eq!(http_get(srv.port, "/", &[]).status, 200);
    assert_eq!(http_head(srv.port, &path, &[]).status, 200);
    let evt_resp = http_post_json(
        srv.port,
        "/api/telemetry",
        r#"{"type":"EVENT","code":"PING","detail":"ok"}"#,
    );
    assert_eq!(evt_resp.status, 204);

    // Release all 8 connections
    drop(conns);
    assert!(
        wait_until(Duration::from_secs(2), || {
            runtime().media_sem.available_permits() == MAX_MEDIA_CONNS
        }),
        "expected semaphore permits to be released"
    );
    assert_eq!(core_unload_media(), 0);
}

#[test]
fn telemetry_chunked_over_16kb_413_and_capability_probe_write_once() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    // Chunked POST > 16 KB -> 413 + Connection: close
    let chunk = "a".repeat(20_000);
    let req = format!(
        "POST /api/telemetry HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{chunk}\r\n0\r\n\r\n",
        srv.port,
        chunk.len()
    );
    let resp_413 = send_raw_http(srv.port, req.as_bytes());
    assert_eq!(resp_413.status, 413);
    assert_eq!(resp_413.header("connection"), Some("close"));

    // Load AC-3-only MP4 -> LoadedProvisional + WARN_PENDING_CAPABILITY_PROBE
    let ac3 = make_ac3_only_mp4();
    let loaded = core_load_media(ac3.reopen().expect("reopen").into_raw_fd(), "ac3.mp4", -1, None);
    assert!(loaded.ok);
    let sid = loaded.session_id.expect("sid");
    assert!(loaded
        .warnings
        .iter()
        .any(|w| w.code == WarnCode::WarnPendingCapabilityProbe.as_str()));

    // First browser rejects AC-3 -> 200 Negotiated + ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED + 415 on media
    let probe1 = format!(
        r#"{{"type":"CAPABILITY_PROBE","session_id":"{sid}","ua":"TV-A/1.0","canPlay":{{"ac3":""}}}}"#
    );
    let r1 = http_post_json(srv.port, "/api/telemetry", &probe1);
    assert_eq!(r1.status, 200);
    let pr1: ProbeResponse = serde_json::from_slice(&r1.body).expect("parse ProbeResponse");
    assert!(pr1.ok);
    assert_eq!(pr1.session.state, SessionState::Negotiated);
    assert_eq!(
        pr1.session.error.as_ref().map(|e| e.code.as_str()),
        Some(ErrorCode::ErrMediaAudioCodecUnsupported.as_str())
    );

    let media_415 = http_get(srv.port, &format!("/media/{sid}/video.mp4"), &[]);
    assert_eq!(media_415.status, 415);

    // Second different UA says ac3="probably" -> must NOT overwrite locked verdict
    let probe2 = format!(
        r#"{{"type":"CAPABILITY_PROBE","session_id":"{sid}","ua":"TV-B/2.0","canPlay":{{"ac3":"probably"}}}}"#
    );
    let r2 = http_post_json(srv.port, "/api/telemetry", &probe2);
    assert_eq!(r2.status, 200);
    let pr2: ProbeResponse = serde_json::from_slice(&r2.body).expect("parse ProbeResponse 2");
    assert_eq!(pr2.session.state, SessionState::Negotiated);
    assert_eq!(
        pr2.session.error.as_ref().map(|e| e.code.as_str()),
        Some(ErrorCode::ErrMediaAudioCodecUnsupported.as_str())
    );

    assert_eq!(core_unload_media(), 0);
}

#[test]
fn abrupt_client_abort_logs_client_seek_abort_and_frees_resources() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = ServerGuard::start();

    let large_payload = vec![0x99u8; 8 * 1024 * 1024];
    let mp4 = make_faststart_mp4(&large_payload);
    let loaded = core_load_media(mp4.reopen().expect("reopen").into_raw_fd(), "abort.mp4", -1, None);
    assert!(loaded.ok);
    let sid = loaded.session_id.expect("sid");

    let snap_before: TelemetrySnapshot =
        serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("snap before");
    let before_seq = snap_before.events.last().map(|e| e.seq).unwrap_or(0);

    let mut s = srv.connect();
    let req = format!(
        "GET /media/{sid}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        srv.port
    );
    s.write_all(req.as_bytes()).expect("write");
    s.flush().expect("flush");
    let (status, _, _) = read_headers_only(&mut s);
    assert_eq!(status, 200);

    // Abruptly close socket without draining body.
    let _ = s.shutdown(Shutdown::Both);
    drop(s);

    assert!(
        wait_until(Duration::from_secs(3), || {
            let snap: TelemetrySnapshot =
                serde_json::from_str(&core_poll_telemetry_snapshot(before_seq as i64))
                    .expect("snap after");
            snap.events
                .iter()
                .any(|e| e.code == ErrorCode::ClientSeekAbort.as_str() && e.level == lanstream::EventLevel::Debug)
                && runtime().media_sem.available_permits() == MAX_MEDIA_CONNS
                && runtime().pool.available_slots() == CHUNK_POOL_SLOTS
        }),
        "expected DEBUG CLIENT_SEEK_ABORT and immediate release of slot & permit"
    );

    assert_eq!(core_unload_media(), 0);
}

#[test]
fn stop_server_with_hung_client_finishes_within_2s_and_port_exhausted() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(core_init(2), 0);

    // Port exhaustion check on occupied range
    let occupier = TcpListener::bind("0.0.0.0:0").expect("occupy port");
    let occupied_port = occupier.local_addr().expect("addr").port() as i32;
    let exhausted = core_start_server(Some("0.0.0.0"), occupied_port, occupied_port);
    assert!(!exhausted.ok);
    assert_eq!(
        exhausted.error_code.as_deref(),
        Some(ErrorCode::ErrHttpPortExhausted.as_str())
    );
    drop(occupier);

    // Start real server, load media, hang a client socket without reading
    let srv = ServerGuard::start();
    let mp4 = make_faststart_mp4(&vec![0x33u8; 4 * 1024 * 1024]);
    let loaded = core_load_media(mp4.reopen().expect("reopen").into_raw_fd(), "hang.mp4", -1, None);
    assert!(loaded.ok);
    let sid = loaded.session_id.expect("sid");

    let mut hung = srv.connect();
    let req = format!(
        "GET /media/{sid}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        srv.port
    );
    hung.write_all(req.as_bytes()).expect("write");
    hung.flush().expect("flush");
    // Do NOT read from `hung`

    std::thread::sleep(Duration::from_millis(80));
    let t0 = Instant::now();
    let code = core_stop_server();
    let elapsed = t0.elapsed();

    assert!(code == 0 || code == 1, "unexpected stop code: {code}");
    assert!(
        elapsed <= Duration::from_millis(2200),
        "stop_server exceeded 2s deadline: {elapsed:?}"
    );
    assert_eq!(runtime().current_session_state(), SessionState::Empty);
    drop(hung);
}

#[test]
fn invalid_fds_and_codecs_preserve_previous_session_and_ring_overflow() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(core_init(2), 0);

    let valid = make_faststart_mp4(&vec![0x11u8; 1024]);
    let ok_load = core_load_media(valid.reopen().expect("reopen").into_raw_fd(), "ok.mp4", -1, None);
    assert!(ok_load.ok);
    let prev_sid = ok_load.session_id.expect("prev_sid");

    // Invalid FD preserves previous session
    let bad_fd = core_load_media(-1, "bad.mp4", -1, None);
    assert!(!bad_fd.ok);
    assert_eq!(
        bad_fd.error_code.as_deref(),
        Some(ErrorCode::ErrSafFdNotRegular.as_str())
    );
    assert_eq!(
        runtime().current_session_dto().session_id.as_deref(),
        Some(prev_sid.as_str())
    );

    // Forbidden codec (H.264 Hi10P, profile_idc = 110) preserves previous session
    let ftyp = make_ftyp();
    let moov_hi10p = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(110, 0, 40), &[100], &[]),
            make_trak_with_entry(2, b"soun", make_mp4a_entry(0x40, 2), &[100], &[]),
        ]
        .concat(),
    );
    let hi10p_tmp = write_temp(&[ftyp, moov_hi10p, make_box(b"mdat", &[1, 2, 3, 4])].concat());
    let bad_codec = core_load_media(
        hi10p_tmp.reopen().expect("reopen").into_raw_fd(),
        "hi10p.mp4",
        -1,
        None,
    );
    assert!(!bad_codec.ok);
    assert_eq!(
        bad_codec.error_code.as_deref(),
        Some(ErrorCode::ErrMediaVideoCodecUnsupported.as_str())
    );
    assert_eq!(
        runtime().current_session_dto().session_id.as_deref(),
        Some(prev_sid.as_str())
    );

    // Ring buffer > 500 events reports oldest_seq and dropped_count monotonically
    let before: TelemetrySnapshot =
        serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("before");
    let expected_min_dropped = before.dropped_count + 525 - 500;
    for i in 0..525 {
        assert_eq!(
            core_record_android_event("INTEG_BURST", "INFO", &format!("ev-{i}")),
            0
        );
    }
    let after: TelemetrySnapshot =
        serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("after");
    assert_eq!(after.events.len(), 500);
    assert!(after.dropped_count >= expected_min_dropped);
    assert_eq!(after.events.first().map(|e| e.seq), Some(after.oldest_seq));

    assert_eq!(core_unload_media(), 0);
}

#[test]
fn virtual_faststart_stco_to_co64_cascade_and_multitrack_aac_priority() {
    let _g = INTEG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(core_init(2), 0);

    // 1. Secondary AAC-LC prioritized over AC-3 in virtual_faststart_mp4
    let multi = make_ac3_plus_aac_mp4();
    let multi_res = core_load_media(
        multi.reopen().expect("reopen").into_raw_fd(),
        "multi.mp4",
        -1,
        None,
    );
    assert!(multi_res.ok, "{multi_res:?}");
    assert_eq!(
        multi_res.mode.as_deref(),
        Some(MediaMode::VirtualFaststartMp4.as_str())
    );
    assert!(
        multi_res
            .codec_summary
            .as_deref()
            .unwrap_or("")
            .contains("AAC-LC"),
        "expected AAC-LC in codec_summary, got {:?}",
        multi_res.codec_summary
    );
    assert_eq!(core_unload_media(), 0);

    // 2. Cascading stco -> co64 promotion across u32::MAX with 64-bit mdat header and 3 tracks
    let ftyp = make_ftyp();
    let mdat = make_box_64(b"mdat", &[0xAAu8; 32]);
    let moov = make_box(
        b"moov",
        &[
            make_mvhd(),
            make_trak_with_entry(1, b"vide", make_avc1_entry(66, 0, 31), &[u32::MAX - 200], &[]),
            make_trak_with_entry(2, b"soun", make_mp4a_entry(0x40, 2), &[u32::MAX - 40], &[]),
            make_trak_with_entry(3, b"soun", make_mp4a_entry(0x40, 2), &[u32::MAX - 4], &[]),
        ]
        .concat(),
    );
    let tmp = write_temp(&[ftyp, mdat, moov].concat());
    let file = Arc::new(tmp.reopen().expect("reopen"));
    let size = file.metadata().expect("meta").len();
    let inspection = mp4_inspector::inspect_mp4(&file, size, "cascade64.mp4").expect("inspect");
    let layout = virtual_faststart::build_layout(file, &inspection).expect("build_layout");

    assert_eq!(layout.mode, MediaMode::VirtualFaststartMp4);
    assert!(
        layout.segment0.len() as u64 <= MAX_MOOV_BYTES,
        "expanded segment0 must remain within 32 MB"
    );
    assert!(
        CHUNK_POOL_SLOTS * CHUNK_SIZE_BYTES <= 4 * 1024 * 1024,
        "ChunkPool RAM must be <= 4 MB"
    );
    assert!(
        contains_subslice(&layout.segment0, b"co64"),
        "expected promoted co64 box in virtual moov"
    );
}
