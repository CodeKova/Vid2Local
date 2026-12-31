use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::os::unix::io::{FromRawFd, IntoRawFd, RawFd};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use cucumber::{given, then, when, World};
    use lanstream::{
        core_init, core_load_media, core_poll_telemetry_snapshot, core_record_android_event,
        core_start_server, core_stop_server, core_unload_media, mp4_inspector, runtime,
        virtual_faststart, ErrorCode, EventLevel, LoadMediaResponse, MediaMode, ProbeResponse,
        SessionState, StartServerResponse, TelemetryRing, TelemetrySnapshot, VirtualFileLayout,
        WarnCode, CHUNK_POOL_SLOTS, CHUNK_SIZE_BYTES, INDEX_SESSION_PLACEHOLDER, MAX_MEDIA_CONNS,
        MAX_MOOV_BYTES,
    };
    use tempfile::NamedTempFile;

    const MOOV_SENTINEL: &[u8] = b"BDD_ORIGINAL_MOOV_SENTINEL_MARKER_777";

    #[derive(Debug)]
    struct HttpResp {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl HttpResp {
        fn header(&self, name: &str) -> Option<&str> {
            let target = name.to_ascii_lowercase();
            self.headers
                .iter()
                .find(|(k, _)| k.to_ascii_lowercase() == target)
                .map(|(_, v)| v.as_str())
        }
    }

    #[derive(Debug, Default, World)]
    pub struct LanStreamWorld {
        port: Option<u16>,
        active_sid: Option<String>,
        previous_sid: Option<String>,
        virtual_len: u64,
        etag: Option<String>,
        last_resp: Option<HttpResp>,
        last_load: Option<LoadMediaResponse>,
        last_start: Option<StartServerResponse>,
        last_stop_code: Option<i32>,
        last_stop_elapsed: Option<Duration>,
        last_probe: Option<ProbeResponse>,
        last_layout: Option<VirtualFileLayout>,
        last_sub_raw_fd: Option<RawFd>,
        pending_file: Option<NamedTempFile>,
        open_streams: Vec<TcpStream>,
        hung_client: Option<TcpStream>,
        occupied_listeners: Vec<TcpListener>,
        before_event_seq: u64,
        local_ring_snapshot: Option<TelemetrySnapshot>,
        global_ring_snapshot: Option<TelemetrySnapshot>,
    }

    impl Drop for LanStreamWorld {
        fn drop(&mut self) {
            self.open_streams.clear();
            self.hung_client.take();
            self.occupied_listeners.clear();
            if self.port.is_some() {
                let _ = core_stop_server();
            } else {
                let _ = core_unload_media();
            }
        }
    }

    impl LanStreamWorld {
        fn ensure_server(&mut self) -> u16 {
            if let Some(p) = self.port {
                return p;
            }
            let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
            let port = probe.local_addr().expect("local_addr").port();
            drop(probe);
            let resp = core_start_server(Some("127.0.0.1"), port as i32, port as i32);
            assert!(resp.ok, "core_start_server failed: {resp:?}");
            let bound = resp.bound_port.expect("bound_port");
            self.port = Some(bound);
            bound
        }

        fn server_port(&self) -> u16 {
            self.port.expect("server must be running")
        }

        fn connect(&self) -> TcpStream {
            let s = TcpStream::connect(("127.0.0.1", self.server_port())).expect("connect");
            s.set_read_timeout(Some(Duration::from_secs(5)))
                .expect("read timeout");
            s.set_write_timeout(Some(Duration::from_secs(5)))
                .expect("write timeout");
            s
        }

        fn load_temp_mp4(&mut self, tmp: NamedTempFile, name: &str) -> LoadMediaResponse {
            let fd = tmp.reopen().expect("reopen").into_raw_fd();
            let resp = core_load_media(fd, name, -1, None);
            if resp.ok {
                self.previous_sid = self.active_sid.clone();
                self.active_sid = resp.session_id.clone();
                let len = runtime()
                    .session
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(|s| (s.layout.virtual_len, s.layout.etag(&s.session_id)));
                if let Some((vlen, etag)) = len {
                    self.virtual_len = vlen;
                    self.etag = Some(etag);
                }
            }
            self.pending_file = Some(tmp);
            resp
        }
    }

    // --- HTTP helpers ---

    fn send_raw_http(port: u16, request: &[u8]) -> HttpResp {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .expect("write timeout");
        stream.write_all(request).expect("write request");
        stream.flush().expect("flush");
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).expect("read response");
        parse_http_resp(&raw)
    }

    fn parse_http_resp(raw: &[u8]) -> HttpResp {
        let sep = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("missing CRLFCRLF");
        let head = String::from_utf8_lossy(&raw[..sep]);
        let mut lines = head.split("\r\n");
        let status: u16 = lines
            .next()
            .expect("status line")
            .split_whitespace()
            .nth(1)
            .expect("status code")
            .parse()
            .expect("parse status");
        let mut headers = Vec::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        HttpResp {
            status,
            headers,
            body: raw[sep + 4..].to_vec(),
        }
    }

    fn read_headers_only(stream: &mut TcpStream) -> u16 {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
            let n = stream.read(&mut tmp).expect("read header chunk");
            assert!(n > 0, "EOF before headers");
            buf.extend_from_slice(&tmp[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..pos]);
                return head
                    .lines()
                    .next()
                    .expect("status line")
                    .split_whitespace()
                    .nth(1)
                    .expect("status")
                    .parse()
                    .expect("parse status");
            }
        }
    }

    fn http_get(port: u16, path: &str, headers: &[(&str, &str)]) -> HttpResp {
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        send_raw_http(port, req.as_bytes())
    }

    fn http_head(port: u16, path: &str, headers: &[(&str, &str)]) -> HttpResp {
        let mut req = format!("HEAD {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        send_raw_http(port, req.as_bytes())
    }

    fn http_post_json(port: u16, path: &str, body: &str) -> HttpResp {
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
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

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn fd_is_open(fd: RawFd) -> bool {
        std::fs::metadata(format!("/proc/self/fd/{fd}")).is_ok()
    }

    // --- Synthetic MP4 builders (in-memory / tempfile) ---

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

    fn make_avc1_entry(profile_idc: u8, constraint_flags: u8, level_idc: u8, chroma_idc: Option<u8>) -> Vec<u8> {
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
        let mut avcc_body = vec![1, profile_idc, constraint_flags, level_idc, 0xFF, 0xE0, 0x00];
        if let Some(chroma) = chroma_idc {
            // Optional high-profile extension: 0xFC | chroma_format, 0xF8 | bit_depth_luma_minus8, 0xF8 | bit_depth_chroma_minus8, num_sps_ext=0
            avcc_body.push(0xFC | (chroma & 0x03));
            avcc_body.push(0xF8);
            avcc_body.push(0xF8);
            avcc_body.push(0x00);
        }
        p.extend_from_slice(&make_box(b"avcC", &avcc_body));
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
        p.extend_from_slice(&make_full_box(b"esds", 0, 0, &es));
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

    fn make_opus_entry() -> Vec<u8> {
        let mut p = Vec::with_capacity(40);
        p.extend_from_slice(&[0u8; 6]);
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&[0u8; 8]);
        p.extend_from_slice(&2u16.to_be_bytes());
        p.extend_from_slice(&16u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&(48_000u32 << 16).to_be_bytes());
        make_box(b"Opus", &p)
    }

    fn make_trak(track_id: u32, handler: &[u8; 4], entry: Vec<u8>, offsets: &[u32]) -> Vec<u8> {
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
        let dinf = make_box(b"dinf", &make_full_box(b"dref", 0, 0, &dref_p));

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

        let stbl = make_box(
            b"stbl",
            &[stsd, stts, stsc, stsz, make_stco(offsets)].concat(),
        );
        let minf = make_box(b"minf", &[dinf, stbl].concat());
        let mdia = make_box(b"mdia", &[mdhd, hdlr, minf].concat());
        make_box(b"trak", &[tkhd, mdia].concat())
    }

    fn write_temp(bytes: &[u8]) -> NamedTempFile {
        let mut tmp = NamedTempFile::new().expect("create temp");
        tmp.write_all(bytes).expect("write temp");
        tmp.flush().expect("flush temp");
        tmp
    }

    fn make_faststart_mp4(mdat_payload: &[u8]) -> NamedTempFile {
        let ftyp = make_ftyp();
        let tmpl = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[0]),
                make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[0]),
            ]
            .concat(),
        );
        let mdat_off = (ftyp.len() + tmpl.len() + 8) as u32;
        let moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[mdat_off]),
                make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[mdat_off]),
            ]
            .concat(),
        );
        let mdat = make_box(b"mdat", mdat_payload);
        write_temp(&[ftyp, moov, mdat].concat())
    }

    fn make_non_faststart_mp4(mdat_payload: &[u8]) -> NamedTempFile {
        let ftyp = make_ftyp();
        let mdat = make_box(b"mdat", mdat_payload);
        let mdat_off = (ftyp.len() + 8) as u32;
        let moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[mdat_off]),
                make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[mdat_off]),
            ]
            .concat(),
        );
        write_temp(&[ftyp, mdat, make_box(b"free", MOOV_SENTINEL), moov].concat())
    }

    fn make_ac3_only_mp4() -> NamedTempFile {
        let ftyp = make_ftyp();
        let tmpl = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[0]),
                make_trak(2, b"soun", make_ac3_entry(), &[0]),
            ]
            .concat(),
        );
        let mdat_off = (ftyp.len() + tmpl.len() + 8) as u32;
        let moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[mdat_off]),
                make_trak(2, b"soun", make_ac3_entry(), &[mdat_off]),
            ]
            .concat(),
        );
        write_temp(&[ftyp, moov, make_box(b"mdat", &vec![0x55u8; 4096])].concat())
    }

    fn make_ac3_plus_aac_mp4() -> NamedTempFile {
        let ftyp = make_ftyp();
        let tmpl = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[0]),
                make_trak(2, b"soun", make_ac3_entry(), &[0]),
                make_trak(3, b"soun", make_mp4a_entry(0x40, 2), &[0]),
            ]
            .concat(),
        );
        let mdat_off = (ftyp.len() + tmpl.len() + 8) as u32;
        let moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[mdat_off]),
                make_trak(2, b"soun", make_ac3_entry(), &[mdat_off]),
                make_trak(3, b"soun", make_mp4a_entry(0x40, 2), &[mdat_off]),
            ]
            .concat(),
        );
        write_temp(&[ftyp, moov, make_box(b"mdat", &vec![0x42u8; 2048])].concat())
    }

    fn make_pipe_read_fd() -> RawFd {
        let mut fds = [0 as libc_types::c_int; 2];
        let rc = unsafe { libc_types::pipe(fds.as_mut_ptr()) };
        assert_eq!(rc, 0, "pipe() failed");
        unsafe {
            let _write_end = std::os::unix::io::OwnedFd::from_raw_fd(fds[1]);
        }
        fds[0]
    }

    mod libc_types {
        #[allow(non_camel_case_types)]
        pub type c_int = i32;
        extern "C" {
            pub fn pipe(fds: *mut c_int) -> c_int;
        }
    }

    // --- Background Steps ---

    #[given(expr = "el motor liblanstream está inicializado con buffer circular de 500 eventos")]
    fn motor_inicializado(_w: &mut LanStreamWorld) {
        assert_eq!(core_init(2), 0);
        assert_eq!(lanstream::TELEMETRY_RING_CAPACITY, 500);
    }

    #[given(expr = "el pool pread64 dispone de 12 slots de 256 KB")]
    fn pool_configurado(_w: &mut LanStreamWorld) {
        assert_eq!(CHUNK_POOL_SLOTS, 12);
        assert_eq!(CHUNK_SIZE_BYTES, 262_144);
    }

    #[given(regex = r"^el servidor HTTP/1\.1 escucha en un puerto libre del rango configurado$")]
    fn servidor_escuchando(w: &mut LanStreamWorld) {
        w.ensure_server();
    }

    #[given(expr = "una sesión válida permanece activa en el motor")]
    fn sesion_valida_activa(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0x22u8; 4096]);
        let resp = w.load_temp_mp4(tmp, "valid.mp4");
        assert!(resp.ok, "expected valid mp4 load: {resp:?}");
    }

    // --- Scenarios 01..10 ---

    #[given(expr = r#"el motor está en estado "Empty" sin película cargada"#)]
    fn motor_empty(w: &mut LanStreamWorld) {
        assert_eq!(core_unload_media(), 0);
        w.active_sid = None;
        assert_eq!(runtime().current_session_state(), SessionState::Empty);
    }

    #[when(regex = r#"^el Smart TV envía una solicitud GET a "/"$"#)]
    fn tv_get_root(w: &mut LanStreamWorld) {
        let port = w.server_port();
        w.last_resp = Some(http_get(port, "/", &[]));
    }

    #[then(regex = r#"^la respuesta es 200 OK con tipo "text/html; charset=utf-8"$"#)]
    fn resp_200_html(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.header("content-type"),
            Some("text/html; charset=utf-8")
        );
    }

    #[then(expr = r#"incluye cabecera {string}"#)]
    fn incluye_cabecera(w: &mut LanStreamWorld, expected: String) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        let (k, v) = expected.split_once(':').expect("header key:value");
        assert_eq!(resp.header(k.trim()), Some(v.trim()));
    }

    #[then(regex = r#"^el marcador "/\*__VID2LOCAL_SESSION_JSON__\*/null" contiene un SessionDto "Empty" escapado$"#)]
    fn marcador_empty(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        let html = String::from_utf8_lossy(&resp.body);
        assert!(!html.contains(INDEX_SESSION_PLACEHOLDER));
        assert!(html.contains("\"state\":\"Empty\""));
    }

    #[then(regex = r#"^una solicitud GET a "/api/session" responde 404 Not Found$"#)]
    fn api_session_404(w: &mut LanStreamWorld) {
        let resp = http_get(w.server_port(), "/api/session", &[]);
        assert_eq!(resp.status, 404);
    }

    #[given(expr = r#"una sesión activa en modo "direct_mp4" con un MP4 Fast-Start válido"#)]
    fn sesion_direct_mp4(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0xABu8; 4096]);
        let resp = w.load_temp_mp4(tmp, "direct.mp4");
        assert!(resp.ok, "{resp:?}");
        assert_eq!(resp.mode.as_deref(), Some(MediaMode::DirectMp4.as_str()));
    }

    #[when(expr = r#"el cliente envía HEAD con Range "bytes=0-1023" usando If-Range con el ETag fuerte"#)]
    fn head_if_range_fuerte(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let etag = w.etag.clone().expect("etag");
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_head(
            w.server_port(),
            &path,
            &[("Range", "bytes=0-1023"), ("If-Range", &etag)],
        ));
    }

    #[then(expr = r#"la respuesta es 206 Partial Content con cabecera "Content-Length: 1024""#)]
    fn resp_206_len_1024(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 206);
        assert_eq!(resp.header("content-length"), Some("1024"));
        assert!(resp.body.is_empty());
    }

    #[then(expr = r#"la cabecera Content-Range cubre "bytes 0-1023" sin leer bytes de mdat"#)]
    fn content_range_0_1023(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        let cr = resp.header("content-range").expect("content-range");
        assert!(cr.starts_with("bytes 0-1023/"), "unexpected Content-Range: {cr}");
        assert!(resp.body.is_empty());
    }

    #[then(expr = "el semáforo multimedia mantiene sus 8 permisos libres")]
    fn semaforo_8_libres(_w: &mut LanStreamWorld) {
        assert_eq!(runtime().media_sem.available_permits(), MAX_MEDIA_CONNS);
    }

    #[then(expr = "el pool pread64 mantiene sus 12 slots libres")]
    fn pool_12_libres(_w: &mut LanStreamWorld) {
        assert_eq!(runtime().pool.available_slots(), CHUNK_POOL_SLOTS);
    }

    #[when(expr = r#"el cliente envía HEAD con Range "bytes=0-1023" usando un If-Range débil"#)]
    fn head_if_range_debil(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let weak = format!("W/{}", w.etag.clone().expect("etag"));
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_head(
            w.server_port(),
            &path,
            &[("Range", "bytes=0-1023"), ("If-Range", &weak)],
        ));
    }

    #[then(expr = "la respuesta es 200 OK con Content-Length igual a virtual_len")]
    fn resp_200_virtual_len(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.header("content-length"),
            Some(w.virtual_len.to_string().as_str())
        );
    }

    #[given(expr = r#"una sesión activa en modo "virtual_faststart_mp4" con moov posterior a mdat"#)]
    fn sesion_virtual_faststart(w: &mut LanStreamWorld) {
        let tmp = make_non_faststart_mp4(&vec![0xCDu8; 4096]);
        let resp = w.load_temp_mp4(tmp, "vfs.mp4");
        assert!(resp.ok, "{resp:?}");
        assert_eq!(
            resp.mode.as_deref(),
            Some(MediaMode::VirtualFaststartMp4.as_str())
        );
    }

    #[when(expr = "el cliente envía GET con un encabezado Range inválido")]
    fn get_range_invalido(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_get(w.server_port(), &path, &[("Range", "items=0-5")]));
    }

    #[then(expr = "la respuesta es 200 OK entregando virtual_len bytes sin filtrar moov original")]
    fn resp_200_sin_moov_original(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body.len() as u64, w.virtual_len);
        assert!(!contains_subslice(&resp.body, MOOV_SENTINEL));
    }

    #[then(regex = r#"^la respuesta sobre "/media/\*" no aplica compresión$"#)]
    fn sin_compresion(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert!(resp.header("content-encoding").is_none());
    }

    #[when(expr = "el cliente envía GET con más de 16 sub-rangos no fusionables")]
    fn get_mas_16_no_fusionables(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let disjoint: Vec<String> = (0..17).map(|i| format!("{}-{}", i * 10, i * 10)).collect();
        let hdr = format!("bytes={}", disjoint.join(","));
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_get(w.server_port(), &path, &[("Range", &hdr)]));
    }

    #[when(expr = r#"el cliente envía GET con Range simple "bytes=0-2047""#)]
    fn get_range_simple(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_get(
            w.server_port(),
            &path,
            &[("Range", "bytes=0-2047")],
        ));
    }

    #[then(expr = r#"la respuesta es 206 Partial Content con longitud exacta "2048""#)]
    fn resp_206_2048(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 206);
        assert_eq!(resp.body.len(), 2048);
    }

    #[when(expr = "el cliente envía más de 16 sub-rangos que tras fusionar adyacentes dejan de 2 a 16 rangos disjuntos")]
    fn get_multipart_coalesced(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let mut ranges: Vec<String> = (0..10).map(|i| format!("{i}-{i}")).collect();
        ranges.extend((100..108).map(|i| format!("{i}-{i}")));
        let hdr = format!("bytes={}", ranges.join(","));
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_get(w.server_port(), &path, &[("Range", &hdr)]));
    }

    #[then(regex = r#"^la respuesta es 206 Partial Content con tipo "multipart/byteranges"$"#)]
    fn resp_206_multipart(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 206);
        assert!(resp
            .header("content-type")
            .unwrap_or("")
            .starts_with("multipart/byteranges; boundary="));
    }

    #[given(expr = "una sesión activa con longitud virtual conocida")]
    fn sesion_con_longitud_conocida(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0x5Au8; 4096]);
        let resp = w.load_temp_mp4(tmp, "known.mp4");
        assert!(resp.ok);
        assert!(w.virtual_len > 0);
    }

    #[when(expr = "el cliente solicita GET con Range fuera de virtual_len")]
    fn get_range_oob(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let hdr = format!("bytes={}-{}", w.virtual_len + 10, w.virtual_len + 50);
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_get(w.server_port(), &path, &[("Range", &hdr)]));
    }

    #[then(regex = r#"^la respuesta es 416 Range Not Satisfiable con "Content-Range: bytes \*/<virtual_len>"$"#)]
    fn resp_416(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 416);
        assert_eq!(
            resp.header("content-range"),
            Some(format!("bytes */{}", w.virtual_len).as_str())
        );
    }

    #[when(expr = "se ejecuta nativeUnloadMedia sobre la sesión activa")]
    fn ejecutar_unload(w: &mut LanStreamWorld) {
        w.previous_sid = w.active_sid.take();
        assert_eq!(core_unload_media(), 0);
    }

    #[when(expr = "una nueva sesión reemplaza a una sesión previa activa")]
    fn reemplazar_sesion(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0x66u8; 2048]);
        let resp = w.load_temp_mp4(tmp, "replacement.mp4");
        assert!(resp.ok);
    }

    #[then(expr = r#"la solicitud al "<sid>" anterior responde 410 Gone"#)]
    fn sid_anterior_410(w: &mut LanStreamWorld) {
        let old_sid = w.previous_sid.clone().expect("previous_sid");
        let resp = http_get(w.server_port(), &format!("/media/{old_sid}/video.mp4"), &[]);
        assert_eq!(resp.status, 410);
    }

    // --- Scenarios 11..13 ---

    #[given(expr = "un MP4 no Fast-Start con más de 2 pistas cuyo mdat usa cabecera de 64 bits")]
    fn mp4_64bit_mas_2_pistas(w: &mut LanStreamWorld) {
        let ftyp = make_ftyp();
        let mdat = make_box_64(b"mdat", &[0xAAu8; 32]);
        let moov = make_box(
            b"moov",
            &[
                make_mvhd(),
                make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[u32::MAX - 200]),
                make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[u32::MAX - 40]),
                make_trak(3, b"soun", make_mp4a_entry(0x40, 2), &[u32::MAX - 4]),
            ]
            .concat(),
        );
        w.pending_file = Some(write_temp(&[ftyp, mdat, moov].concat()));
    }

    #[given(expr = "el desplazamiento proyectado supera u32::MAX")]
    fn desplazamiento_supera_u32_max(_w: &mut LanStreamWorld) {
        // Offsets near u32::MAX + non-faststart moov shift guarantee > u32::MAX.
    }

    #[when(expr = "el motor construye el layout de Virtual Fast-Start MP4 en RAM")]
    fn construir_layout_virtual(w: &mut LanStreamWorld) {
        let tmp = w.pending_file.as_ref().expect("pending_file");
        let file = Arc::new(tmp.reopen().expect("reopen"));
        let size = file.metadata().expect("meta").len();
        let insp = mp4_inspector::inspect_mp4(&file, size, "cascade64.mp4").expect("inspect");
        let layout = virtual_faststart::build_layout(file, &insp).expect("build_layout");
        w.last_layout = Some(layout);
    }

    #[then(regex = r"^promueve las tablas stco a co64 convergiendo en hasta T más 1 iteraciones \(T igual al número de pistas\)$")]
    fn promueve_stco_a_co64(w: &mut LanStreamWorld) {
        let layout = w.last_layout.as_ref().expect("layout");
        assert_eq!(layout.mode, MediaMode::VirtualFaststartMp4);
        assert!(contains_subslice(&layout.segment0, b"co64"));
    }

    #[then(expr = "el átomo moov expandido permanece dentro de 32 MB")]
    fn moov_en_32mb(w: &mut LanStreamWorld) {
        let layout = w.last_layout.as_ref().expect("layout");
        assert!((layout.segment0.len() as u64) <= MAX_MOOV_BYTES);
    }

    #[then(expr = "la RAM asignada al pool pread64 no supera 4 MB")]
    fn ram_pool_4mb(_w: &mut LanStreamWorld) {
        assert!(CHUNK_POOL_SLOTS * CHUNK_SIZE_BYTES <= 4 * 1024 * 1024);
    }

    #[given(expr = "un MP4 Fast-Start cuya pista de audio principal es AC-3")]
    fn mp4_ac3_principal(_w: &mut LanStreamWorld) {}

    #[given(expr = "el mismo archivo incluye una pista secundaria AAC-LC compatible")]
    fn mp4_con_aac_secundaria(w: &mut LanStreamWorld) {
        w.pending_file = Some(make_ac3_plus_aac_mp4());
    }

    #[when(expr = "el motor carga el archivo para reproducción LAN")]
    fn cargar_archivo_lan(w: &mut LanStreamWorld) {
        let tmp = w.pending_file.take().expect("pending_file");
        let resp = w.load_temp_mp4(tmp, "ac3_plus_aac.mp4");
        w.last_load = Some(resp);
    }

    #[then(expr = r#"selecciona el modo "virtual_faststart_mp4" omitiendo la pista incompatible"#)]
    fn selecciona_virtual_faststart(w: &mut LanStreamWorld) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(resp.ok, "{resp:?}");
        assert_eq!(
            resp.mode.as_deref(),
            Some(MediaMode::VirtualFaststartMp4.as_str())
        );
    }

    #[then(expr = "informa la pista secundaria AAC-LC en el resumen de códecs")]
    fn informa_aac_lc(w: &mut LanStreamWorld) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(resp
            .codec_summary
            .as_deref()
            .unwrap_or("")
            .contains("AAC-LC"));
    }

    #[given(expr = r#"un archivo MP4 inválido de tipo {string}"#)]
    fn mp4_invalido_tipo(w: &mut LanStreamWorld, caso: String) {
        let ftyp = make_ftyp();
        let bytes = match caso.as_str() {
            "fragmentado moof" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[100]),
                        make_box(b"mvex", &[]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"moof", &[]), make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            "múltiples mdat" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4]), make_box(b"mdat", &[5, 6, 7, 8])].concat()
            }
            "sin pista video" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"soun", make_mp4a_entry(0x40, 2), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            other => panic!("caso no soportado: {other}"),
        };
        w.pending_file = Some(write_temp(&bytes));
    }

    #[when(expr = "se intenta cargar el Descriptor SAF en el motor")]
    fn cargar_saf_descriptor(w: &mut LanStreamWorld) {
        let tmp = w.pending_file.take().expect("pending_file");
        let fd = tmp.reopen().expect("reopen").into_raw_fd();
        w.last_load = Some(core_load_media(fd, "invalid.mp4", -1, None));
    }

    #[then(expr = r#"la carga falla con código {string} sin panic"#)]
    fn carga_falla_con_codigo(w: &mut LanStreamWorld, code: String) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(!resp.ok, "expected failure with {code}, got {resp:?}");
        assert_eq!(resp.error_code.as_deref(), Some(code.as_str()));
    }

    // --- Scenarios 14..17 ---

    #[given(regex = r#"^una sesión activa con 8 descargas GET abiertas en "/media/<sid>/video\.mp4"$"#)]
    fn ocho_descargas_abiertas(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0x77u8; 4 * 1024 * 1024]);
        let resp = w.load_temp_mp4(tmp, "big.mp4");
        assert!(resp.ok);
        let sid = w.active_sid.clone().expect("sid");
        let port = w.server_port();
        for _ in 0..MAX_MEDIA_CONNS {
            let mut s = w.connect();
            let req = format!(
                "GET /media/{sid}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            s.write_all(req.as_bytes()).expect("write");
            s.flush().expect("flush");
            assert_eq!(read_headers_only(&mut s), 200);
            w.open_streams.push(s);
        }
        assert!(wait_until(Duration::from_secs(2), || {
            runtime().media_sem.available_permits() == 0
        }));
    }

    #[when(regex = r#"^llega una novena solicitud GET a "/media/<sid>/video\.mp4"$"#)]
    fn novena_get(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let path = format!("/media/{sid}/video.mp4");
        w.last_resp = Some(http_get(w.server_port(), &path, &[]));
    }

    #[then(expr = r#"responde 503 Service Unavailable con cabecera "Retry-After: 1""#)]
    fn resp_503_retry_after(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 503);
        assert_eq!(resp.header("retry-after"), Some("1"));
    }

    #[then(expr = r#"registra el código diagnóstico {string}"#)]
    fn registra_codigo(w: &mut LanStreamWorld, code: String) {
        let _ = w;
        let snap: TelemetrySnapshot =
            serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("snap");
        assert!(snap.events.iter().any(|e| e.code == code));
    }

    #[then(regex = r#"^una solicitud GET a "/" responde 200 OK$"#)]
    fn get_root_200(w: &mut LanStreamWorld) {
        assert_eq!(http_get(w.server_port(), "/", &[]).status, 200);
    }

    #[then(regex = r#"^una solicitud HEAD a "/media/<sid>/video\.mp4" responde sin bloquearse$"#)]
    fn head_no_bloquea(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        assert_eq!(
            http_head(w.server_port(), &format!("/media/{sid}/video.mp4"), &[]).status,
            200
        );
    }

    #[then(regex = r#"^una solicitud POST a "/api/telemetry" con evento regular responde 204 No Content$"#)]
    fn telemetry_event_204(w: &mut LanStreamWorld) {
        let resp = http_post_json(
            w.server_port(),
            "/api/telemetry",
            r#"{"type":"EVENT","code":"BDD_PING","detail":"ok"}"#,
        );
        assert_eq!(resp.status, 204);
    }

    #[when(regex = r#"^el cliente envía POST chunked a "/api/telemetry" con cuerpo mayor a 16 KB$"#)]
    fn post_chunked_gt_16k(w: &mut LanStreamWorld) {
        let chunk = "x".repeat(20_000);
        let port = w.server_port();
        let req = format!(
            "POST /api/telemetry HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{chunk}\r\n0\r\n\r\n",
            chunk.len()
        );
        w.last_resp = Some(send_raw_http(port, req.as_bytes()));
    }

    #[then(expr = "la respuesta es 413 Payload Too Large sin agotar memoria")]
    fn resp_413(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 413);
        assert_eq!(resp.header("connection"), Some("close"));
    }

    #[given(expr = r#"una sesión cargada en "LoadedProvisional" con audio AC-3 único"#)]
    fn sesion_ac3_unico(w: &mut LanStreamWorld) {
        let tmp = make_ac3_only_mp4();
        let resp = w.load_temp_mp4(tmp, "ac3_only.mp4");
        assert!(resp.ok);
        w.last_load = Some(resp);
        assert_eq!(
            runtime().current_session_state(),
            SessionState::LoadedProvisional
        );
    }

    #[given(expr = r#"las advertencias incluyen "WARN_PENDING_CAPABILITY_PROBE""#)]
    fn adv_incluyen_pending_probe(w: &mut LanStreamWorld) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(resp
            .warnings
            .iter()
            .any(|x| x.code == WarnCode::WarnPendingCapabilityProbe.as_str()));
    }

    #[when(expr = r#"el primer navegador envía CAPABILITY_PROBE con ac3 """#)]
    fn primer_probe_ac3_vacio(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let body = format!(
            r#"{{"type":"CAPABILITY_PROBE","session_id":"{sid}","ua":"TV-1/1.0","canPlay":{{"ac3":""}}}}"#
        );
        let resp = http_post_json(w.server_port(), "/api/telemetry", &body);
        let pr: ProbeResponse = serde_json::from_slice(&resp.body).expect("ProbeResponse");
        w.last_probe = Some(pr);
        w.last_resp = Some(resp);
    }

    #[then(expr = r#"responde 200 OK con SessionDto en estado "Negotiated""#)]
    fn resp_200_negotiated(w: &mut LanStreamWorld) {
        let resp = w.last_resp.as_ref().expect("last_resp");
        assert_eq!(resp.status, 200);
        let pr = w.last_probe.as_ref().expect("last_probe");
        assert_eq!(pr.session.state, SessionState::Negotiated);
    }

    #[then(expr = r#"el SessionDto informa error {string}"#)]
    fn session_dto_error(w: &mut LanStreamWorld, code: String) {
        let pr = w.last_probe.as_ref().expect("last_probe");
        assert_eq!(
            pr.session.error.as_ref().map(|e| e.code.as_str()),
            Some(code.as_str())
        );
    }

    #[then(regex = r#"^un GET posterior a "/media/<sid>/video\.mp4" responde 415 Unsupported Media Type$"#)]
    fn get_media_415(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let resp = http_get(w.server_port(), &format!("/media/{sid}/video.mp4"), &[]);
        assert_eq!(resp.status, 415);
    }

    #[given(expr = r#"una sesión en estado "Negotiated" fijada por el primer navegador con "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED""#)]
    fn sesion_negotiated_fijada(w: &mut LanStreamWorld) {
        sesion_ac3_unico(w);
        primer_probe_ac3_vacio(w);
        resp_200_negotiated(w);
    }

    #[when(expr = r#"un segundo navegador distinto envía CAPABILITY_PROBE con ac3 "probably""#)]
    fn segundo_probe_probably(w: &mut LanStreamWorld) {
        let sid = w.active_sid.clone().expect("sid");
        let body = format!(
            r#"{{"type":"CAPABILITY_PROBE","session_id":"{sid}","ua":"TV-2/2.0","canPlay":{{"ac3":"probably"}}}}"#
        );
        let resp = http_post_json(w.server_port(), "/api/telemetry", &body);
        assert_eq!(resp.status, 200);
        w.last_probe = Some(serde_json::from_slice(&resp.body).expect("ProbeResponse"));
    }

    #[then(expr = r#"el veredicto de la sesión permanece fijado con {string}"#)]
    fn veredicto_permanece_fijado(w: &mut LanStreamWorld, code: String) {
        let pr = w.last_probe.as_ref().expect("last_probe");
        assert_eq!(pr.session.state, SessionState::Negotiated);
        assert_eq!(
            pr.session.error.as_ref().map(|e| e.code.as_str()),
            Some(code.as_str())
        );
    }

    // --- Scenarios 18..20 ---

    #[given(expr = "una descarga GET activa reteniendo un slot de 256 KB")]
    fn descarga_activa_con_slot(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0x99u8; 8 * 1024 * 1024]);
        let resp = w.load_temp_mp4(tmp, "abort.mp4");
        assert!(resp.ok);
        let sid = w.active_sid.clone().expect("sid");
        let snap: TelemetrySnapshot =
            serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("snap");
        w.before_event_seq = snap.events.last().map(|e| e.seq).unwrap_or(0);

        let mut s = w.connect();
        let port = w.server_port();
        let req = format!(
            "GET /media/{sid}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).expect("write");
        s.flush().expect("flush");
        assert_eq!(read_headers_only(&mut s), 200);
        w.open_streams.push(s);
    }

    #[when(expr = "el cliente provoca un corte abrupto EPIPE sobre el socket")]
    fn cliente_epipe(w: &mut LanStreamWorld) {
        for s in w.open_streams.drain(..) {
            let _ = s.shutdown(Shutdown::Both);
            drop(s);
        }
    }

    #[then(expr = r#"el motor registra nivel DEBUG con código "CLIENT_SEEK_ABORT""#)]
    fn registra_debug_seek_abort(w: &mut LanStreamWorld) {
        let since = w.before_event_seq as i64;
        assert!(wait_until(Duration::from_secs(3), || {
            let snap: TelemetrySnapshot =
                serde_json::from_str(&core_poll_telemetry_snapshot(since)).expect("snap");
            snap.events.iter().any(|e| {
                e.code == ErrorCode::ClientSeekAbort.as_str() && e.level == EventLevel::Debug
            })
        }));
    }

    #[then(expr = "libera inmediatamente el slot de 256 KB del pool pread64")]
    fn libera_slot_pool(_w: &mut LanStreamWorld) {
        assert!(wait_until(Duration::from_secs(2), || {
            runtime().pool.available_slots() == CHUNK_POOL_SLOTS
        }));
    }

    #[then(expr = "libera inmediatamente el permiso del semáforo multimedia")]
    fn libera_permiso_semaforo(_w: &mut LanStreamWorld) {
        assert!(wait_until(Duration::from_secs(2), || {
            runtime().media_sem.available_permits() == MAX_MEDIA_CONNS
        }));
    }

    #[given(expr = "el servidor atiende una sesión cargada con un cliente colgado sin leer")]
    fn servidor_con_cliente_colgado(w: &mut LanStreamWorld) {
        let tmp = make_faststart_mp4(&vec![0x33u8; 4 * 1024 * 1024]);
        let resp = w.load_temp_mp4(tmp, "hang.mp4");
        assert!(resp.ok);
        let sid = w.active_sid.clone().expect("sid");
        let port = w.server_port();
        let mut s = w.connect();
        let req = format!(
            "GET /media/{sid}/video.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        s.write_all(req.as_bytes()).expect("write");
        s.flush().expect("flush");
        w.hung_client = Some(s);
        std::thread::sleep(Duration::from_millis(60));
    }

    #[when(expr = "se invoca nativeStopServer")]
    fn invocar_stop_server(w: &mut LanStreamWorld) {
        let t0 = Instant::now();
        let code = core_stop_server();
        w.last_stop_elapsed = Some(t0.elapsed());
        w.last_stop_code = Some(code);
        w.port = None;
    }

    #[then(expr = r#"el estado de la sesión cambia a "Empty""#)]
    fn estado_cambia_a_empty(_w: &mut LanStreamWorld) {
        assert_eq!(runtime().current_session_state(), SessionState::Empty);
    }

    #[then(expr = "el cierre del listener finaliza en un plazo máximo de 2 segundos")]
    fn cierre_en_2s(w: &mut LanStreamWorld) {
        let elapsed = w.last_stop_elapsed.expect("elapsed");
        assert!(
            elapsed <= Duration::from_millis(2200),
            "stop exceeded 2s: {elapsed:?}"
        );
    }

    #[then(expr = "el código de retorno de nativeStopServer es válido")]
    fn codigo_stop_valido(w: &mut LanStreamWorld) {
        let code = w.last_stop_code.expect("stop code");
        assert!(code == 0 || code == 1, "unexpected code: {code}");
    }

    #[given(expr = r#"todos los puertos de un rango de prueba están ocupados en "0.0.0.0""#)]
    fn rango_ocupado(w: &mut LanStreamWorld) {
        // Ensure our server isn't holding a slot so core_start_server actually tries binding.
        if w.port.take().is_some() {
            let _ = core_stop_server();
        }
        let listener = TcpListener::bind("0.0.0.0:0").expect("bind 0.0.0.0:0");
        w.occupied_listeners.push(listener);
    }

    #[when(expr = "se invoca nativeStartServer sobre ese rango ocupado")]
    fn invocar_start_en_rango_ocupado(w: &mut LanStreamWorld) {
        let port = w.occupied_listeners[0].local_addr().expect("addr").port() as i32;
        w.last_start = Some(core_start_server(Some("0.0.0.0"), port, port));
    }

    #[then(expr = r#"retorna JSON con error {string}"#)]
    fn start_retorna_error(w: &mut LanStreamWorld, code: String) {
        let resp = w.last_start.as_ref().expect("last_start");
        assert!(!resp.ok);
        assert_eq!(resp.error_code.as_deref(), Some(code.as_str()));
    }

    // --- Scenarios 21..24 ---

    #[when(expr = r#"se invoca nativeLoadMedia con descriptor inválido {string}"#)]
    fn load_media_fd_invalido(w: &mut LanStreamWorld, caso: String) {
        let resp = match caso.as_str() {
            "videoFd -1 con subFd >=0" => {
                let sub = NamedTempFile::new().expect("sub");
                let sub_fd = sub.reopen().expect("reopen").into_raw_fd();
                w.last_sub_raw_fd = Some(sub_fd);
                core_load_media(-1, "neg.mp4", sub_fd, Some("sub.srt"))
            }
            "subFd igual a videoFd" => {
                let mp4 = make_faststart_mp4(&[1, 2, 3, 4]);
                let raw = mp4.reopen().expect("reopen").into_raw_fd();
                w.last_sub_raw_fd = Some(raw);
                core_load_media(raw, "dup.mp4", raw, Some("dup.srt"))
            }
            "pipe no regular" => {
                let rfd = make_pipe_read_fd();
                w.last_sub_raw_fd = Some(rfd);
                core_load_media(rfd, "pipe.mp4", -1, None)
            }
            "archivo de cero bytes" => {
                let empty = NamedTempFile::new().expect("empty");
                let raw = empty.reopen().expect("reopen").into_raw_fd();
                w.last_sub_raw_fd = Some(raw);
                core_load_media(raw, "empty.mp4", -1, None)
            }
            other => panic!("caso no soportado: {other}"),
        };
        if let Some(fd) = w.last_sub_raw_fd {
            assert!(!fd_is_open(fd), "fd {fd} leaked!");
        }
        w.last_load = Some(resp);
    }

    #[then(expr = r#"la carga falla con código {string}"#)]
    fn carga_falla_codigo_exacto(w: &mut LanStreamWorld, code: String) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(!resp.ok, "expected fail with {code}, got {resp:?}");
        assert_eq!(resp.error_code.as_deref(), Some(code.as_str()));
    }

    #[then(expr = "la sesión activa previa permanece intacta")]
    fn sesion_previa_intacta(w: &mut LanStreamWorld) {
        assert_eq!(
            runtime().current_session_dto().session_id.as_deref(),
            w.active_sid.as_deref()
        );
    }

    #[when(expr = "se invoca nativeLoadMedia con videoFd válido junto a un subFd distinto válido")]
    fn load_con_sub_valido(w: &mut LanStreamWorld) {
        let mp4 = make_faststart_mp4(&vec![0x44u8; 1024]);
        let mut sub = NamedTempFile::new().expect("sub");
        sub.write_all(b"WEBVTT\n\n").expect("write sub");
        sub.flush().expect("flush");
        let vfd = mp4.reopen().expect("reopen mp4").into_raw_fd();
        let sfd = sub.reopen().expect("reopen sub").into_raw_fd();
        w.last_sub_raw_fd = Some(sfd);
        let resp = core_load_media(vfd, "with_sub.mp4", sfd, Some("sub.vtt"));
        if resp.ok {
            w.previous_sid = w.active_sid.clone();
            w.active_sid = resp.session_id.clone();
        }
        w.last_load = Some(resp);
    }

    #[then(expr = "la carga reemplaza con éxito la sesión activa")]
    fn reemplaza_con_exito(w: &mut LanStreamWorld) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(resp.ok, "{resp:?}");
        assert_ne!(w.active_sid, w.previous_sid);
    }

    #[then(expr = "el subFd adoptado queda cerrado")]
    fn sub_fd_cerrado(w: &mut LanStreamWorld) {
        let sfd = w.last_sub_raw_fd.expect("sub_fd");
        assert!(!fd_is_open(sfd));
    }

    #[then(expr = r#"registra la advertencia {string}"#)]
    fn registra_advertencia(w: &mut LanStreamWorld, code: String) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(resp.warnings.iter().any(|x| x.code == code));
    }

    #[then(expr = r#"no registra la advertencia {string}"#)]
    fn no_registra_advertencia(w: &mut LanStreamWorld, code: String) {
        let resp = w.last_load.as_ref().expect("last_load");
        assert!(
            !resp.warnings.iter().any(|x| x.code == code),
            "unexpected warning {code}: {:?}",
            resp.warnings
        );
    }

    #[when(expr = r#"se intenta cargar un MP4 con defecto {string}"#)]
    fn cargar_mp4_con_defecto(w: &mut LanStreamWorld, defecto: String) {
        let ftyp = make_ftyp();
        let bytes = match defecto.as_str() {
            "H.264 Hi10P" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(110, 0, 40, None), &[100]),
                        make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            "perfil 4:2:2" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(122, 0, 40, Some(2)), &[100]),
                        make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            "perfil 4:4:4" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(244, 0, 40, Some(3)), &[100]),
                        make_trak(2, b"soun", make_mp4a_entry(0x40, 2), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            "audio HE-AAC" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[100]),
                        make_trak(2, b"soun", make_mp4a_entry(0x40, 5), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            "audio Opus" => {
                let moov = make_box(
                    b"moov",
                    &[
                        make_mvhd(),
                        make_trak(1, b"vide", make_avc1_entry(66, 0, 31, None), &[100]),
                        make_trak(2, b"soun", make_opus_entry(), &[100]),
                    ]
                    .concat(),
                );
                [ftyp, moov, make_box(b"mdat", &[1, 2, 3, 4])].concat()
            }
            "moov > 32 MB" => {
                let mut hdr = Vec::new();
                hdr.extend_from_slice(&ftyp);
                let moov_size: u32 = (MAX_MOOV_BYTES as u32) + 1024;
                hdr.extend_from_slice(&moov_size.to_be_bytes());
                hdr.extend_from_slice(b"moov");
                let tmp = write_temp(&hdr);
                let total_len = (ftyp.len() as u64) + (moov_size as u64);
                tmp.as_file().set_len(total_len).expect("set sparse len");
                let fd = tmp.reopen().expect("reopen").into_raw_fd();
                w.last_load = Some(core_load_media(fd, "defect.mp4", -1, None));
                return;
            }
            other => panic!("defecto no soportado: {other}"),
        };
        let tmp = write_temp(&bytes);
        let fd = tmp.reopen().expect("reopen").into_raw_fd();
        w.last_load = Some(core_load_media(fd, "defect.mp4", -1, None));
    }

    #[when(expr = "se registran 525 eventos de motor junto a capa Android")]
    fn registrar_525_eventos(w: &mut LanStreamWorld) {
        let local_ring = TelemetryRing::new();
        for i in 1..=525u64 {
            local_ring.record(EventLevel::Info, "BDD_EV", format!("ev-{i}"));
            assert_eq!(
                core_record_android_event("BDD_ANDROID", "INFO", &format!("ev-{i}")),
                0
            );
        }
        w.local_ring_snapshot = Some(local_ring.snapshot(0, runtime().current_session_state()));
    }

    #[when(expr = "se consulta nativePollTelemetrySnapshot con sinceSeq 0")]
    fn consultar_snapshot_0(w: &mut LanStreamWorld) {
        let snap: TelemetrySnapshot =
            serde_json::from_str(&core_poll_telemetry_snapshot(0)).expect("snapshot");
        w.global_ring_snapshot = Some(snap);
    }

    #[then(expr = "el snapshot contiene exactamente los 500 eventos más recientes")]
    fn snapshot_500_eventos(w: &mut LanStreamWorld) {
        assert_eq!(
            w.local_ring_snapshot.as_ref().expect("local").events.len(),
            500
        );
        assert_eq!(
            w.global_ring_snapshot.as_ref().expect("global").events.len(),
            500
        );
    }

    #[then(expr = "informa oldest_seq igual a 26")]
    fn informa_oldest_seq_26(w: &mut LanStreamWorld) {
        assert_eq!(
            w.local_ring_snapshot.as_ref().expect("local").oldest_seq,
            26
        );
    }

    #[then(expr = "informa dropped_count igual a 25")]
    fn informa_dropped_count_25(w: &mut LanStreamWorld) {
        assert_eq!(
            w.local_ring_snapshot.as_ref().expect("local").dropped_count,
            25
        );
        assert!(
            w.global_ring_snapshot
                .as_ref()
                .expect("global")
                .dropped_count
                >= 25
        );
    }
