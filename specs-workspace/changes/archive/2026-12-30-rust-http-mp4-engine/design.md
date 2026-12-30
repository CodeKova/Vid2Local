# Design: `rust-http-mp4-engine`

> Alineado estrictamente con `specs-workspace/artifacts/vid2local-lan-v1/sot.md` (`#shared-architecture` L5–L152 y `#rust-http-mp4-engine` L154–L200), `decision-log.yaml` (`DEC-01..DEC-08`) y `.agents/rules/rust-jni-media-engine.md`.

## 1. Arquitectura de Módulos (`rust/`)

```text
rust/
├── Cargo.toml                  # cdylib + rlib, perfil release opt-level="z", lto=true, panic="unwind", strip=true
├── build.rs                    # Embebe ../web/index.html o fallback HTML5/ES5 mínimo (DEC-07 1b=Opción 1)
├── src/
│   ├── lib.rs                  # Re-exports públicos, estado global EngineRuntime (OnceLock), helper build asset
│   ├── types.rs                # ErrorCode/WarnCode/EventLevel, SessionState, SessionDto, ProbeDto, MediaLayout, traits de coordinación
│   ├── saf_io.rs               # OwnedFd::from_raw_fd, fstat64(S_IFREG, st_size>0), pool 12x256 KB pread64
│   ├── telemetry_ring.rs       # VecDeque acotado a 500 eventos, oldest_seq/dropped_count, last_http_activity_epoch_ms, latest_probe/last_known_probe
│   ├── mp4_inspector.rs        # Parser ftyp/moov/mvhd/mdhd/stts/stsd/avcC/esds, allowlist estricta sin transcodificación
│   ├── virtual_faststart.rs    # Direct Play vs Virtual Fast-Start MP4 (shiguredo_mp4), punto fijo stco->co64, VirtualFileLayout
│   ├── http_server.rs          # Hyper http1_only(true) + Axum, RFC 9110, semáforo 8, POST /api/telemetry, CancellationToken <= 2 s
│   └── jni_bridge.rs           # 7 funciones JNI directas con std::panic::catch_unwind y android_logger::init_once
└── tests/
    ├── http_integration.rs     # Tests de integración HTTP/1.1 + motor + JNI stubs sin red externa
    ├── bdd.rs                  # Runner cucumber-rs (primero specs-workspace/specs/, fallback changes/.../features/)
    └── bdd/
        └── steps.rs            # Definiciones de pasos BDD (y helpers de fixtures en memoria/archivos temp)
```

### Dependencias Rust objetivo (pines compatibles)
- `jni = "0.21"` (sin UniFFI ni JNA/`libjnidispatch.so`), `tokio = { version = "1", features = ["rt-multi-thread", "net", "sync", "time", "io-util", "macros"] }` (usar `tokio::sync`, nunca el crate independiente `tokio-sync`), `tokio-util = "0.7"` (`CancellationToken`), `hyper = { version = "1", features = ["http1", "server"] }`, `hyper-util = { version = "0.1", features = ["tokio", "service"] }`, `axum = "0.8"`, `http-body-util = "0.1"`, `bytes = "1"`, `socket2 = "0.5"`, `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`, `shiguredo_mp4 = "2026.5.0"`, `getrandom = "0.2"`, `log = "0.4"`.
- Target Android únicamente: `[target.'cfg(target_os = "android")'.dependencies] android_logger = "0.14"`.
- `dev-dependencies`: `cucumber = "0.23"`, `http-body-util = "0.1"`, `tokio = { version = "1", features = ["test-util", "macros", "rt-multi-thread"] }`, `tempfile = "3"`.
- Target de test BDD obligatorio en `rust/Cargo.toml`:
  ```toml
  [[test]]
  name = "bdd"
  harness = false
  ```
- **Nota `shiguredo_mp4` (`2026.5.0`):** `FtypBox`, `MoovBox`, `MvhdBox`, `TrakBox`, `TkhdBox`, `MdhdBox`, `StblBox`, `StsdBox`, `SttsBox`, `StcoBox`, `Co64Box`, `Avc1Box`, `AvccBox`, `Hvc1Box`, `Hev1Box`, `Vp09Box`, `Av01Box`, `Mp4aBox`, `EsdsBox`, `FlacBox`, `OpusBox`, `FreeBox`, `MoofBox`, `MvexBox`, `MdatBox` están tipados. `avc3`, `ac-3`, `ec-3`, `dtsc`, `dtsx`, `mlpa`, `skip`, `uuid`, `udta`, `saio`, `iloc` llegan como `UnknownBox` / `SampleEntry::Unknown` y se inspeccionan manualmente por `BoxType` + payload binario.

### Perfil Release (`rust/Cargo.toml`)
```toml
[lib]
name = "lanstream"
crate-type = ["cdylib", "rlib"]

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "unwind"
strip = "none"
```
- Se mantiene `panic = "unwind"` porque `jni_bridge.rs` envuelve cada entrada JNI con `std::panic::catch_unwind`.
- En builds Android posteriores, la copia empaquetada en la APK se somete a `llvm-strip` conservando aparte el `.so` sin strip para simbolización con `gimli-rs`/`addr2line`.

## 2. Desacoplamiento `rust/build.rs` (`DEC-07`, `1b = Opción 1`)

- Emite `cargo:rerun-if-changed=../web/index.html`.
- Si `../web/index.html` existe en tiempo de compilación, lo lee, valida unicidad del marcador literal `/*__VID2LOCAL_SESSION_JSON__*/null` y lo expone en `OUT_DIR/embedded_index.html` (`include_str!(concat!(env!("OUT_DIR"), "/embedded_index.html"))`).
- Si `../web/index.html` todavía no existe (estado real en Orden 1), genera un documento HTML5/ES5 mínimo de respaldo que incluye el marcador literal exacto:
  `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;`
- De este modo, `rust-http-mp4-engine` compila y pasa sus pruebas BDD de forma autónoma sin tocar `web/`, y al aterrizar `web/index.html` en Orden 2 se incorpora automáticamente al recompilar.

## 3. Propiedad SAF y Pool Cero-Copia `pread64` (`rust/src/saf_io.rs`)

- **Guardia de entrada anti-fuga / anti-UB (precondición `ParcelFileDescriptor.detachFd()` en JNI):** `OwnedSafPair::adopt(video_fd, sub_fd)` encapsula en `OwnedFd::from_raw_fd` a `video_fd` si `>= 0` y a `sub_fd` si `>= 0 && sub_fd != video_fd` **antes** de leer strings UTF-8, validar ni retornar error.
  - Si `video_fd < 0 && sub_fd >= 0`: `sub_fd` igual se cierra vía `Drop` sin emitir `WARN_SUB_IGNORED_IN_ACTIVE` y retorna `ERR_SAF_FD_NOT_REGULAR`.
  - Si `sub_fd == video_fd` (`>= 0`): solo se envuelve **una vez** (evita double-close UB) y retorna `ERR_SAF_FD_NOT_REGULAR`.
  - Si `sub_fd >= 0` y `video_fd >= 0` distintos: durante `Active Increment` se cierra `sub_fd` por `Drop` registrando `WARN_SUB_IGNORED_IN_ACTIVE` (sin advertencia cuando `sub_fd < 0`).
- **Validación `fstat64`:** sobre el descriptor de video usa `std::fs::File::metadata()` (`FileType::is_file()` + `std::os::unix::fs::MetadataExt::size()`, que invoca `fstat64`/`fstat` en Linux/Android sin añadir dependencia `libc` directa), verificando archivo regular y `size > 0`. Errores `EBADF`/`EACCES` en lectura inicial de cabecera o fallos de metadata retornan `ERR_SAF_FD_NOT_REGULAR` y cierran el `OwnedFd`.
- **Lectura stateless:** `Arc<std::fs::File>` consumido exclusivamente mediante `FileExt::read_at` (`pread64`) dentro de `tokio::task::spawn_blocking`. Prohibido reabrir `/proc/self/fd/N` o rutas absolutas, `lseek+read`, `mmap()` o `sendfile(2)`.
- **Pool de buffers acotado:** `ChunkPool::new()` preasigna/acota exactamente `12` slots reutilizables de `256 KB` (`262_144` bytes = `3_145_728` bytes = `3 MB <= 4 MB` RAM), controlados con `tokio::sync::Semaphore::new(12)` + cola `std::sync::Mutex<Vec<Box<[u8]>>>` (con recuperación ante poison `unwrap_or_else(|e| e.into_inner())` y RAII guard `PooledBuffer` que devuelve el slot en `Drop`, incluso ante `EPIPE`, `ECONNRESET`, cancelación o timeout de escritura de `15 s`). Cada `GET` de streaming retiene a lo sumo `1` slot simultáneo (también en `multipart/byteranges`).

## 4. Inspector de Códecs y Frontera sin Transcodificación (`rust/src/mp4_inspector.rs`)

- **Techos de memoria previos a asignación:** comprueba `moov_size <= 32 MB` (`33_554_432` bytes) en el encabezado del átomo **antes** de leerlo a RAM (tanto en `direct_mp4` como en `virtual_faststart_mp4` → `ERR_MEDIA_MP4_MOOV_TOO_LARGE`). Valida `entry_count * item_size <= remaining_box_bytes` con `checked_mul` y hace skip por offset sobre `free`/`skip`/`uuid` sin cargarlos a RAM. Libera `raw_moov` apenas concluye el parseo del AST.
- **Cajas analizadas:** `ftyp`, `moov` (top-level), `mvex` (en `moov`), `moof` (top-level), `mvhd`/`mdhd`/`stts` (FPS nominal, detección VFR y bitrate medio `mdat_len * 8 / duration_s` si `duration_s > 0`), `trak`, `tkhd`, `mdia`/`minf`/`stbl`/`stsd`:
  - Video: `avc1`/`avc3` (sub-caja `avcC`: **no** lee `chroma_format_idc`/`bit_depth_*` en `profile_idc` `66`/`77` por ISO/IEC 14496-15 §5.3.3.1.2; para `profile_idc == 100` exige `chroma_format_idc == 1 && bit_depth_luma_minus8 == 0 && bit_depth_chroma_minus8 == 0`), `hvc1`/`hev1`, `vp09`, `av01`.
  - Audio: `mp4a` (sub-caja `esds` con varint 7-bit y `AudioObjectType == 31` extendido: `objectTypeIndication` `0x69`/`0x6B` → MP3, `AudioObjectType` → AAC-LC `2` vs AAC Main `1` / HE-AAC `5`/`29`), `ac-3`, `ec-3`, `dtsc`/`dtsx`, `mlpa` (TrueHD), y detección de Opus/FLAC/PCM. (Se permite MP4 sin pistas de audio.)
- **Rechazos deterministas:**
  - `ERR_MEDIA_CONTAINER_UNSUPPORTED`: AVI/WMV/FLV por magic/ftyp, MP4 fragmentado (`moof`/`mvex`), múltiples `mdat`, ausencia de pista de video, o cajas de offset absoluto `saio` (en `stbl`) / `iloc` (en `meta`) en cualquier modo.
  - `ERR_MEDIA_MP4_PARSE_FAILED`: átomos truncados, tamaños inválidos (`size < header`, `largesize` incoherente), tablas `stbl`/`stco`/`co64` corruptas o duplicadas en un mismo `stbl`, o EOF inesperado.
  - `ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED`: H.264 Hi10P (`profile_idc = 110`), perfiles `122`/`244` (4:2:2 / 4:4:4), `profile_idc == 100` con `chroma_format_idc != 1` o `bit_depth != 8`, cualquier `profile_idc` fuera de `{66, 77, 100}`, `level_idc > 42`, AV1 legacy (`av01`), o HEVC/VP9 rechazado por `CAPABILITY_PROBE`.
  - `ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED`: todas las pistas de audio incompatibles (AAC Main `1`, HE-AAC `5`/`29`, Opus, FLAC, PCM, DTS/TrueHD sin pista alternativa AAC-LC/MP3/AC-3/E-AC-3).
- **Advertencias y diferimiento a `CAPABILITY_PROBE`:**
  - `WARN_MEDIA_HIGH_PROFILE_OR_FPS`: H.264 `L4.2` (`level_idc == 42`), bitrate medio `> 20 Mbps` o `>= 59.0` fps (`60p`).
  - `WARN_PENDING_CAPABILITY_PROBE` (estado `LoadedProvisional`): cuando la única pista de audio compatible es `AC-3`/`E-AC-3` (ancla de `OQ-2`), o el video es `HEVC`/`VP9`. Si existen pistas secundarias AAC-LC/MP3 (o AC-3/E-AC-3 frente a DTS/TrueHD principal incompatible), se prioriza la pista compatible y se marca `force_faststart = true` si la pista primaria no es la elegida.

## 5. Direct Play vs Virtual Fast-Start MP4 (`rust/src/virtual_faststart.rs`)

- **Selección de modo:**
  - `direct_mp4`: únicamente cuando `moov` precede a `mdat` **y** no se requiere omitir una pista primaria incompatible (`!force_faststart`). `virtual_len = st_size`.
  - `virtual_faststart_mp4`: cuando `mdat` precede a `moov` **o** cuando existe pista principal incompatible (p. ej. AC-3/DTS) con pista secundaria compatible (AAC-LC/MP3 o AC-3/E-AC-3).
- **Reescritura en RAM con `shiguredo_mp4`:**
  - Parsea `ftyp` y `moov` (`<= 32 MB`). En `virtual_faststart_mp4` elimina físicamente del `moov` los `trak` de audio incompatibles cuando se selecciona una pista secundaria compatible (y conserva `trak` de video + pista de audio elegida; cualquier otra pista no-AV retenida también reescribe sus offsets `stco`/`co64` en cascada o se descarta explícitamente).
  - Bucle de punto fijo usando aritmética `i128` para `shift` y `checked_add`/`checked_sub` en offsets/tamaños hasta convergencia exacta (`delta == 0`), acotado por `T + 1` iteraciones (`T` = cantidad de pistas; si no converge → `ERR_MEDIA_MP4_PARSE_FAILED`).
  - En cada iteración: recalcula tamaños de cajas padre, promueve de forma **estrictamente monótona** `stco` → `co64` en cualquier pista cuyos nuevos offsets superen `u32::MAX` (`4_294_967_295`, nunca demota `co64` → `stco`) y valida `moov_len <= 32 MB` **antes** de alocar el buffer final (`ERR_MEDIA_MP4_MOOV_TOO_LARGE`).
  - Soporta cabecera `mdat` de `32` bits, de `64` bits (`size == 1` / `largesize`) y `size == 0` (extensión hasta `st_size`). Las cajas `free`/`skip`/`uuid`/`udta` top-level se omiten en `Segment 0` sin filtrarlas al streaming.
- **`VirtualFileLayout` (invariante única de frontera `mdat`):**
  - `mode`: `MediaMode::DirectMp4` o `MediaMode::VirtualFaststartMp4`.
  - `Segment 0` (RAM, `Bytes` inmutable): `ftyp` + `moov` parcheado + **cabecera `mdat` exacta de `8` o `16` bytes** (en `virtual_faststart_mp4`). En `direct_mp4`, `Segment 0` es vacío (`len == 0`).
  - `Segment 1` (`OwnedFd` / `Arc<File>`): en `virtual_faststart_mp4`, cubre estrictamente el **payload** `original_mdat_payload_start..original_mdat_payload_end` (excluyendo la cabecera `mdat` ya ubicada en `Segment 0` y sin incluir jamás bytes del `moov` original). En `direct_mp4`, cubre `0..st_size`.
  - `virtual_len = segment0.len() + (segment1_end - segment1_start)`. `Content-Length`, `ETag`, `Content-Range` y `416` usan siempre `virtual_len`.
  - Al finalizar la serialización, se descarta el AST de `moov`.

## 6. Servidor HTTP/1.1 Estricto RFC 9110 (`rust/src/http_server.rs`)

- **Stack exacto:** `hyper::server::conn::http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(10)).serve_connection(TokioIo::new(stream), TowerToHyperService::new(router))` (no usar `axum::serve` ni `auto::Builder`). Sin TLS/HTTPS, sin CORS, sin compresión (`gzip`/`deflate`) en `/media/*`.
- **Bind y puertos:** `0.0.0.0:<puerto>` si `bindAddr` es `null` o `""` (sin `SO_REUSEPORT`), intentando `portStart..=portEnd` (`8080..=8090`). `portStart > portEnd`, `portStart == 0`, `portEnd > 65535` o `bindAddr` inválido retornan error; si todos los puertos fallan → `ERR_HTTP_PORT_EXHAUSTED`.
- **Timeouts duros y keepalive:** lectura de cabeceras `10 s` (con `TokioTimer`), lectura de cuerpo `POST /api/telemetry` `10 s`, timeout de progreso de escritura `15 s` mediante wrapper `AsyncWrite` sobre `TcpStream` (ante expiración emite `DEBUG: CLIENT_SEEK_ABORT` con `detail: "write_timeout_15s"` sin alterar `sot.md`), y TCP keepalive configurado vía `socket2`.
- **Rutas `Active Increment` (no se expone `GET /api/session`):**
  1. `GET /`:
     - `200 OK`, `Content-Type: text/html; charset=utf-8`, `Cache-Control: no-store, no-cache, must-revalidate`, `Pragma: no-cache`.
     - Reemplaza literalmente la primera ocurrencia (`replacen(..., 1)`) de `/*__VID2LOCAL_SESSION_JSON__*/null` por `SessionDto` JSON escapando `<` → `\u003c`, `>` → `\u003e`, U+2028 → `\u2028` y U+2029 → `\u2029`.
     - Nunca consume semáforo multimedia. (`HEAD /` y `GET /api/telemetry` → `405 Method Not Allowed`.)
  2. `GET | HEAD /media/<sid>/video.mp4`:
     - Orden de precedencia: `410 Gone` (`Empty` o `<sid>` ≠ activo) → `415 Unsupported Media Type` (`Negotiated` y `error != null`, cuerpo JSON `{code, detail}`) → `405 Method Not Allowed` (`Allow: GET, HEAD`) → evaluación `Range`/`If-Range` (`416` sin consumir semáforo) → semáforo `GET` (`503`). Todas con `Cache-Control: no-store` en errores.
     - `ETag` fuerte: `"<sid>-<virtual_len>-<mode>"` (donde `<mode>` es `"direct_mp4"` o `"virtual_faststart_mp4"`). `Accept-Ranges: bytes`.
     - Evaluación `Range` + `If-Range` (compartida por `GET` y `HEAD` según RFC 9110 §9.3.2 y §13.1.5):
       - `If-Range` sin `Range` se ignora (`200 OK`). Con `If-Range` presente: exige coincidencia exacta con `ETag` fuerte; `W/"..."` débil o fecha HTTP (sin `Last-Modified`) fuerzan `200 OK` completo.
       - `Range` ausente, múltiple, sintácticamente inválido (`first > last`), o unidad ≠ `bytes` → `200 OK` completo (`Content-Length: virtual_len`).
       - `Range` válido con sub-rangos (`bytes=a-b`, `bytes=a-`, `bytes=-n`; `end` se recorta a `virtual_len - 1`; `bytes=-0` es insatisfacible; `bytes=-<huge>` satura a `virtual_len`): si todos son insatisfacibles → `416 Range Not Satisfiable` con `Content-Range: bytes */<virtual_len>`. Si llegan `> 16` sub-rangos, ordenar y fusionar (*coalesce*) adyacentes/solapados usando `saturating_add(1)`; si aún quedan `> 16`, ignorar `Range` y responder `200 OK`.
       - `1` sub-rango satisfacible → `206 Partial Content` (`Content-Type: video/mp4`) con `Content-Range: bytes <start>-<end>/<virtual_len>` y `Content-Length` exacto.
       - `2..=16` sub-rangos disjuntos tras coalescing → `206 Partial Content` con `Content-Type: multipart/byteranges; boundary=<boundary>` y `Content-Length` exacto (helper compartido entre `HEAD` y `GET`), emitiendo cada rango en streaming con un único `PooledBuffer` de `256 KB`.
     - `HEAD`: retorna todos los headers exactos (conservando `Content-Length` real) sin adquirir permiso del semáforo de `8`, sin adquirir buffer de `256 KB` y sin leer `mdat`.
     - `GET`: adquiere `tokio::sync::Semaphore::try_acquire_owned()` sobre `Semaphore::new(8)`. Si falla → `503 Service Unavailable`, `Retry-After: 1`, registra `WARN` `ERR_HTTP_MAX_CONNS`. Actualiza `last_http_activity_epoch_ms` por cada chunk enviado.
     - Ante `EPIPE`/`ECONNRESET`/`BrokenPipe`/`ConnectionReset` al escribir → registra `DEBUG: CLIENT_SEEK_ABORT` (nunca error), suelta inmediatamente el slot de `256 KB`, `active_media_conns` y el permiso del semáforo vía `Drop`.
  3. `POST /api/telemetry`:
     - Rechazo temprano por cabecera `Content-Length > 16_384` con `413 Payload Too Large` + `Connection: close`. Lee el stream contando bytes reales (soporta `Transfer-Encoding: chunked`) con tope inclusivo `16_384` bytes (`16_385` → `413` + `Connection: close`) y timeout `10 s` (`408` + `Connection: close`). JSON inválido o `type` desconocido → `400 Bad Request`. Acepta `application/json` y `text/plain` si el body es JSON válido.
     - Esquema `SessionDto`: `{state: "Empty"|"LoadedProvisional"|"Negotiated", active: bool, session_id: string|null, mode: string|null, video_url: string|null, subs_json_url: null, subs_vtt_url: null, codec_summary: string|null, warnings: [{code, detail}], error: {code, detail}|null}`.
     - Esquema `CAPABILITY_PROBE`: `{type: "CAPABILITY_PROBE", session_id: string|null, ua: string, viewport: {w, h}, canPlay: {h264_bp, h264_hp, aac, mp3, ac3, eac3, hevc, vp9_mp4, mkv, hls_native}, apis: {fullscreen, textTracks, xhrTimeout}}`.
     - Esquema `EVENT`/`ERROR`: `{type: "EVENT"|"ERROR", session_id: string|null, code: string, detail?: string, media?: {error_code?, network_state?, ready_state?, current_time?, message?}}`.
     - Para `type == "CAPABILITY_PROBE"`:
       - `session_id == null`: actualiza `last_known_probe` (TTL `600_000 ms`, reloj monotónico `Instant`) y responde `200 OK` (`Content-Type: application/json; charset=utf-8`) `{ok: true, session: <SessionDto>}`.
       - `session_id` obsoleto (≠ activo): no muta estado y responde `204 No Content`.
       - `session_id == activo`: bajo el mismo lock de sesión (anti-TOCTOU), si aún no fijó `ua` en `Negotiated` (**write-once** por `session_id`), evalúa `canPlay` (`"probably"`/`"maybe"` soportado, cualquier otro valor/ausente → no soportado) para AC-3/E-AC-3 único y HEVC/VP9; pasa a `Negotiated` (con `error: ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED | ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED` si falla), guarda `latest_probe` y refresca `last_known_probe`, respondiendo `200 OK` (`Content-Type: application/json; charset=utf-8`) `{ok: true, session: <SessionDto>}`. Probes posteriores (distinto o mismo `ua`) reciben `200 OK` con el `SessionDto` actual sin sobrescribir el veredicto fijado.
     - Para `type == "EVENT" | "ERROR"`: registra evento en el ring buffer y responde `204 No Content`.
- **Cierre `nativeStopServer()`:** serializado con mutex de ciclo de vida; dispara `CancellationToken`, invoca `nativeUnloadMedia()` (dejando estado `Empty` y limpiando `latest_probe = None`), cierra listener y espera drenado de tareas async (`JoinSet` con `abort_all()` sin destruir el runtime `OnceLock`) con deadline duro `<= 2 s`; retorna `1` si se alcanzó el deadline o `0` en cierre limpio.

## 7. Ring Buffer y Observabilidad (`rust/src/telemetry_ring.rs`)

- `VecDeque<TelemetryEvent>` protegido por `std::sync::Mutex` (con recuperación ante poison `unwrap_or_else(|e| e.into_inner())`) con capacidad fija `500`.
- Cada evento: `{seq: u64, epoch_ms: u64, level: "DEBUG"|"INFO"|"WARN"|"ERROR", code: String, detail: String}` (trunca `detail` a `<= 2048` bytes UTF-8).
- Mantiene `next_seq` (inicia en `1`), `oldest_seq` (`0` si vacío, `1` al primer evento), `dropped_count`. Al superar `500`, descarta el más antiguo, incrementa `dropped_count` y actualiza `oldest_seq`.
- Mantiene `last_http_activity_epoch_ms: AtomicU64`, `active_media_conns: AtomicUsize`, `latest_probe: Option<StoredProbe>` (ligado a `session_id`, limpiado en `unload`/reemplazo) y `last_known_probe: Option<StoredProbe>` (TTL `600_000 ms`).
- `snapshot(since_seq: u64)` retorna DTO JSON con `{oldest_seq, dropped_count, active_media_conns, last_http_activity_epoch_ms, session_state, latest_probe, events}` filtrando `seq > since_seq` (donde `latest_probe` incluye `received_epoch_ms`).
- `android_logger::init_once` se invoca exclusivamente bajo `#[cfg(target_os = "android")]`.

## 8. Superficie JNI Directa (`rust/src/jni_bridge.rs`)

7 funciones exportadas (`< 10`), nombre nominal `Java_com_codekova_vid2local_NativeLanStream_*`, envueltas en `std::panic::catch_unwind`, sin adjuntar hilos Rust a la JVM y sin transferir bytes de video:

1. `nativeInit(logLevel: Int): Int` — `logLevel`: `0=Error`, `1=Warn`, `2=Info`, `3=Debug`; idempotente sobre `OnceLock` Tokio; retorna `0` o negativo ante fallo *(sin `cacheDir` — `DEC-08`)*.
2. `nativeStartServer(bindAddr: String?, portStart: Int, portEnd: Int): String` — retorna JSON `{ok, bound_port, error_code?, message?}` (`0.0.0.0` si `null`/vacío).
3. `nativeLoadMedia(videoFd: Int, fileName: String, subFd: Int, subFileName: String?): String` — adopción `OwnedFd` primero; serializada por mutex de ciclo de vida; swap atómico (fallo conserva sesión previa intacta); `session_id` CSPRNG `>= 64` bits hex (`getrandom`); retorna JSON `{ok, session_id, mode, codec_summary, warnings, error_code?, message?}`.
4. `nativeUnloadMedia(): Int` — idempotente, pasa a `Empty` (`410 Gone` al `<sid>` previo, limpia `latest_probe = None`).
5. `nativeStopServer(): Int` — dispara cancelación + `unload` + drain `<= 2 s` (retorna `0` limpio, `1` aborto por deadline).
6. `nativePollTelemetrySnapshot(sinceSeq: Long): String` — lectura no bloqueante.
7. `nativeRecordAndroidEvent(code: String, level: String, detail: String): Int` — valida `level` ∈ `{DEBUG, INFO, WARN, ERROR}` y `code` no vacío; retorna `0` o `-1` ante args inválidos.

Toda la lógica real vive en funciones Rust puras `core_init`, `core_start_server`, `core_load_media`, `core_unload_media`, `core_stop_server`, `core_poll_telemetry_snapshot`, `core_record_android_event` para que las pruebas unitarias e integración en Linux ejerciten el 100% sin requerir JVM.

## 9. Decisiones y Trade-offs

- **Segregación de `types.rs` y stubs en `Wave 0`:** permite ejecutar `Wave 1` en `4` lanes paralelos y `Wave 2` en `2` lanes paralelos con propiedad exclusiva de archivos y contratos compilables.
- **No se edita `.unchained/invariants.yaml` en este cambio:** se mantiene `invariants: []` hasta que `rust/Cargo.toml` esté mergeado y sus comandos verificados se registren en un paso dedicado de gobernanza (evita mutar `locked_paths_during_apply`).
- **`SOURCE_OF_TRUTH_NOTES`:** Ninguna — todas las decisiones coinciden textualmente con `specs-workspace/artifacts/vid2local-lan-v1/sot.md`.
- **Nota sobre `locked_paths_during_apply`:** `rust/tests/bdd.rs` y `rust/tests/bdd/**/*.rs` están tanto en `locked_paths_during_apply` (`.unchained/invariants.yaml`) como en `testing.step_definitions_globs` (`.unchained/project-profile.yaml`). Durante `/spec-apply` con lock activo, `tamper-check --require-lock --strict` los detectará como `PROTECTED_FILE_ADDED`/`MODIFIED` si se crean/editan bajo lock; se documenta explícitamente en `tasks.md` y en el packet para que el coordinador gestione el protocolo `LEGITIMATE_TEST_EXTENSION` o pre-scaffolding antes del lock.
