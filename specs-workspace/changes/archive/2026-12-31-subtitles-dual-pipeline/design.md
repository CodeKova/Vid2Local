# Diseño Técnico: `subtitles-dual-pipeline`

- **Change ID:** `subtitles-dual-pipeline`
- **Risk Tier:** `Tier 3`
- **SoT de referencia (solo lectura):** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L5-L152` y `#L296-L326`
- **Decisión de entrevista `OQ-3` (`anchored_only`, `2026-12-30`):** iniciar siempre con Overlay DOM ES5 (`#sub-overlay`) como modo principal —también en fullscreen del contenedor `#player-stage`— y permitir conmutación manual a `<track>` WebVTT con tecla Amarilla (`405`) o ante fullscreen nativo exclusivo de `<video>` (ocultando `#sub-overlay` para evitar duplicados); si el TV ignora `<track>`, revertir a `#sub-overlay` emitiendo `ERR_SUB_TRACK_IGNORED_BY_TV`.

## 1. Pipeline de Normalización en Rust (`rust/src/subtitles.rs`)

### 1.1 Dependencias mínimas
Se agregan en `rust/Cargo.toml`:
- `chardetng = "0.1"` (detección heurística de charset)
- `encoding_rs = "0.8"` (decodificación WHATWG UTF-8 / UTF-16 LE/BE / encodings legacy hacia UTF-8 sin BOM)

### 1.2 Límite de memoria y lectura segura
- Techo duro: `MAX_SUBTITLE_BYTES = 10 * 1024 * 1024` (`10 MB`).
- Si el descriptor externo `subFd` o la pista embebida MP4 `tx3g` supera `10 MB`, se aborta únicamente el subtítulo emitiendo `ERR_SUB_TOO_LARGE` en `warnings` y en el ring buffer de telemetría; **el video continúa reproducible** con `subs_json_url = null` y `subs_vtt_url = null`.

### 1.3 Detección por bytes mágicos (nunca por extensión)
Antes de decodificar texto:
- **VobSub (bitmap):** cabecera `idx` (`# VobSub index file`) o paquete MPEG-PS `0x00 0x00 0x01 0xBA` → `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`.
- **PGS (bitmap):** magic bytes `PG` (`0x50 0x47`) repetidos con estructura de segmento válido o codec ID `S_HDMV/PGS` → `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`.
- **MicroDVD (texto):** patrón inicial `{\d+}{\d+}` tras omitir BOM y espacios → se trata como texto MicroDVD aunque la extensión sea `.sub`.

### 1.4 Sniffing explícito de BOM y decodificación a UTF-8 sin BOM
Orden estricto **antes** de invocar `chardetng`:
1. **UTF-8 BOM (`EF BB BF`):** descarta el BOM y valida/decodifica con `encoding_rs::UTF_8`.
2. **UTF-32 LE BOM (`FF FE 00 00`) y UTF-32 BE BOM (`00 00 FE FF`):** decodificación **manual** en Rust (iterando bloques de 4 bytes, `char::from_u32`, reemplazando code points inválidos o truncados por `U+FFFD` y marcando `had_errors = true`). Obligatorio porque `encoding_rs` implementa solo WHATWG y carece de UTF-32.
3. **UTF-16 LE BOM (`FF FE`) y UTF-16 BE BOM (`FE FF`):** decodifica con `encoding_rs::UTF_16LE` / `UTF_16BE`.
4. **Sin BOM:** intenta validación UTF-8 estricta primero; si falla, invoca `chardetng::EncodingDetector::feed(bytes, true)` + `guess(None, true)` y decodifica con `encoding_rs`.
5. Si hubo fallback heurístico distinto de UTF-8 válido o aparecieron reemplazos `U+FFFD`, registra advertencia `ERR_SUB_ENCODING_FALLBACK` y continúa normalmente.
6. La salida interna y HTTP nunca incluye BOM UTF-8.

### 1.5 Parsers y normalización de cues
Todos los parsers producen `Vec<SubtitleCue>` (`start_ms: u64`, `end_ms: u64`, `text: String`):
- **SRT:** bloques con índice numérico opcional, marcas `HH:MM:SS,mmm --> HH:MM:SS,mmm` (tolerando `.` como separador de milisegundos).
- **WebVTT:** cabecera `WEBVTT`, ignora bloques `NOTE`/`STYLE`/`REGION`, soporta `[HH:]MM:SS.mmm --> [HH:]MM:SS.mmm` y quita settings de posición finales en la línea de tiempo.
- **ASS / SSA:** sección `[Events]`, respeta `Format:` para localizar columnas `Start`, `End` y `Text`; remueve etiquetas de estilo `{...}` y convierte `\N` y `\n` en salto de línea `\n`.
- **MicroDVD:** líneas `{start_frame}{end_frame}texto` (reemplaza `|` por `\n` y remueve `{y:...}`/`{c:...}`).
  - **Precedencia de FPS:**
    1. Cabecera `{1}{1}<fps>` válida (`fps > 0.0`).
    2. FPS nominal CBR del contenedor (`MediaInspection.nominal_fps > 0.0 && !MediaInspection.is_vfr`).
    3. Valor por defecto `23.976`, emitiendo **`WARN_SUB_MICRODVD_FPS_FALLBACK`**.
- **Post-procesado:** descarta cues vacíos o con `end_ms <= start_ms`, ordena por `(start_ms, end_ms)`. Si el resultado tiene `0` cues válidos, emite `ERR_SUB_PARSE_EMPTY` y deshabilita subtítulos manteniendo el video reproducible.

### 1.6 Serialización dual
- **JSON (`/media/<sid>/subs.json`):** `{"cues":[[start_ms,end_ms,"text"],...]}` en UTF-8 sin BOM, `Content-Type: application/json; charset=utf-8`, `Cache-Control: no-store`.
- **WebVTT (`/media/<sid>/subs.vtt[?offset_ms=<int>]`):** prefijo literal `WEBVTT\n\n`, timestamps `HH:MM:SS.mmm --> HH:MM:SS.mmm`, `offset_ms` entero con signo (con saturación `>= 0 ms` y descarte de cues que queden con `end_ms == 0` o invertidos), `Content-Type: text/vtt; charset=utf-8`, `Cache-Control: no-store`.

## 2. Subtítulos Embebidos MP4 `tx3g` y Precedencia (`rust/src/mp4_inspector.rs`)

- Exponer en `MediaInspection`:
  - `nominal_fps: f64`
  - `is_vfr: bool`
  - `tx3g_tracks: Vec<Mp4Tx3gTrackInfo>` (con `track_id`, `language: Option<String>` decodificado de los `3×5` bits ISO-639-2 de `mdhd`, `timescale`, tabla de samples `offset`/`size`/`start_ms`/`end_ms`).
- **Precedencia de selección:**
  1. Subtítulo externo seleccionado por el usuario (`subFd >= 0`) prevalece siempre sobre cualquier pista embebida.
  2. Si no hay subtítulo externo y hay pistas `tx3g`, se prioriza la primera pista con etiqueta `es` o `spa`; si ninguna coincide, la primera pista compatible.
- **Lectura en lotes `pread64`:** agrupa samples contiguos o cercanos dentro del techo de `<= 10 MB` acumulados (exceso → `ERR_SUB_TOO_LARGE`). Cada sample `tx3g` quita el prefijo big-endian de 2 bytes (longitud del texto UTF-8/UTF-16 con BOM) y descarta cajas de estilo posteriores (`styl`, `hlit`, `hclr`, etc.).
- **Nota explícita de alcance (Orden 2):** la extracción de pistas MKV (`S_TEXT/UTF8`, `S_TEXT/ASS`, `S_TEXT/SSA`) y la detección de `S_HDMV/PGS`/`S_VOBSUB` embebidos en MKV se activan al aterrizar `matroska-demuxer` en `mkv-virtual-hls-and-fallbacks`.

## 3. Integración JNI, SAF y Rutas HTTP (`saf_io.rs`, `jni_bridge.rs`, `http_server.rs`)

- `OwnedSafPair::into_validated_pair()` adopta ambos descriptores en `OwnedFd` como primera operación (manteniendo `duplicate_fd` → `ERR_SAF_FD_NOT_REGULAR` y cierre de `subFd` si `videoFd` es inválido). Ya **no** descarta `subFd` ni emite `WARN_SUB_IGNORED_IN_ACTIVE` cuando el pipeline real de subtítulos está activo.
- `core_load_media_with_pair`:
  - Si hay `subFd` válido, lee y normaliza con techo `10 MB`; si falla con `ERR_SUB_*`, registra la advertencia/error en `warnings` + telemetría y **no** aborta la carga del video (la sesión se activa igual con `subtitles = None`).
  - Si no hay `subFd` y existen pistas `tx3g`, extrae la pista prioritaria con la misma tolerancia a fallos.
  - Si `subtitles` es `Some(doc)`, `SessionDto` expone `subs_json_url: Some("/media/<sid>/subs.json")` y `subs_vtt_url: Some("/media/<sid>/subs.vtt")`.
- `http_server.rs`:
  - Nuevas rutas `GET /media/:sid/subs.json` y `GET /media/:sid/subs.vtt` (parseando query param opcional `offset_ms=<i64>`).
  - Precedencia estándar: `410 Gone` si `<sid>` no coincide o estado `Empty`; `404 Not Found` si no hay subtítulos activos en la sesión; `405 Method Not Allowed` si método distinto de `GET`/`HEAD`.
  - Ambas rutas **no** adquieren el semáforo de `8` conexiones de streaming multimedia para que nunca queden bloqueadas por descargas de video.

## 4. Cliente Web ES5 (`web/index.html`)

- **Compatibilidad ES5 estricta:** solo `var`, `function`, `XMLHttpRequest` con `timeout = 5000`, cero arrow functions, `let`/`const`, `Promise`, `fetch` o template literals.
- **Carga y búsqueda binaria:**
  - Al aplicar una sesión con `subs_json_url`, solicita el JSON vía XHR.
  - Almacenamiento en arreglo de cues `[start_ms, end_ms, text]`.
  - Consulta en `O(log N)` usando `Math.floor(currentTime * 1000) + baseTimeOffsetMs - subOffsetMs`, con **retroceso lineal** mientras el índice anterior mantenga cues solapados (`end_ms >= nowMs`). (`baseTimeOffsetMs` queda preparado en `0` para `fmp4_progressive` `?t=` en Orden 2.)
  - Actualización dual: `video.ontimeupdate` + `setInterval(..., 100)`.
- **Seguridad anti-XSS:** `#sub-overlay` renderiza exclusivamente con `document.createTextNode` / `textContent` (saltos `\n` convertidos a elementos `<br>`), prohibiendo `innerHTML` crudo para que etiquetas `<i>`/`<script>` nunca se interpreten como HTML.
- **Menú D-Pad y tecla Amarilla (`405`):**
  - Abre/cierra un panel ligero `#sub-menu` navegable con D-Pad (`Arriba`/`Abajo`/`OK`/`Return`) con opciones:
    - `Modo`: `Overlay` ↔ `<track>`
    - `Tamaño`: `S` / `M` / `L` (aplica clases CSS2.1 en `#sub-overlay`; en `<track>` informa que el tamaño depende del TV)
    - `Desfase`: `±0.5 s` (`±500 ms`; en `Overlay` ajusta `subOffsetMs` en vivo; en `<track>` recarga `/media/<sid>/subs.vtt?offset_ms=<int>`)
- **Distinción fullscreen y fallback `<track>`:**
  - Fullscreen sobre `#player-stage` mantiene `#sub-overlay` activo.
  - Conmutación manual a `<track>` o evento de fullscreen nativo exclusivo de `<video>` (`document.webkitFullscreenElement === video` / `video.webkitDisplayingFullscreen`) oculta `#sub-overlay`, asegura un único elemento `<track kind="subtitles" default>` con `src = subs_vtt_url` y fuerza `video.textTracks[0].mode = 'showing'`.
  - Disparadores de **`ERR_SUB_TRACK_IGNORED_BY_TV`**: ausencia de `video.textTracks`, `textTracks.length === 0`, excepción al asignar `mode = 'showing'`, o reversión manual desde `<track>` a `Overlay` cuando el usuario no ve cues. En cualquiera de esos casos revierte inmediatamente a `#sub-overlay` y envía `POST /api/telemetry` con código `ERR_SUB_TRACK_IGNORED_BY_TV`.

## 5. Selector SAF Opcional en Android (`android/**`)

- **`ILanStreamService.aidl`:** actualiza `loadMedia` a:
  `String loadMedia(in ParcelFileDescriptor videoPfd, String fileName, in ParcelFileDescriptor subPfd, String subFileName);`
- **`LanStreamService.kt`:**
  - Verifica `isEngineInitialized()` antes de llamar `detachFd()` sobre `videoPfd` y sobre `subPfd`.
  - Si `videoPfd` falla o el motor no está inicializado, cierra ambos PFDs no detached para cero fugas.
  - Si `subPfd != null` y ambos son detached correctamente, delega `(videoFd, fileName, subFd, subFileName)` al motor nativo; si `subPfd == null`, pasa `(-1, null)`.
- **`MainActivity.kt` / `LanStreamUiState.kt` / `SafDocumentHelper.kt`:**
  - Agrega botón opcional "Elegir subtítulo (opcional)" (`ACTION_OPEN_DOCUMENT` `*/*`) y acción para quitar subtítulo seleccionado.
  - Reutiliza la lógica segura de `SafDocumentHelper` (`takePersistableUriPermission` + `WARN_SAF_NON_PERSISTABLE`, `ERR_SAF_OPEN_FAILED`, `ERR_SAF_PERMISSION_REVOKED`, cierre en `.use {}`/`finally`).

## 6. Impacto sobre Contrato Previo (`WARN_SUB_IGNORED_IN_ACTIVE`)

- Durante `Active Increment`, `specs-workspace/specs/rust-http-mp4-engine.feature` (`@sc-rust-http-mp4-engine-22`) y los tests de `rust/src/saf_io.rs:400` y `rust/src/jni_bridge.rs:725,734` verificaban que `subFd` válido emitiera `WARN_SUB_IGNORED_IN_ACTIVE`.
- Al activar `subtitles-dual-pipeline`, `subFd` se procesa realmente y ya **no** emite `WARN_SUB_IGNORED_IN_ACTIVE`.
- `T5` actualiza los tests unitarios de `rust/src/saf_io.rs` y `rust/src/jni_bridge.rs`.
- **Conflicto de lock explícito:** `rust/tests/bdd.rs` y `rust/tests/bdd/steps.rs` están en `locked_paths_during_apply`. Por lo tanto, no se editan durante `spec-apply`; se documenta en `STEP_GLOBS_NOTES` para que `@s1-pilot` / Goldfish / conciliación de corpus gestionen la actualización de `@sc-rust-http-mp4-engine-22` de forma controlada sin violar el lock.
