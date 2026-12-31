use std::fmt::Write as _;
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, RawQuery};
use axum::http::header::{
    ACCEPT_RANGES, ALLOW, CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE,
    ETAG, IF_RANGE, PRAGMA, RANGE, RETRY_AFTER, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::routing::any;
use axum::Router;
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::{Body as HttpBody, Frame};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use socket2::{Domain, Protocol, Socket, SockRef, TcpKeepalive, Type};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, OwnedSemaphorePermit};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Sleep;
use tokio_util::sync::CancellationToken;

use crate::saf_io::pread_into_pooled;
use crate::telemetry_ring::TelemetryRing;
use crate::types::{
    CanPlayDto, ErrorCode, ErrorDto, EventLevel, MediaErrorInfo, MediaMode, ProbeResponse,
    ServerControlPort, SessionState, StartServerResponse, TelemetryRequest, VirtualFileLayout,
    WarnCode, HLS_REMUX_QUEUE_TIMEOUT_SECS, INDEX_SESSION_PLACEHOLDER, MAX_TELEMETRY_BODY_BYTES,
};
use crate::EngineRuntime;

const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_PROGRESS_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_DEADLINE: Duration = Duration::from_secs(2);
const INNER_DRAIN_DEADLINE: Duration = Duration::from_millis(1900);
const CONN_SHUTDOWN_GRACE: Duration = Duration::from_millis(250);
const MAX_MULTIPART_RANGES: usize = 16;

struct ServerHandle {
    cancel: CancellationToken,
    timed_out: Arc<AtomicBool>,
    server_task: JoinHandle<()>,
    bound_port: u16,
}

pub struct HttpServerController {
    state: Mutex<Option<ServerHandle>>,
}

impl HttpServerController {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(None),
        }
    }
}

impl Default for HttpServerController {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerControlPort for HttpServerController {
    fn start_server(
        &self,
        bind_addr: Option<&str>,
        port_start: u16,
        port_end: u16,
    ) -> StartServerResponse {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.as_ref() {
            return StartServerResponse::ok(existing.bound_port);
        }

        if port_start == 0 || port_start > port_end {
            return StartServerResponse::err(
                ErrorCode::ErrInternal,
                format!("invalid port range {port_start}..={port_end}"),
            );
        }

        let ip_str = match bind_addr {
            Some(s) if !s.is_empty() => s,
            _ => "0.0.0.0",
        };
        let ip: IpAddr = match ip_str.parse() {
            Ok(ip) => ip,
            Err(e) => {
                return StartServerResponse::err(
                    ErrorCode::ErrInternal,
                    format!("invalid bind address '{ip_str}': {e}"),
                );
            }
        };

        let rt = crate::runtime();
        let _rt_guard = rt.tokio_rt.enter();

        let mut bound: Option<(TcpListener, u16)> = None;
        for port in port_start..=port_end {
            let addr = SocketAddr::new(ip, port);
            if let Ok(listener) = bind_tcp_listener(addr) {
                bound = Some((listener, port));
                break;
            }
        }

        let Some((listener, bound_port)) = bound else {
            return StartServerResponse::err(
                ErrorCode::ErrHttpPortExhausted,
                format!("all ports {port_start}..={port_end} exhausted on {ip_str}"),
            );
        };

        let cancel = CancellationToken::new();
        let timed_out = Arc::new(AtomicBool::new(false));
        let router = build_router(rt);

        let task_cancel = cancel.clone();
        let task_timed_out = Arc::clone(&timed_out);
        let server_task = rt.tokio_rt.spawn(async move {
            run_accept_loop(listener, router, rt, task_cancel, task_timed_out).await;
        });

        *guard = Some(ServerHandle {
            cancel,
            timed_out,
            server_task,
            bound_port,
        });

        StartServerResponse::ok(bound_port)
    }

    fn stop_server(&self) -> i32 {
        let handle = self.state.lock().unwrap_or_else(|e| e.into_inner()).take();
        let rt = crate::runtime();

        // Always unload active session and clear latest_probe without acquiring lifecycle_mu
        // (callers such as core_stop_server may already hold lifecycle_mu).
        {
            let mut session = rt.session.write().unwrap_or_else(|e| e.into_inner());
            *session = None;
        }
        rt.telemetry.clear_latest_probe();

        let Some(handle) = handle else {
            return 0;
        };

        handle.cancel.cancel();

        let timed_out_flag = Arc::clone(&handle.timed_out);
        let mut server_task = handle.server_task;

        let wait_fut = async move {
            match tokio::time::timeout(STOP_DEADLINE, &mut server_task).await {
                Ok(_) => {
                    if timed_out_flag.load(Ordering::Relaxed) {
                        1
                    } else {
                        0
                    }
                }
                Err(_) => {
                    server_task.abort();
                    1
                }
            }
        };

        match tokio::runtime::Handle::try_current() {
            Ok(h) if matches!(h.runtime_flavor(), tokio::runtime::RuntimeFlavor::MultiThread) => {
                tokio::task::block_in_place(|| rt.tokio_rt.block_on(wait_fut))
            }
            _ => rt.tokio_rt.block_on(wait_fut),
        }
    }
}

fn bind_tcp_listener(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(128)?;
    let std_listener: std::net::TcpListener = socket.into();
    TcpListener::from_std(std_listener)
}

fn configure_keepalive(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(30))
        .with_interval(Duration::from_secs(10));
    let _ = SockRef::from(stream).set_tcp_keepalive(&keepalive);
}

async fn run_accept_loop(
    listener: TcpListener,
    router: Router,
    rt: &'static EngineRuntime,
    cancel: CancellationToken,
    timed_out: Arc<AtomicBool>,
) {
    let mut conns: JoinSet<()> = JoinSet::new();

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                break;
            }
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _peer)) => {
                        configure_keepalive(&stream);
                        let svc = TowerToHyperService::new(router.clone());
                        let conn_cancel = cancel.clone();
                        let telemetry = Arc::clone(&rt.telemetry);
                        conns.spawn(async move {
                            let io = TokioIo::new(WriteTimeoutStream::new(
                                stream,
                                WRITE_PROGRESS_TIMEOUT,
                                telemetry,
                            ));
                            let conn = http1::Builder::new()
                                .timer(TokioTimer::new())
                                .header_read_timeout(HEADER_READ_TIMEOUT)
                                .serve_connection(io, svc);
                            tokio::pin!(conn);
                            tokio::select! {
                                _ = &mut conn => {}
                                _ = conn_cancel.cancelled() => {
                                    conn.as_mut().graceful_shutdown();
                                    let _ = tokio::time::timeout(CONN_SHUTDOWN_GRACE, &mut conn).await;
                                }
                            }
                        });
                    }
                    Err(e) => {
                        rt.telemetry.record(
                            EventLevel::Warn,
                            ErrorCode::ErrInternal.as_str(),
                            format!("accept error: {e}"),
                        );
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }

    drop(listener);

    let drain = tokio::time::timeout(INNER_DRAIN_DEADLINE, async {
        while conns.join_next().await.is_some() {}
    })
    .await;

    if drain.is_err() {
        timed_out.store(true, Ordering::Relaxed);
        conns.abort_all();
    }
}

struct WriteTimeoutStream<S> {
    inner: S,
    timeout: Duration,
    sleep: Option<Pin<Box<Sleep>>>,
    telemetry: Arc<TelemetryRing>,
    timed_out: bool,
}

impl<S> WriteTimeoutStream<S> {
    fn new(inner: S, timeout: Duration, telemetry: Arc<TelemetryRing>) -> Self {
        Self {
            inner,
            timeout,
            sleep: None,
            telemetry,
            timed_out: false,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for WriteTimeoutStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for WriteTimeoutStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_write(cx, buf) {
            Poll::Ready(res) => {
                this.sleep = None;
                Poll::Ready(res)
            }
            Poll::Pending => {
                let sleep = this
                    .sleep
                    .get_or_insert_with(|| Box::pin(tokio::time::sleep(this.timeout)));
                match sleep.as_mut().poll(cx) {
                    Poll::Ready(()) => {
                        this.sleep = None;
                        if !this.timed_out {
                            this.timed_out = true;
                            this.telemetry.record(
                                EventLevel::Debug,
                                ErrorCode::ClientSeekAbort.as_str(),
                                "write_timeout_15s",
                            );
                        }
                        Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "write_timeout_15s",
                        )))
                    }
                    Poll::Pending => Poll::Pending,
                }
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

fn build_router(rt: &'static EngineRuntime) -> Router {
    Router::new()
        .route("/", any(move |method: Method| handle_index_any(rt, method)))
        .route(
            "/media/{sid}/video.mp4",
            any(
                move |method: Method, Path(sid): Path<String>, headers: HeaderMap| {
                    handle_media_any(rt, method, sid, headers)
                },
            ),
        )
        .route(
            "/media/{sid}/subs.json",
            any(move |method: Method, Path(sid): Path<String>| {
                handle_subs_json_any(rt, method, sid)
            }),
        )
        .route(
            "/media/{sid}/subs.vtt",
            any(
                move |method: Method, Path(sid): Path<String>, RawQuery(raw_query): RawQuery| {
                    handle_subs_vtt_any(rt, method, sid, raw_query)
                },
            ),
        )
        .route(
            "/media/{sid}/master.m3u8",
            any(move |method: Method, Path(sid): Path<String>| {
                handle_hls_master_any(rt, method, sid)
            }),
        )
        .route(
            "/media/{sid}/video.mkv",
            any(
                move |method: Method, Path(sid): Path<String>, headers: HeaderMap| {
                    handle_mkv_direct_any(rt, method, sid, headers)
                },
            ),
        )
        .route(
            "/media/{sid}/stream.mp4",
            any(
                move |method: Method, Path(sid): Path<String>, RawQuery(raw_query): RawQuery| {
                    handle_fmp4_stream_any(rt, method, sid, raw_query)
                },
            ),
        )
        .route(
            "/media/{sid}/{segment}",
            any(
                move |method: Method, Path((sid, segment)): Path<(String, String)>| {
                    handle_hls_segment_any(rt, method, sid, segment)
                },
            ),
        )
        .route(
            "/api/telemetry",
            any(move |method: Method, headers: HeaderMap, body: Body| {
                handle_telemetry_any(rt, method, headers, body)
            }),
        )
}

async fn handle_index_any(rt: &'static EngineRuntime, method: Method) -> Response {
    if method != Method::GET {
        return method_not_allowed("GET");
    }

    let dto = rt.current_session_dto();
    let json = serde_json::to_string(&dto).unwrap_or_else(|_| "null".to_string());
    let escaped = escape_json_for_html_script(&json);
    let html = crate::EMBEDDED_INDEX_HTML.replacen(INDEX_SESSION_PLACEHOLDER, &escaped, 1);

    let mut resp = Response::new(Body::from(html));
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    h.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

async fn handle_media_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
    headers: HeaderMap,
) -> Response {
    // Precedence: 410 Gone -> 415 Unsupported Media Type -> 405 Method Not Allowed
    // -> Range/If-Range (416 without semaphore) -> GET semaphore (503).
    let (layout_opt, state, error) = {
        let guard = rt.session.read().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_ref() else {
            return no_store_empty(StatusCode::GONE);
        };
        if active.state == SessionState::Empty || active.session_id != sid {
            return no_store_empty(StatusCode::GONE);
        }
        (
            active.mp4_layout().cloned(),
            active.state,
            active.error.clone(),
        )
    };

    if state == SessionState::Negotiated {
        if let Some(err) = error {
            return json_response(StatusCode::UNSUPPORTED_MEDIA_TYPE, &err, false);
        }
    }

    let is_head = if method == Method::GET {
        false
    } else if method == Method::HEAD {
        true
    } else {
        return method_not_allowed("GET, HEAD");
    };

    let Some(layout) = layout_opt else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    let total_len = layout.virtual_len;
    let etag = layout.etag(&sid);

    match evaluate_range_headers(&headers, total_len, &etag) {
        RangeDecision::NotSatisfiable => {
            let mut resp = no_store_empty(StatusCode::RANGE_NOT_SATISFIABLE);
            let h = resp.headers_mut();
            h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(v) = HeaderValue::from_str(&etag) {
                h.insert(ETAG, v);
            }
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
                h.insert(CONTENT_RANGE, v);
            }
            resp
        }
        RangeDecision::Full => {
            if is_head {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::OK;
                insert_common_media_headers(
                    resp.headers_mut(),
                    "video/mp4",
                    &etag,
                    total_len,
                );
                return resp;
            }
            let Ok(permit) = rt.media_sem.clone().try_acquire_owned() else {
                rt.telemetry.record(
                    EventLevel::Warn,
                    ErrorCode::ErrHttpMaxConns.as_str(),
                    "max concurrent media streams reached",
                );
                let mut resp = no_store_empty(StatusCode::SERVICE_UNAVAILABLE);
                resp.headers_mut()
                    .insert(RETRY_AFTER, HeaderValue::from_static("1"));
                return resp;
            };
            let full_range = ByteRange {
                start: 0,
                end: total_len.saturating_sub(1),
            };
            let body = spawn_range_stream(rt, layout, vec![full_range], None, permit);
            let mut resp = Response::new(body);
            *resp.status_mut() = StatusCode::OK;
            insert_common_media_headers(resp.headers_mut(), "video/mp4", &etag, total_len);
            resp
        }
        RangeDecision::Partial(ranges) => {
            if ranges.len() == 1 {
                let r = ranges[0];
                let content_range = format!("bytes {}-{}/{total_len}", r.start, r.end);
                if is_head {
                    let mut resp = Response::new(Body::empty());
                    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                    insert_common_media_headers(
                        resp.headers_mut(),
                        "video/mp4",
                        &etag,
                        r.len(),
                    );
                    if let Ok(v) = HeaderValue::from_str(&content_range) {
                        resp.headers_mut().insert(CONTENT_RANGE, v);
                    }
                    return resp;
                }
                let Ok(permit) = rt.media_sem.clone().try_acquire_owned() else {
                    rt.telemetry.record(
                        EventLevel::Warn,
                        ErrorCode::ErrHttpMaxConns.as_str(),
                        "max concurrent media streams reached",
                    );
                    let mut resp = no_store_empty(StatusCode::SERVICE_UNAVAILABLE);
                    resp.headers_mut()
                        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
                    return resp;
                };
                let body = spawn_range_stream(rt, layout, vec![r], None, permit);
                let mut resp = Response::new(body);
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                insert_common_media_headers(resp.headers_mut(), "video/mp4", &etag, r.len());
                if let Ok(v) = HeaderValue::from_str(&content_range) {
                    resp.headers_mut().insert(CONTENT_RANGE, v);
                }
                resp
            } else {
                let boundary = make_multipart_boundary();
                let content_type = format!("multipart/byteranges; boundary={boundary}");
                let content_len = multipart_content_length(&boundary, &ranges, total_len);
                if is_head {
                    let mut resp = Response::new(Body::empty());
                    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                    insert_common_media_headers(
                        resp.headers_mut(),
                        &content_type,
                        &etag,
                        content_len,
                    );
                    return resp;
                }
                let Ok(permit) = rt.media_sem.clone().try_acquire_owned() else {
                    rt.telemetry.record(
                        EventLevel::Warn,
                        ErrorCode::ErrHttpMaxConns.as_str(),
                        "max concurrent media streams reached",
                    );
                    let mut resp = no_store_empty(StatusCode::SERVICE_UNAVAILABLE);
                    resp.headers_mut()
                        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
                    return resp;
                };
                let body = spawn_range_stream(rt, layout, ranges, Some(boundary), permit);
                let mut resp = Response::new(body);
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                insert_common_media_headers(
                    resp.headers_mut(),
                    &content_type,
                    &etag,
                    content_len,
                );
                resp
            }
        }
    }
}

async fn handle_subs_json_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
) -> Response {
    let subtitles = {
        let guard = rt.session.read().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_ref() else {
            return no_store_empty(StatusCode::GONE);
        };
        if active.state == SessionState::Empty || active.session_id != sid {
            return no_store_empty(StatusCode::GONE);
        }
        active.subtitles.clone()
    };

    if method != Method::GET {
        return method_not_allowed("GET");
    }

    let Some(doc) = subtitles else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    let mut resp = Response::new(Body::from(doc.to_json_bytes().to_vec()));
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn handle_subs_vtt_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
    raw_query: Option<String>,
) -> Response {
    let subtitles = {
        let guard = rt.session.read().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_ref() else {
            return no_store_empty(StatusCode::GONE);
        };
        if active.state == SessionState::Empty || active.session_id != sid {
            return no_store_empty(StatusCode::GONE);
        }
        active.subtitles.clone()
    };

    if method != Method::GET {
        return method_not_allowed("GET");
    }

    let Some(doc) = subtitles else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    let offset_ms = parse_offset_ms_query(raw_query.as_deref());
    let mut resp = Response::new(Body::from(doc.to_vtt_bytes(offset_ms)));
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/vtt; charset=utf-8"),
    );
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

fn parse_offset_ms_query(raw_query: Option<&str>) -> i64 {
    let Some(q) = raw_query else {
        return 0;
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "offset_ms" {
                if let Ok(parsed) = v.trim().parse::<i64>() {
                    return parsed;
                }
            }
        }
    }
    0
}

fn parse_seek_time_query(raw_query: Option<&str>) -> f64 {
    let Some(q) = raw_query else {
        return 0.0;
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "t" {
                if let Ok(parsed) = v.trim().parse::<f64>() {
                    if parsed.is_finite() && parsed >= 0.0 {
                        return parsed;
                    }
                }
            }
        }
    }
    0.0
}

fn parse_hls_segment_name(segment: &str) -> Option<usize> {
    let rest = segment.strip_prefix("seg_")?;
    let num_str = rest.strip_suffix(".ts")?;
    if !is_ascii_digits(num_str) {
        return None;
    }
    num_str.parse::<usize>().ok()
}

fn lookup_mkv_session_checked(
    rt: &'static EngineRuntime,
    sid: &str,
    method: &Method,
) -> Result<(Option<Arc<crate::types::MkvSession>>, bool), Response> {
    let (mkv_opt, state, error) = {
        let guard = rt.session.read().unwrap_or_else(|e| e.into_inner());
        let Some(active) = guard.as_ref() else {
            return Err(no_store_empty(StatusCode::GONE));
        };
        if active.state == SessionState::Empty || active.session_id != sid {
            return Err(no_store_empty(StatusCode::GONE));
        }
        (
            active.mkv_session().cloned(),
            active.state,
            active.error.clone(),
        )
    };

    if state == SessionState::Negotiated {
        if let Some(err) = error {
            return Err(json_response(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                &err,
                false,
            ));
        }
    }

    let is_head = if *method == Method::GET {
        false
    } else if *method == Method::HEAD {
        true
    } else {
        return Err(method_not_allowed("GET, HEAD"));
    };

    Ok((mkv_opt, is_head))
}

async fn acquire_remux_and_media_permits(
    rt: &'static EngineRuntime,
) -> Result<(OwnedSemaphorePermit, OwnedSemaphorePermit), Response> {
    // Strict anti-deadlock order: acquire hls_remux_sem FIRST (10s timeout),
    // then media_sem via try_acquire_owned so video.mp4/video.mkv are never starved.
    let remux_fut = rt.hls_remux_sem.clone().acquire_owned();
    let remux_permit = match tokio::time::timeout(
        Duration::from_secs(HLS_REMUX_QUEUE_TIMEOUT_SECS),
        remux_fut,
    )
    .await
    {
        Ok(Ok(p)) => p,
        _ => {
            rt.telemetry.record(
                EventLevel::Warn,
                ErrorCode::ErrHttpMaxConns.as_str(),
                "hls remux queue timeout",
            );
            let err = ErrorDto::new(
                ErrorCode::ErrHttpMaxConns,
                "max concurrent HLS/fMP4 remux streams reached",
            );
            let mut resp = json_response(StatusCode::SERVICE_UNAVAILABLE, &err, false);
            resp.headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from_static("1"));
            return Err(resp);
        }
    };

    let media_permit = match rt.media_sem.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => {
            rt.telemetry.record(
                EventLevel::Warn,
                ErrorCode::ErrHttpMaxConns.as_str(),
                "max concurrent media streams reached",
            );
            let err = ErrorDto::new(
                ErrorCode::ErrHttpMaxConns,
                "max concurrent media streams reached",
            );
            let mut resp = json_response(StatusCode::SERVICE_UNAVAILABLE, &err, false);
            resp.headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from_static("1"));
            return Err(resp);
        }
    };

    Ok((remux_permit, media_permit))
}

async fn handle_hls_master_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
) -> Response {
    let (mkv_opt, is_head) = match lookup_mkv_session_checked(rt, &sid, &method) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let Some(mkv) = mkv_opt else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    if !mkv.has_cues {
        let err = ErrorDto::new(
            ErrorCode::ErrMediaMkvNoCues,
            "MKV container has no Cues index; virtual HLS playlist is unavailable",
        );
        return json_response(StatusCode::NOT_FOUND, &err, false);
    }

    let playlist = match crate::virtual_hls::render_master_m3u8(&sid, &mkv.segments) {
        Ok(p) => p,
        Err(err) => return json_response(StatusCode::NOT_FOUND, &err, false),
    };

    let len = playlist.len();
    let body = if is_head {
        Body::empty()
    } else {
        Body::from(playlist)
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.apple.mpegurl"),
    );
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
        h.insert(CONTENT_LENGTH, v);
    }
    resp
}

async fn handle_hls_segment_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
    segment: String,
) -> Response {
    let Some(seg_index) = parse_hls_segment_name(&segment) else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    let (mkv_opt, is_head) = match lookup_mkv_session_checked(rt, &sid, &method) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let Some(mkv) = mkv_opt else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    if !mkv.has_cues
        || !mkv
            .segments
            .iter()
            .any(|s| s.index as usize == seg_index)
    {
        return no_store_empty(StatusCode::NOT_FOUND);
    }

    if is_head {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::OK;
        let h = resp.headers_mut();
        h.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp2t"));
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    }

    let (remux_permit, media_permit) = match acquire_remux_and_media_permits(rt).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let telemetry = Arc::clone(&rt.telemetry);
    telemetry.active_media_conns.fetch_add(1, Ordering::Relaxed);
    let join_res = tokio::task::spawn_blocking(move || {
        let _remux_guard = remux_permit;
        let _media_guard = MediaConnGuard::new_already_counted(telemetry, media_permit);
        crate::virtual_hls::remux_hls_segment_ts(&mkv, seg_index)
    })
    .await;

    let remux_res = match join_res {
        Ok(r) => r,
        Err(join_err) => {
            let err = ErrorDto::new(
                ErrorCode::ErrInternal,
                format!("HLS remux task failed: {join_err}"),
            );
            rt.telemetry
                .record(EventLevel::Error, &err.code, &err.detail);
            return json_response(StatusCode::INTERNAL_SERVER_ERROR, &err, false);
        }
    };

    match remux_res {
        Ok(ts_bytes) => {
            let len = ts_bytes.len();
            let mut resp = Response::new(Body::from(ts_bytes));
            *resp.status_mut() = StatusCode::OK;
            let h = resp.headers_mut();
            h.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp2t"));
            h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
                h.insert(CONTENT_LENGTH, v);
            }
            resp
        }
        Err(err) => {
            rt.telemetry
                .record(EventLevel::Warn, &err.code, &err.detail);
            let status = if err.code == ErrorCode::ErrMediaMkvSegmentTooLarge.as_str() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            json_response(status, &err, false)
        }
    }
}

async fn handle_mkv_direct_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
    headers: HeaderMap,
) -> Response {
    let (mkv_opt, is_head) = match lookup_mkv_session_checked(rt, &sid, &method) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let Some(mkv) = mkv_opt else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    let layout = VirtualFileLayout {
        mode: MediaMode::DirectMkv,
        segment0: Bytes::new(),
        file: Arc::clone(&mkv.file),
        segment1_start: 0,
        segment1_end: mkv.file_size,
        virtual_len: mkv.file_size,
    };

    let total_len = layout.virtual_len;
    let etag = layout.etag(&sid);

    match evaluate_range_headers(&headers, total_len, &etag) {
        RangeDecision::NotSatisfiable => {
            let mut resp = no_store_empty(StatusCode::RANGE_NOT_SATISFIABLE);
            let h = resp.headers_mut();
            h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            if let Ok(v) = HeaderValue::from_str(&etag) {
                h.insert(ETAG, v);
            }
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{total_len}")) {
                h.insert(CONTENT_RANGE, v);
            }
            resp
        }
        RangeDecision::Full => {
            if is_head {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::OK;
                insert_common_media_headers(
                    resp.headers_mut(),
                    "video/x-matroska",
                    &etag,
                    total_len,
                );
                return resp;
            }
            let Ok(permit) = rt.media_sem.clone().try_acquire_owned() else {
                rt.telemetry.record(
                    EventLevel::Warn,
                    ErrorCode::ErrHttpMaxConns.as_str(),
                    "max concurrent media streams reached",
                );
                let mut resp = no_store_empty(StatusCode::SERVICE_UNAVAILABLE);
                resp.headers_mut()
                    .insert(RETRY_AFTER, HeaderValue::from_static("1"));
                return resp;
            };
            let full_range = ByteRange {
                start: 0,
                end: total_len.saturating_sub(1),
            };
            let body = spawn_range_stream(rt, layout, vec![full_range], None, permit);
            let mut resp = Response::new(body);
            *resp.status_mut() = StatusCode::OK;
            insert_common_media_headers(
                resp.headers_mut(),
                "video/x-matroska",
                &etag,
                total_len,
            );
            resp
        }
        RangeDecision::Partial(ranges) => {
            if ranges.len() == 1 {
                let r = ranges[0];
                let content_range = format!("bytes {}-{}/{total_len}", r.start, r.end);
                if is_head {
                    let mut resp = Response::new(Body::empty());
                    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                    insert_common_media_headers(
                        resp.headers_mut(),
                        "video/x-matroska",
                        &etag,
                        r.len(),
                    );
                    if let Ok(v) = HeaderValue::from_str(&content_range) {
                        resp.headers_mut().insert(CONTENT_RANGE, v);
                    }
                    return resp;
                }
                let Ok(permit) = rt.media_sem.clone().try_acquire_owned() else {
                    rt.telemetry.record(
                        EventLevel::Warn,
                        ErrorCode::ErrHttpMaxConns.as_str(),
                        "max concurrent media streams reached",
                    );
                    let mut resp = no_store_empty(StatusCode::SERVICE_UNAVAILABLE);
                    resp.headers_mut()
                        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
                    return resp;
                };
                let body = spawn_range_stream(rt, layout, vec![r], None, permit);
                let mut resp = Response::new(body);
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                insert_common_media_headers(
                    resp.headers_mut(),
                    "video/x-matroska",
                    &etag,
                    r.len(),
                );
                if let Ok(v) = HeaderValue::from_str(&content_range) {
                    resp.headers_mut().insert(CONTENT_RANGE, v);
                }
                resp
            } else {
                let boundary = make_multipart_boundary();
                let content_type = format!("multipart/byteranges; boundary={boundary}");
                let content_len = multipart_content_length(&boundary, &ranges, total_len);
                if is_head {
                    let mut resp = Response::new(Body::empty());
                    *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                    insert_common_media_headers(
                        resp.headers_mut(),
                        &content_type,
                        &etag,
                        content_len,
                    );
                    return resp;
                }
                let Ok(permit) = rt.media_sem.clone().try_acquire_owned() else {
                    rt.telemetry.record(
                        EventLevel::Warn,
                        ErrorCode::ErrHttpMaxConns.as_str(),
                        "max concurrent media streams reached",
                    );
                    let mut resp = no_store_empty(StatusCode::SERVICE_UNAVAILABLE);
                    resp.headers_mut()
                        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
                    return resp;
                };
                let body = spawn_range_stream(rt, layout, ranges, Some(boundary), permit);
                let mut resp = Response::new(body);
                *resp.status_mut() = StatusCode::PARTIAL_CONTENT;
                insert_common_media_headers(
                    resp.headers_mut(),
                    &content_type,
                    &etag,
                    content_len,
                );
                resp
            }
        }
    }
}

async fn handle_fmp4_stream_any(
    rt: &'static EngineRuntime,
    method: Method,
    sid: String,
    raw_query: Option<String>,
) -> Response {
    let (mkv_opt, is_head) = match lookup_mkv_session_checked(rt, &sid, &method) {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let Some(mkv) = mkv_opt else {
        return no_store_empty(StatusCode::NOT_FOUND);
    };

    let requested_sec = parse_seek_time_query(raw_query.as_deref());
    let base_offset_header = HeaderName::from_static("x-vid2local-base-offset-ms");

    if is_head {
        let (_cue, offset_ms) =
            crate::fmp4_progressive::resolve_seek_offset(&mkv.metadata, requested_sec);
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::OK;
        let h = resp.headers_mut();
        h.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
        h.insert(ACCEPT_RANGES, HeaderValue::from_static("none"));
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Ok(v) = HeaderValue::from_str(&offset_ms.to_string()) {
            h.insert(base_offset_header, v);
        }
        return resp;
    }

    let (remux_permit, media_permit) = match acquire_remux_and_media_permits(rt).await {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    match crate::fmp4_progressive::stream_fmp4_progressive(
        mkv,
        requested_sec,
        remux_permit,
        media_permit,
    ) {
        Ok((offset_ms, rx)) => {
            let mut resp = Response::new(Body::new(BytesReceiverBody { rx }));
            *resp.status_mut() = StatusCode::OK;
            let h = resp.headers_mut();
            h.insert(CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
            h.insert(ACCEPT_RANGES, HeaderValue::from_static("none"));
            h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            if let Ok(v) = HeaderValue::from_str(&offset_ms.to_string()) {
                h.insert(base_offset_header, v);
            }
            resp
        }
        Err(err) => {
            rt.telemetry
                .record(EventLevel::Warn, &err.code, &err.detail);
            json_response(StatusCode::INTERNAL_SERVER_ERROR, &err, false)
        }
    }
}

fn insert_common_media_headers(
    headers: &mut HeaderMap,
    content_type: &str,
    etag: &str,
    content_len: u64,
) {
    if let Ok(v) = HeaderValue::from_str(content_type) {
        headers.insert(CONTENT_TYPE, v);
    }
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(v) = HeaderValue::from_str(etag) {
        headers.insert(ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&content_len.to_string()) {
        headers.insert(CONTENT_LENGTH, v);
    }
}

struct MediaConnGuard {
    telemetry: Arc<TelemetryRing>,
    _permit: OwnedSemaphorePermit,
}

impl MediaConnGuard {
    fn new(telemetry: Arc<TelemetryRing>, permit: OwnedSemaphorePermit) -> Self {
        telemetry.active_media_conns.fetch_add(1, Ordering::Relaxed);
        Self {
            telemetry,
            _permit: permit,
        }
    }

    fn new_already_counted(telemetry: Arc<TelemetryRing>, permit: OwnedSemaphorePermit) -> Self {
        Self {
            telemetry,
            _permit: permit,
        }
    }
}

impl Drop for MediaConnGuard {
    fn drop(&mut self) {
        self.telemetry
            .active_media_conns
            .fetch_sub(1, Ordering::Relaxed);
    }
}

struct ChannelBody {
    rx: mpsc::Receiver<Result<Frame<Bytes>, io::Error>>,
}

impl HttpBody for ChannelBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        self.rx.poll_recv(cx)
    }
}

struct BytesReceiverBody {
    rx: mpsc::Receiver<Result<Bytes, io::Error>>,
}

impl HttpBody for BytesReceiverBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(Ok(bytes))) => Poll::Ready(Some(Ok(Frame::data(bytes)))),
            Poll::Ready(Some(Err(err))) => Poll::Ready(Some(Err(err))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

fn spawn_range_stream(
    rt: &'static EngineRuntime,
    layout: VirtualFileLayout,
    ranges: Vec<ByteRange>,
    multipart_boundary: Option<String>,
    permit: OwnedSemaphorePermit,
) -> Body {
    let (tx, rx) = mpsc::channel::<Result<Frame<Bytes>, io::Error>>(2);
    let telemetry = Arc::clone(&rt.telemetry);
    let pool = Arc::clone(&rt.pool);

    tokio::spawn(async move {
        let _guard = MediaConnGuard::new(Arc::clone(&telemetry), permit);
        let mut pooled: Option<crate::saf_io::PooledBuffer> = None;
        let total_len = layout.virtual_len;
        let seg0_len = layout.segment0.len() as u64;

        for r in &ranges {
            if let Some(boundary) = multipart_boundary.as_deref() {
                let hdr = multipart_part_header(boundary, *r, total_len);
                if tx.send(Ok(Frame::data(Bytes::from(hdr)))).await.is_err() {
                    telemetry.record(
                        EventLevel::Debug,
                        ErrorCode::ClientSeekAbort.as_str(),
                        "client_disconnected",
                    );
                    return;
                }
                telemetry.touch_http_activity();
            }

            if total_len == 0 {
                continue;
            }

            let mut cur = r.start;
            let end_excl = r.end.saturating_add(1).min(total_len);

            // Part 1: Segment 0 (in-memory immutable Bytes)
            if cur < seg0_len && cur < end_excl {
                let s_end = end_excl.min(seg0_len);
                let chunk = layout.segment0.slice((cur as usize)..(s_end as usize));
                if tx.send(Ok(Frame::data(chunk))).await.is_err() {
                    telemetry.record(
                        EventLevel::Debug,
                        ErrorCode::ClientSeekAbort.as_str(),
                        "client_disconnected",
                    );
                    return;
                }
                telemetry.touch_http_activity();
                cur = s_end;
            }

            // Part 2: Segment 1 (stateless pread64 through a single PooledBuffer)
            if cur < end_excl {
                if pooled.is_none() {
                    match pool.acquire().await {
                        Ok(buf) => pooled = Some(buf),
                        Err(e) => {
                            let _ = tx.send(Err(e)).await;
                            return;
                        }
                    }
                }

                while cur < end_excl {
                    let buf = pooled.take().expect("pooled buffer initialized");
                    let max_chunk = buf.as_slice().len();
                    let rel = cur.saturating_sub(seg0_len);
                    let file_offset = layout.segment1_start.saturating_add(rel);
                    let remaining = end_excl.saturating_sub(cur);
                    let to_read = remaining.min(max_chunk as u64) as usize;

                    let (returned_buf, res) =
                        pread_into_pooled(Arc::clone(&layout.file), file_offset, buf, to_read).await;
                    let n = match res {
                        Ok(0) => {
                            pooled = Some(returned_buf);
                            break;
                        }
                        Ok(n) => n,
                        Err(e) => {
                            if is_client_abort_io_error(&e) {
                                telemetry.record(
                                    EventLevel::Debug,
                                    ErrorCode::ClientSeekAbort.as_str(),
                                    format!("io_abort: {e}"),
                                );
                            }
                            let _ = tx.send(Err(e)).await;
                            return;
                        }
                    };

                    let data = Bytes::copy_from_slice(&returned_buf.as_slice()[..n]);
                    pooled = Some(returned_buf);

                    if tx.send(Ok(Frame::data(data))).await.is_err() {
                        telemetry.record(
                            EventLevel::Debug,
                            ErrorCode::ClientSeekAbort.as_str(),
                            "client_disconnected",
                        );
                        return;
                    }
                    telemetry.touch_http_activity();
                    cur = cur.saturating_add(n as u64);
                }
            }

            if multipart_boundary.is_some() {
                if tx
                    .send(Ok(Frame::data(Bytes::from_static(b"\r\n"))))
                    .await
                    .is_err()
                {
                    telemetry.record(
                        EventLevel::Debug,
                        ErrorCode::ClientSeekAbort.as_str(),
                        "client_disconnected",
                    );
                    return;
                }
                telemetry.touch_http_activity();
            }
        }

        if let Some(boundary) = multipart_boundary.as_deref() {
            let footer = multipart_footer(boundary);
            if tx.send(Ok(Frame::data(Bytes::from(footer)))).await.is_err() {
                telemetry.record(
                    EventLevel::Debug,
                    ErrorCode::ClientSeekAbort.as_str(),
                    "client_disconnected",
                );
                return;
            }
            telemetry.touch_http_activity();
        }
    });

    Body::new(ChannelBody { rx })
}

async fn handle_telemetry_any(
    rt: &'static EngineRuntime,
    method: Method,
    headers: HeaderMap,
    mut body: Body,
) -> Response {
    if method != Method::POST {
        return method_not_allowed("POST");
    }

    if let Some(cl) = headers.get(CONTENT_LENGTH) {
        if let Ok(s) = cl.to_str() {
            if let Ok(len) = s.trim().parse::<u64>() {
                if len > MAX_TELEMETRY_BODY_BYTES as u64 {
                    return no_store_close(StatusCode::PAYLOAD_TOO_LARGE);
                }
            }
        }
    }

    let read_res = tokio::time::timeout(BODY_READ_TIMEOUT, async {
        let mut buf = Vec::new();
        while let Some(frame_res) = body.frame().await {
            let frame = frame_res.map_err(|_| StatusCode::BAD_REQUEST)?;
            if let Ok(data) = frame.into_data() {
                if buf.len().saturating_add(data.len()) > MAX_TELEMETRY_BODY_BYTES {
                    return Err(StatusCode::PAYLOAD_TOO_LARGE);
                }
                buf.extend_from_slice(&data);
            }
        }
        Ok(buf)
    })
    .await;

    let raw_body = match read_res {
        Ok(Ok(buf)) => buf,
        Ok(Err(StatusCode::PAYLOAD_TOO_LARGE)) => {
            return no_store_close(StatusCode::PAYLOAD_TOO_LARGE);
        }
        Ok(Err(_)) => {
            return no_store_empty(StatusCode::BAD_REQUEST);
        }
        Err(_) => {
            return no_store_close(StatusCode::REQUEST_TIMEOUT);
        }
    };

    let req: TelemetryRequest = match serde_json::from_slice(&raw_body) {
        Ok(r) => r,
        Err(_) => return no_store_empty(StatusCode::BAD_REQUEST),
    };

    match req {
        TelemetryRequest::Event {
            session_id,
            code,
            detail,
            media,
        } => {
            let msg = format_telemetry_detail(session_id.as_deref(), detail.as_deref(), media.as_ref());
            rt.telemetry.record(EventLevel::Info, code, msg);
            no_store_empty(StatusCode::NO_CONTENT)
        }
        TelemetryRequest::Error {
            session_id,
            code,
            detail,
            media,
        } => {
            let msg = format_telemetry_detail(session_id.as_deref(), detail.as_deref(), media.as_ref());
            rt.telemetry.record(EventLevel::Error, code, msg);
            no_store_empty(StatusCode::NO_CONTENT)
        }
        TelemetryRequest::CapabilityProbe(payload) => {
            let Some(probe_sid) = payload.session_id.clone() else {
                rt.telemetry.set_last_known_probe(payload);
                let resp = ProbeResponse {
                    ok: true,
                    session: rt.current_session_dto(),
                };
                return json_response(StatusCode::OK, &resp, true);
            };

            let dto = {
                let mut guard = rt.session.write().unwrap_or_else(|e| e.into_inner());
                let Some(active) = guard.as_mut() else {
                    return no_store_empty(StatusCode::NO_CONTENT);
                };
                if active.session_id != probe_sid {
                    return no_store_empty(StatusCode::NO_CONTENT);
                }

                // Write-once negotiation per session_id under session write lock.
                if active.negotiated_ua.is_none() {
                    active.negotiated_ua = Some(payload.ua.clone());
                    let mut error: Option<ErrorDto> = None;

                    if active.needs_hevc_check
                        && !CanPlayDto::is_supported(payload.can_play.hevc.as_deref())
                    {
                        error = Some(ErrorDto::new(
                            ErrorCode::ErrMediaVideoCodecUnsupported,
                            "HEVC not supported by TV browser",
                        ));
                    } else if active.needs_vp9_check
                        && !CanPlayDto::is_supported(payload.can_play.vp9_mp4.as_deref())
                    {
                        error = Some(ErrorDto::new(
                            ErrorCode::ErrMediaVideoCodecUnsupported,
                            "VP9 not supported by TV browser",
                        ));
                    } else if active.needs_ac3_check
                        && !CanPlayDto::is_supported(payload.can_play.ac3.as_deref())
                    {
                        error = Some(ErrorDto::new(
                            ErrorCode::ErrMediaAudioCodecUnsupported,
                            "AC-3 not supported by TV browser",
                        ));
                    } else if active.needs_eac3_check
                        && !CanPlayDto::is_supported(payload.can_play.eac3.as_deref())
                    {
                        error = Some(ErrorDto::new(
                            ErrorCode::ErrMediaAudioCodecUnsupported,
                            "E-AC-3 not supported by TV browser",
                        ));
                    }

                    active.error = error;
                    active.state = SessionState::Negotiated;
                    let pending_code = WarnCode::WarnPendingCapabilityProbe.as_str();
                    active.warnings.retain(|w| w.code != pending_code);
                    rt.telemetry.set_latest_probe(payload);
                }

                active.to_dto()
            };

            let resp = ProbeResponse {
                ok: true,
                session: dto,
            };
            json_response(StatusCode::OK, &resp, true)
        }
    }
}

fn format_telemetry_detail(
    session_id: Option<&str>,
    detail: Option<&str>,
    media: Option<&MediaErrorInfo>,
) -> String {
    let mut out = String::new();
    if let Some(sid) = session_id {
        let _ = write!(&mut out, "sid={sid}");
    }
    if let Some(d) = detail {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(d);
    }
    if let Some(m) = media {
        if !out.is_empty() {
            out.push(' ');
        }
        let _ = write!(
            &mut out,
            "media(err={:?},net={:?},ready={:?},t={:?},msg={:?})",
            m.error_code, m.network_state, m.ready_state, m.current_time, m.message
        );
    }
    out
}

fn method_not_allowed(allow: &'static str) -> Response {
    let mut resp = no_store_empty(StatusCode::METHOD_NOT_ALLOWED);
    resp.headers_mut()
        .insert(ALLOW, HeaderValue::from_static(allow));
    resp
}

fn no_store_empty(status: StatusCode) -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn no_store_close(status: StatusCode) -> Response {
    let mut resp = no_store_empty(status);
    resp.headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    resp
}

fn json_response<T: serde::Serialize>(
    status: StatusCode,
    payload: &T,
    utf8_charset: bool,
) -> Response {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    let mut resp = Response::new(Body::from(body));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    let ct = if utf8_charset {
        "application/json; charset=utf-8"
    } else {
        "application/json"
    };
    h.insert(CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn is_client_abort_io_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    ) || matches!(err.raw_os_error(), Some(32) | Some(104))
}

pub(crate) fn escape_json_for_html_script(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub start: u64,
    pub end: u64, // inclusive
}

impl ByteRange {
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RangeDecision {
    Full,
    Partial(Vec<ByteRange>),
    NotSatisfiable,
}

pub(crate) fn evaluate_range_headers(
    headers: &HeaderMap,
    virtual_len: u64,
    etag: &str,
) -> RangeDecision {
    let mut range_vals = headers.get_all(RANGE).iter();
    let Some(first_range) = range_vals.next() else {
        return RangeDecision::Full;
    };
    if range_vals.next().is_some() {
        return RangeDecision::Full;
    }

    // If-Range: only strong exact ETag match allows evaluating Range.
    // Weak ETag (`W/"..."`), HTTP dates, or mismatches fall back to 200 OK.
    let mut if_range_vals = headers.get_all(IF_RANGE).iter();
    if let Some(first_ir) = if_range_vals.next() {
        if if_range_vals.next().is_some() {
            return RangeDecision::Full;
        }
        let Ok(ir_str) = first_ir.to_str() else {
            return RangeDecision::Full;
        };
        let ir_trimmed = ir_str.trim();
        if ir_trimmed.starts_with("W/") || ir_trimmed != etag {
            return RangeDecision::Full;
        }
    }

    let Ok(range_str) = first_range.to_str() else {
        return RangeDecision::Full;
    };
    parse_range_header(range_str, virtual_len)
}

pub(crate) fn parse_range_header(header: &str, virtual_len: u64) -> RangeDecision {
    let trimmed = header.trim();
    let Some(spec_list) = trimmed.strip_prefix("bytes=") else {
        return RangeDecision::Full;
    };
    if virtual_len == 0 {
        return RangeDecision::NotSatisfiable;
    }
    if spec_list.trim().is_empty() {
        return RangeDecision::Full;
    }

    let mut ranges = Vec::new();
    for part in spec_list.split(',') {
        let p = part.trim();
        let Some((first_raw, last_raw)) = p.split_once('-') else {
            return RangeDecision::Full;
        };
        let first_s = first_raw.trim();
        let last_s = last_raw.trim();

        match (first_s.is_empty(), last_s.is_empty()) {
            (true, true) => return RangeDecision::Full,
            (true, false) => {
                // Suffix range: bytes=-n
                if !is_ascii_digits(last_s) {
                    return RangeDecision::Full;
                }
                let n = last_s.parse::<u64>().unwrap_or(u64::MAX);
                if n == 0 {
                    continue;
                }
                let take = n.min(virtual_len);
                let start = virtual_len.saturating_sub(take);
                ranges.push(ByteRange {
                    start,
                    end: virtual_len - 1,
                });
            }
            (false, true) => {
                // Open-ended range: bytes=a-
                if !is_ascii_digits(first_s) {
                    return RangeDecision::Full;
                }
                let Ok(start) = first_s.parse::<u64>() else {
                    continue;
                };
                if start >= virtual_len {
                    continue;
                }
                ranges.push(ByteRange {
                    start,
                    end: virtual_len - 1,
                });
            }
            (false, false) => {
                // Closed range: bytes=a-b
                if !is_ascii_digits(first_s) || !is_ascii_digits(last_s) {
                    return RangeDecision::Full;
                }
                let first_opt = first_s.parse::<u64>().ok();
                let last_val = last_s.parse::<u64>().unwrap_or(u64::MAX);
                let Some(start) = first_opt else {
                    // first overflowed u64::MAX, so if last didn't overflow, first > last (invalid)
                    if last_s.parse::<u64>().is_ok() {
                        return RangeDecision::Full;
                    }
                    continue;
                };
                if start > last_val {
                    return RangeDecision::Full;
                }
                if start >= virtual_len {
                    continue;
                }
                let end = last_val.min(virtual_len - 1);
                ranges.push(ByteRange { start, end });
            }
        }
    }

    if ranges.is_empty() {
        return RangeDecision::NotSatisfiable;
    }

    coalesce_ranges(&mut ranges);

    if ranges.len() > MAX_MULTIPART_RANGES {
        return RangeDecision::Full;
    }

    RangeDecision::Partial(ranges)
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn coalesce_ranges(ranges: &mut Vec<ByteRange>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort_unstable_by_key(|r| (r.start, r.end));
    let mut merged: Vec<ByteRange> = Vec::with_capacity(ranges.len());
    for r in ranges.drain(..) {
        if let Some(last) = merged.last_mut() {
            if r.start <= last.end.saturating_add(1) {
                last.end = last.end.max(r.end);
                continue;
            }
        }
        merged.push(r);
    }
    *ranges = merged;
}

fn make_multipart_boundary() -> String {
    let mut rnd = [0u8; 8];
    let _ = getrandom::getrandom(&mut rnd);
    let mut out = String::with_capacity(28);
    out.push_str("vid2local_");
    for b in rnd {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub(crate) fn multipart_part_header(boundary: &str, range: ByteRange, total_len: u64) -> String {
    format!(
        "--{boundary}\r\nContent-Type: video/mp4\r\nContent-Range: bytes {}-{}/{total_len}\r\n\r\n",
        range.start, range.end
    )
}

pub(crate) fn multipart_footer(boundary: &str) -> String {
    format!("--{boundary}--\r\n")
}

pub(crate) fn multipart_content_length(
    boundary: &str,
    ranges: &[ByteRange],
    total_len: u64,
) -> u64 {
    let mut total = 0u64;
    for r in ranges {
        total = total.saturating_add(multipart_part_header(boundary, *r, total_len).len() as u64);
        total = total.saturating_add(r.len());
        total = total.saturating_add(2); // trailing CRLF
    }
    total.saturating_add(multipart_footer(boundary).len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_json_escapes_html_script_breakers() {
        let raw = "{\"x\":\"</script><img src=x>\u{2028}a\u{2029}b\"}";
        let escaped = escape_json_for_html_script(raw);
        assert!(!escaped.contains('<'));
        assert!(!escaped.contains('>'));
        assert!(!escaped.contains('\u{2028}'));
        assert!(!escaped.contains('\u{2029}'));
        assert!(escaped.contains("\\u003c/script\\u003e"));
        assert!(escaped.contains("\\u2028"));
        assert!(escaped.contains("\\u2029"));
    }

    #[test]
    fn range_parser_handles_basic_and_edge_cases() {
        // Basic closed, open, suffix
        assert_eq!(
            parse_range_header("bytes=0-9", 100),
            RangeDecision::Partial(vec![ByteRange { start: 0, end: 9 }])
        );
        assert_eq!(
            parse_range_header("bytes=90-", 100),
            RangeDecision::Partial(vec![ByteRange { start: 90, end: 99 }])
        );
        assert_eq!(
            parse_range_header("bytes=-10", 100),
            RangeDecision::Partial(vec![ByteRange { start: 90, end: 99 }])
        );
        // Clamp end past virtual_len - 1
        assert_eq!(
            parse_range_header("bytes=50-9999", 100),
            RangeDecision::Partial(vec![ByteRange { start: 50, end: 99 }])
        );
        // Suffix larger than file or overflowing u64 saturates to full file
        assert_eq!(
            parse_range_header("bytes=-999999999999999999999999999999", 100),
            RangeDecision::Partial(vec![ByteRange { start: 0, end: 99 }])
        );
        // bytes=-0 is unsatisfiable
        assert_eq!(
            parse_range_header("bytes=-0", 100),
            RangeDecision::NotSatisfiable
        );
        // first > last falls back to 200 Full
        assert_eq!(parse_range_header("bytes=50-10", 100), RangeDecision::Full);
        // Non-bytes unit falls back to 200 Full
        assert_eq!(parse_range_header("items=0-5", 100), RangeDecision::Full);
        // Past EOF is unsatisfiable
        assert_eq!(
            parse_range_header("bytes=100-120", 100),
            RangeDecision::NotSatisfiable
        );
    }

    #[test]
    fn range_coalescing_over_16_collapses_or_falls_back() {
        // 20 adjacent 1-byte ranges collapse into 1 range
        let adjacent: Vec<String> = (0..20).map(|i| format!("{i}-{i}")).collect();
        let hdr_one = format!("bytes={}", adjacent.join(","));
        assert_eq!(
            parse_range_header(&hdr_one, 1000),
            RangeDecision::Partial(vec![ByteRange { start: 0, end: 19 }])
        );

        // 18 ranges that collapse into 2 disjoint ranges (2..=16 multipart)
        let mut mixed: Vec<String> = (0..10).map(|i| format!("{i}-{i}")).collect();
        mixed.extend((100..108).map(|i| format!("{i}-{i}")));
        let hdr_two = format!("bytes={}", mixed.join(","));
        assert_eq!(
            parse_range_header(&hdr_two, 1000),
            RangeDecision::Partial(vec![
                ByteRange { start: 0, end: 9 },
                ByteRange {
                    start: 100,
                    end: 107
                },
            ])
        );

        // 17 irreducible disjoint ranges -> ignore Range and return 200 Full
        let disjoint: Vec<String> = (0..17).map(|i| format!("{}-{}", i * 10, i * 10)).collect();
        let hdr_full = format!("bytes={}", disjoint.join(","));
        assert_eq!(parse_range_header(&hdr_full, 1000), RangeDecision::Full);
    }

    #[test]
    fn coalesce_ranges_saturating_add_at_u64_max() {
        let mut rs = vec![
            ByteRange {
                start: u64::MAX - 1,
                end: u64::MAX,
            },
            ByteRange {
                start: 0,
                end: 5,
            },
        ];
        coalesce_ranges(&mut rs);
        assert_eq!(
            rs,
            vec![
                ByteRange { start: 0, end: 5 },
                ByteRange {
                    start: u64::MAX - 1,
                    end: u64::MAX,
                },
            ]
        );
    }

    #[test]
    fn if_range_strong_vs_weak_and_missing_range() {
        let etag = "\"sid1-100-direct_mp4\"";

        // If-Range without Range is ignored -> 200 Full
        let mut h = HeaderMap::new();
        h.insert(IF_RANGE, HeaderValue::from_static("\"sid1-100-direct_mp4\""));
        assert_eq!(evaluate_range_headers(&h, 100, etag), RangeDecision::Full);

        // Strong exact match evaluates Range -> 206 Partial
        h.insert(RANGE, HeaderValue::from_static("bytes=0-9"));
        assert_eq!(
            evaluate_range_headers(&h, 100, etag),
            RangeDecision::Partial(vec![ByteRange { start: 0, end: 9 }])
        );

        // Weak ETag falls back to 200 Full
        h.insert(
            IF_RANGE,
            HeaderValue::from_static("W/\"sid1-100-direct_mp4\""),
        );
        assert_eq!(evaluate_range_headers(&h, 100, etag), RangeDecision::Full);

        // HTTP-date falls back to 200 Full
        h.insert(
            IF_RANGE,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        assert_eq!(evaluate_range_headers(&h, 100, etag), RangeDecision::Full);
    }

    #[test]
    fn multipart_content_length_matches_rendered_bytes() {
        let boundary = "vid2local_testbound";
        let ranges = vec![
            ByteRange { start: 0, end: 3 },
            ByteRange { start: 10, end: 14 },
        ];
        let total_len = 100;

        let mut rendered = Vec::new();
        for r in &ranges {
            rendered.extend_from_slice(multipart_part_header(boundary, *r, total_len).as_bytes());
            rendered.extend(std::iter::repeat(b'x').take(r.len() as usize));
            rendered.extend_from_slice(b"\r\n");
        }
        rendered.extend_from_slice(multipart_footer(boundary).as_bytes());

        assert_eq!(
            multipart_content_length(boundary, &ranges, total_len),
            rendered.len() as u64
        );
    }
}
