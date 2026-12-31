# Diseño Técnico: `mkv-virtual-hls-and-fallbacks`

> Anclas de diseño (solo lectura): `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L5-L152` (`shared-architecture`), `sot.md#L328-L359` (`mkv-virtual-hls-and-fallbacks`), `decision-log.yaml` (`DEC-01..DEC-08`).

## 1. Despacho de Contenedor y Extensión de Tipos (`rust/src/types.rs`, `rust/src/lib.rs`, `rust/src/jni_bridge.rs`)

- **Detección por bytes mágicos en `core_load_media_with_pair` (`rust/src/jni_bridge.rs`):**
  - Lee los primeros 16 bytes vía `FileExt::read_at` (sin consumir el offset global).
  - Firma EBML `1A 45 DF A3` → ruta MKV (`mkv_demux::inspect_mkv`).
  - En caso contrario → ruta MP4 existente (`mp4_inspector::inspect_mp4`).
- **Desacoplamiento de subtítulos en `rust/src/jni_bridge.rs`:**
  - `load_subtitles_non_fatal` se generaliza/separa para aceptar una fuente embebida opcional (`EmbeddedSubtitleSource::{Mp4Tx3g(&[Mp4Tx3gTrackInfo]), MkvText(Option<MkvEmbeddedSubtitle>)}`) sin romper la lógica existente de MP4 `tx3g`.
  - Precedencia: subtítulo externo (`subFd`) > embebido (`es`/`spa` > primera pista de texto compatible).
- **Extensión de `ActiveSession` (`rust/src/types.rs`) sin romper MP4:**
  - Reemplazar/encapsular la carga útil mediante un enum:
    - `pub enum SessionPayload { Mp4(VirtualFileLayout), Mkv(Arc<MkvSession>) }`
  - `GET /media/{sid}/video.mp4` y toda la lógica MP4 existente continúan operando sobre `SessionPayload::Mp4(layout)` sin cambios de contrato.
  - `MkvSession` almacena `file: Arc<File>`, `file_size: u64`, `metadata: MkvMetadata`, `segments: Vec<HlsSegmentSpec>`, `has_cues: bool`, y `codec_summary`.
- **Nuevos códigos en `ErrorCode` (`rust/src/types.rs`):**
  - `ErrMediaMkvNoCues` (`"ERR_MEDIA_MKV_NO_CUES"`)
  - `ErrMediaMkvParseFailed` (`"ERR_MEDIA_MKV_PARSE_FAILED"`)
  - `ErrMediaMkvSegmentTooLarge` (`"ERR_MEDIA_MKV_SEGMENT_TOO_LARGE"`)
- **Nuevos modos en `MediaMode`:**
  - `VirtualHlsV3` (`"virtual_hls_v3"`)
  - `DirectMkv` (`"direct_mkv"`)
  - `Fmp4Progressive` (`"fmp4_progressive"`)
  - *(No existe `cache_mp4`, descartado por `DEC-08`.)*
- **Constantes de memoria y concurrencia:**
  - `MAX_HLS_REMUX_CONNS: usize = 2`
  - `HLS_REMUX_QUEUE_TIMEOUT_SECS: u64 = 10`
  - `MAX_HLS_SEGMENT_RAM_BYTES: usize = 15_728_640` (`15 MB` estricto por GOP)
- **`EngineRuntime` (`rust/src/lib.rs`):**
  - Agregar `pub hls_remux_sem: Arc<Semaphore>` inicializado en `MAX_HLS_REMUX_CONNS` (`2`).
- **Extensión retrocompatible de `SessionDto`:**
  - Mantener intactos los campos actuales (`state`, `active`, `session_id`, `mode`, `video_url`, `subs_json_url`, `subs_vtt_url`, `codec_summary`, `warnings`, `error`).
  - Agregar opcionales con `#[serde(skip_serializing_if = "Option::is_none")]`:
    - `base_time_offset_ms: Option<u64>`
    - `duration_ms: Option<u64>`
    - `has_cues: Option<bool>` (permite al cliente ES5 deshabilitar FF/RW cuando es `false`)
    - `mkv_url: Option<String>` (`/media/<sid>/video.mkv`)
    - `hls_url: Option<String>` (`/media/<sid>/master.m3u8` solo cuando `has_cues == true`)
    - `fmp4_url: Option<String>` (`/media/<sid>/stream.mp4`)

## 2. Demux EBML MKV (`rust/src/mkv_demux.rs`)

- **Dependencia:** `matroska-demuxer = "0.8.3"` (Rust puro, compatible con NDK `arm64-v8a` sin C/C++).
- **`PreadReader` propio con retry `EINTR`:**
  - Dado que `saf_io::read_at_retry` es privado, `mkv_demux.rs` implementa `PreadReader { file: Arc<File>, pos: u64, len: u64, buf: Vec<u8> }` sobre `std::os::unix::fs::FileExt::read_at` con su propio bucle de reintento ante `ErrorKind::Interrupted` (`EINTR`) y buffer interno acotado (`256 KB`), sin alterar el offset global del descriptor.
- **Extracción de metadatos:**
  - `SegmentInfo`: `TimestampScale` (ns, default `1_000_000`), `Duration` → `duration_ms`.
  - `Tracks`: video (`V_MPEG4/ISO/AVC` o HEVC/VP9 sujetos a `CAPABILITY_PROBE`), audio (`A_AAC`, `A_MPEG/L3`, `A_AC3`, `A_EAC3`) y subtítulos (`S_TEXT/UTF8`, `S_TEXT/ASS`, `S_TEXT/SSA`, `S_HDMV/PGS`, `S_VOBSUB`).
  - `CodecPrivate`:
    - `AVCDecoderConfigurationRecord`: extrae `profile_idc`, `level_idc`, `chroma_format_idc`, `bit_depth`, SPS y PPS. Según ISO/IEC 14496-15, el campo de 2 bits **`lengthSizeMinusOne` vale `{0, 1, 3}`**, dando **`nal_length_size = lengthSizeMinusOne + 1` (`1`, `2` o `4` bytes)**. El valor **`lengthSizeMinusOne == 2` (`3` bytes)** se rechaza explícitamente con `ERR_MEDIA_MKV_PARSE_FAILED`.
    - `AudioSpecificConfig`: valida `AudioObjectType = 2` (AAC-LC); rechaza AAC Main (`1`), HE-AAC (`5`/`29`), Opus, FLAC, PCM y DTS/TrueHD sin pista alternativa compatible.
  - `ContentEncodings`: aplica `ContentCompAlgo = 3` (header stripping) anteponiendo `ContentCompSettings` a cada frame antes de parsear NALUs o audio.
  - `Cues`: construye la tabla ordenada de puntos de acceso aleatorio (`CuePoint`: `time_ns`, `cluster_pos`, `relative_pos`) para la pista de video seleccionada.
- **Validaciones y errores deterministas:**
  - EBML truncado/corrupto, `lengthSizeMinusOne == 2` o fallo estructural en `SegmentInfo`/`Tracks`/`CodecPrivate` → `ERR_MEDIA_MKV_PARSE_FAILED` (conserva sesión previa intacta).
  - Ausencia de `Cues` en MKV → **no** puebla `SessionDto.error` (evitando `415 Unsupported Media Type` en `/media/<sid>/*`). Agrega `ERR_MEDIA_MKV_NO_CUES` a `SessionDto.warnings[]` (preservando su severidad nominal `ERROR` en el catálogo/ring buffer al registrarse como evento), omite `hls_url` y fija `has_cues: Some(false)`. La sesión queda viable para `direct_mkv` (si `canPlay.mkv` es no vacío) o `fmp4_progressive` lineal desde `t = 0`.
  - Allowlist H.264/audio compartida con `shared-architecture`: `profile_idc` en `{66, 77, 100}`, 8-bit 4:2:0, `<= L4.2` (`WARN_MEDIA_HIGH_PROFILE_OR_FPS` en `L4.2`, `>20 Mbps` o `60p`).
  - Prioridad de audio en MKV multipista (`OQ-2`): `AAC-LC > MP3 > AC-3/E-AC-3`. Si `AC-3`/`E-AC-3` es la única pista, inicia en `LoadedProvisional` (`WARN_PENDING_CAPABILITY_PROBE`); si `CAPABILITY_PROBE` devuelve `""` en `canPlay.ac3`/`canPlay.eac3`, transiciona a `Negotiated` con `error: ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED` (`415`).
- **Subtítulos embebidos MKV:**
  - Lectura acotada `<= 10 MB` (`MAX_SUBTITLE_BYTES`) de `S_TEXT/UTF8`, `S_TEXT/ASS`, `S_TEXT/SSA` alimentando `subtitles::normalize_subtitle_bytes`. Exceso → `ERR_SUB_TOO_LARGE` manteniendo el video reproducible.
  - Detección de `S_HDMV/PGS` o `S_VOBSUB`: deshabilita esa pista y registra `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED` sin OCR y sin abortar la carga de video.

## 3. Empaquetador MPEG-TS de 188 bytes (`rust/src/mpegts_mux.rs`)

- **Paquetes TS:** exactamente `188` bytes con sync byte `0x47`, contadores de continuidad (`CC`) por PID (`0..=15`) y adaptation field para `PCR`/stuffing.
  - **Cada `seg_<n>.ts` inicia explícitamente con `PAT` + `PMT`** (con `CC = 0` al inicio de cada segmento VOD independiente) para permitir seek aleatorio limpio en decoders TV legacy.
  - `PAT`: PID `0x0000` (apunta a `PMT` PID `0x1000`).
  - `PMT`: PID `0x1000`, `PCR_PID = 0x0100`:
    - Video PID `0x0100`: `stream_type = 0x1B` (H.264/AVC).
    - Audio PID `0x0101`:
      - `AAC-LC` (ADTS): `stream_type = 0x0F`.
      - `MP3`: `stream_type = 0x03`/`0x04`.
      - `AC-3`: `stream_type = 0x81` con descriptor de registro `0x05` (`"AC-3"`) y descriptor `0x6A` (AC-3 descriptor).
      - `E-AC-3`: `stream_type = 0x87` con descriptor `0x7A` (enhanced AC-3 descriptor).
- **Video H.264 (AVCC → Annex-B):**
  - Usa `nal_length_size = lengthSizeMinusOne + 1` en `{1, 2, 4}` (rechaza `lengthSizeMinusOne == 2`).
  - Inserta NALU 9 (`AUD`: `00 00 00 01 09 F0`) al inicio de cada access unit.
  - Ante cada IDR (NALU tipo `5`), inyecta SPS (`7`) y PPS (`8`) desde `CodecPrivate` en Annex-B (`00 00 00 01`) antes del slice IDR.
- **Reloj 90 kHz, PCR y síntesis DTS monotónico (`0 <= DTS <= PTS`):**
  - Convierte timestamps MKV a `90_000 Hz` (`pts_90k`).
  - Para H.264 con B-frames, aplica lookahead acotado sobre el GOP ordenando `PTS` y aplicando un offset inicial de DTS por GOP (`reorder_depth * frame_dur_90k`, derivando `reorder_depth` del máximo retraso de reordenamiento observado o del SPS `max_num_reorder_frames` con piso mínimo determinista), garantizando `0 <= DTS <= PTS` y monotonicidad estricta entre cuadros consecutivos.
  - Emite **`PCR` en cada PES de video (o al menos cada `<= 100 ms`)** con `pcr_base = dts_90k` y `pcr_ext = 0`.
- **Audio:**
  - `AAC-LC` crudo: prepende cabecera ADTS de `7` bytes derivada de `AudioSpecificConfig` con **`profile = AudioObjectType - 1 = 1`** (NO `2`), `sampling_frequency_index`, `channel_configuration` y `frame_length = 7 + payload.len()`.
  - `MP3`: frame crudo en PES (`stream_id = 0xC0`).
  - `AC-3`/`E-AC-3`: passthrough validado por `CAPABILITY_PROBE` (`stream_id = 0xBD`).

## 4. Virtual VOD HLS v3 (`rust/src/virtual_hls.rs`)

- **Playlist `/media/<sid>/master.m3u8`:**
  - Media playlist VOD directa: `#EXTM3U`, `#EXT-X-VERSION:3`, `#EXT-X-TARGETDURATION:<ceil_max_seg_secs>`, `#EXT-X-PLAYLIST-TYPE:VOD`, `#EXT-X-MEDIA-SEQUENCE:0`, `#EXTINF:<dur:.3f>,\nseg_<n>.ts`, `#EXT-X-ENDLIST`.
  - **Prohibidos:** `EXT-X-MEDIA` y `EXT-X-INDEPENDENT-SEGMENTS`.
- **Segmentación por `Cues`:**
  - Agrupa keyframes IDR contiguos buscando duración objetivo `2–4 s` ideal (sin cortar GOPs reales de `8–10 s`).
- **Límite de RAM por GOP (fail-fast):**
  - Durante el buffering/lookahead DTS de `seg_<n>.ts`, acumula los bytes en RAM y verifica el límite **`< 15 MB`** (`MAX_HLS_SEGMENT_RAM_BYTES = 15_728_640`) **antes de emitir el header `200 OK`**. Si el GOP alcanza o supera `15 MB`, aborta sin panic y responde **`413 Payload Too Large`** con cuerpo JSON `{"code":"ERR_MEDIA_MKV_SEGMENT_TOO_LARGE","detail":"..."}` (registrando el evento en telemetría).

## 5. Fallback Primario Único `fmp4_progressive` (`rust/src/fmp4_progressive.rs`)

- Decisión vinculante `DEC-08`: **no** se implementa `cache_mp4` temporal en UFS 2.2.
- Endpoint `GET | HEAD /media/<sid>/stream.mp4?t=<sec>`:
  - `Content-Type: video/mp4`, `Accept-Ranges: none`.
  - Si el MKV posee `Cues`, hace snap al `CuePoint` IDR `<= t` y fija `X-Vid2Local-Base-Offset-Ms: <snapped_ms>`.
  - Si el MKV **no** posee `Cues` (`has_cues == false`), **ignora cualquier `t > 0`**, inicia linealmente desde `t = 0` y responde `X-Vid2Local-Base-Offset-Ms: 0`.
  - En `HEAD`, solo calcula y devuelve los headers (incluido `X-Vid2Local-Base-Offset-Ms`) **sin adquirir `hls_remux_sem`**.
  - En `GET`, emite `ftyp` + `moov` (`mvex`/`trex`, `avc1`/`mp4a` o audio seleccionado, `avcC`/`esds`) seguido de fragmentos `moof` + `mdat` en streaming.

## 6. Rutas HTTP y Orden Anti-Deadlock de Semáforos (`rust/src/http_server.rs`)

- **Política única de concurrencia:** `hls_remux_sem` (`2` permisos) protege conjuntamente el trabajo de remuxing CPU/RAM en `:server` (tanto `seg_<n>.ts` como `GET stream.mp4`).
- **Orden estricto de adquisición (evita starvation de `video.mp4`/`video.mkv`):**
  1. Primero adquirir `hls_remux_sem` con `tokio::time::timeout(10s)` y `acquire_owned()`. Si vence el timeout, responder **`503 Service Unavailable`** (`Retry-After: 1`, `ERR_HTTP_MAX_CONNS`) **sin haber bloqueado nunca un slot de `media_sem`**.
  2. Luego adquirir `media_sem` (`8` conexiones) con `try_acquire_owned()` (si está lleno → `503`/`ERR_HTTP_MAX_CONNS`).
  3. Mover ambos `OwnedSemaphorePermit` dentro del `Body` stream (RAII). Al completar el stream o ante `EPIPE`/`ECONNRESET`/drop del cliente, se aborta la tarea de remux y se liberan ambos permisos de inmediato.

| Ruta | Semáforo Remux (2) | Semáforo HTTP (8) | Contrato |
| :--- | :---: | :---: | :--- |
| `GET \| HEAD /media/{sid}/master.m3u8` | No | No | `200 OK`, `application/vnd.apple.mpegurl`, `410` si `<sid>` inválido, `415` si `Negotiated.error != null`, `404`/`ERR_MEDIA_MKV_NO_CUES` si `has_cues == false`. |
| `GET \| HEAD /media/{sid}/seg_{n}.ts` | Sí (`GET`, 1.º, `10 s` → `503`) | Sí (`GET`, 2.º) | `200 OK` (`video/mp2t`) o fail-fast `413 Payload Too Large` JSON `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` si GOP `>= 15 MB`. |
| `GET \| HEAD /media/{sid}/video.mkv` | No | Sí (`GET`) | `200`/`206`/`416`, `Accept-Ranges: bytes`, `video/x-matroska`, reutiliza pool `pread64` `12×256 KB`. |
| `GET \| HEAD /media/{sid}/stream.mp4?t=<sec>` | Sí (`GET`, 1.º, `10 s` → `503`) | Sí (`GET`, 2.º) | `200 OK`, `Accept-Ranges: none`, `video/mp4`, header `X-Vid2Local-Base-Offset-Ms` (`0` si sin `Cues`). |

## 7. Cascada Determinista ES5 (`web/index.html`)

- Sin sintaxis ES6+. Los **5 puntos reales** de integración en `web/index.html`:
  1. **`isSessionReady()` (`L595-L600`):** aceptar `currentSession.active && !currentSession.error && (currentSession.video_url || currentSession.hls_url || currentSession.mkv_url || currentSession.fmp4_url)`.
  2. **`canPlay` (`L1739`):** persistir el último objeto `canPlay` en estado global para decidir la cascada determinista:
     - (1) `virtual_hls_v3` si `hls_url` existe y `canPlay.hls_native` es `"probably"`/`"maybe"`.
     - (2) `direct_mkv` si `.m3u8` falla o falta `Cues` (`has_cues === false`) y `canPlay.mkv` es no vacío.
     - (3) `fmp4_progressive` (`stream.mp4?t=<targetSec>`).
  3. **`updateProgressUI()` (`L753-L764`):** sumar `baseTimeOffsetMs / 1000` al tiempo actual y usar `currentSession.duration_ms / 1000` cuando `video.duration` sea `Infinity` o `NaN`.
  4. **`seekBy()` (`L1526-L1543`):**
     - En modo `fmp4_progressive` con `has_cues !== false`, delegar a `seekProgressive(targetSec)`: ejecuta primero **`HEAD /media/{sid}/stream.mp4?t=<targetSec>` vía XHR** (sin consumir `hls_remux_sem`), lee `X-Vid2Local-Base-Offset-Ms`, asigna `baseTimeOffsetMs` al valor real snappeado y recién entonces recarga `video.src`.
     - Si `has_cues === false`, deshabilitar FF/RW y mostrar aviso en pantalla.
     - Resetear `baseTimeOffsetMs = 0` al cambiar de modo, detener o cargar nueva sesión.
  5. **`buildVttUrl()` (`L1244-L1251`) y `video.onerror` (`L1914-L1932`):**
     - En modo `<track>` bajo `fmp4_progressive`, ajustar `offset_ms` restando `baseTimeOffsetMs` para alinear cues WebVTT con `currentTime` reiniciado en `0`.
     - Durante transiciones intermedias de la cascada (`virtual_hls_v3` → `direct_mkv` → `fmp4_progressive`), suprimir el panel fatal `diagPanel` (solo enviando telemetría `ERR_TV_MEDIA_ERROR` y avanzando al siguiente modo).

## 8. Frontera de Horizonte (`DEC-03`)

Este diseño **excluye explícitamente** `rsmpeg`/`libavformat` (C++/NDK LGPLv2.1) y el soporte de contenedores MPEG-TS (`.ts`/`.m2ts`) sin `Cues`, que permanecen en `Future Possibilities`.
