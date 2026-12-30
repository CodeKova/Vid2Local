# Source of Truth — Vid2Local (`vid2local-lan-v1`)

> **Estado:** Compuerta Humana CFF aprobada (`human_authorized` por `CodeKova`, Risk Tier `3`). El diseño técnico detallado, la matriz de trade-offs subordinados y la revisión Goldfish paralela (`goldfish-review.md`) se completan en **Fase 3 tras el corte limpio `/clear`**.

<!-- sot:section id="shared-architecture" -->
## Arquitectura Compartida {#shared-architecture}

Heredada de `ADR-0001` (`.unchained/memory/adrs/ADR-0001-arquitectura-hibrida-kotlin-y-rust-via-jni-directo-sin-transcodi.md`), `.unchained/project-guidelines.md` y el blueprint técnico de Vid2Local:

- **Topología de dos procesos:** UI principal en Kotlin + Jetpack Compose (Material 3 `edge-to-edge`) aislada por Binder IPC (`ServiceConnection`, polling `250–500 ms` solo con UI visible) respecto al proceso ligero `android:process=":server"` que aloja `LanStreamService` (`ForegroundService` tipo `connectedDevice`) y `liblanstream.so` sin contextos GPU/UI.
- **Puente JNI directo:** crate `jni` sin UniFFI/JNA (`libjnidispatch.so`), `<10` funciones de control, cero bytes de video cruzando JNI, `std::panic::catch_unwind` obligatorio en cada punto de entrada y sin adjuntar hilos de Rust a la JVM.
- **Frontera física sin transcodificación:** compatibilidad transversal segura = H.264/AVC 8-bit (`BP`/`MP`/`HP` ≤ L4.1 en modelos FHD antiguos, ≤ L4.2 en generaciones posteriores) + audio AAC-LC o MP3. Todo flujo incompatible (H.264 10-bit Hi10P, AV1 legacy, HEVC/VP9 rechazado por `canPlayType`, AAC Main `AudioObjectType = 1`, DTS/TrueHD sin pista alternativa, AVI/WMV o subtítulos PGS/VobSub) aborta de forma determinista con código `ERR_*`.
- **Regla determinista para passthrough AC-3/E-AC-3 (ancla de `OQ-2`):** ante pistas AC-3 o E-AC-3 (`[Requiere prueba en TV real]`), priorizar siempre pista secundaria AAC-LC/MP3 si el archivo es multipista; si AC-3/E-AC-3 es la única pista, sondear `canPlayType` en `CAPABILITY_PROBE` del TV y abortar con `ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED` si el navegador no declara soporte.
- **Fronteras `AP-002`:**
  - `objective`: Construir Vid2Local (servidor LAN Android 1080p sin transcodificación hacia navegadores legacy de Smart TV).
  - `artifacts_allowed`: `specs-workspace/**`, `.unchained/invariants.yaml` (solo cuando existan `Cargo.toml`/`build.gradle.kts`), código Rust/Android/Web y tests/BDD del repositorio.
  - `artifacts_forbidden`: `.agents/rules/**`, `.unchained/memory/adrs/**` (sin ADR superador), APKs firmados de producción o rutas fuera del repositorio.
  - `release_actions`: `human_only`.
- **`Non-goals` aprobados (`because` obligatorio):**
  1. Cero transcodificación de video o audio, `because` degrada batería/térmica del Galaxy A53 y rompe el contrato determinista de abortar con `ERR_*`.
  2. Sin acceso remoto fuera de la LAN ni TLS/HTTPS autofirmado, `because` navegadores Smart TV legacy rechazan certificados locales y suites criptográficas actuales.
  3. Sin catálogo multi-película ni protocolos propietarios (Chromecast, AirPlay, DLNA/UPnP), `because` el alcance es 1 película + 1 subtítulo preseleccionado vía HTTP/1.1 en el navegador del TV.
  4. Sin `MANAGE_EXTERNAL_STORAGE` ni requisitos de Google Play Store, `because` la APK es privada/sideload y lee solo mediante descriptores SAF persistentes (`detachFd()`).
- **Premortem aprobado (*Consider-the-Opposite*):**
  1. *Brecha navegador TV vs reproductor nativo* (pantalla negra con audio, `#sub-overlay` oculto en fullscreen, rechazo `.m3u8`/MKV) → mitigado por `CAPABILITY_PROBE`, watchdog 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`), subtítulos duales y panel `ERR_*` en el TV.
  2. *Ahorro energético agresivo en Samsung One UI (Android 13–16)* → mitigado por `:server`, `connectedDevice`, `PARTIAL_WAKE_LOCK`, `WIFI_MODE_FULL_LOW_LATENCY`, auditoría `isIgnoringBatteryOptimizations` (`ERR_AND_BATTERY_RESTRICTED`) y `Service.onTimeout` (`ERR_AND_FGS_TIMEOUT`).
  3. *Biblioteca real y Wi-Fi 2.4 GHz* → mitigado por rechazo determinista `ERR_MEDIA_*` y detección `ERR_NET_THROUGHPUT_STALL`.
- **Pendiente de Fase 3 (post-`/clear`):** completar contratos internos detallados por módulo, trade-offs `Opción 1 / Opción 2 / Opción 3` no rankeados si aplica y auditoría Goldfish paralela (Tier 3).
<!-- /sot:section -->

<!-- sot:increment id="rust-http-mp4-engine" -->
### `rust-http-mp4-engine`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "A53 -> TV legacy"
  outcomes:
    - {id: OUT-1, observable: "206/416/HEAD pread64 256KB y co64"}
    - {id: OUT-2, observable: "ERR_MEDIA_* y 503 >8 sockets"}
  non_goals:
    - {rule: "Sin transcodificar", because: "Bateria y ERR_*"}
  falsified_by: ["co64 >4GB o RAM >4MB"]
  authority_boundaries:
    objective: "Motor Rust HTTP/MP4"
    artifacts_allowed: ["specs-workspace/**","rust/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Active Increment` (Orden 1 | Depende de: ninguna).
- **Alcance CFF aprobado:** biblioteca nativa `liblanstream.so`; encapsulación de `raw_fd` SAF en `OwnedFd::from_raw_fd` → `Arc<File>` validado con `fstat64` (`S_IFREG`, longitud `u64`, `ERR_SAF_FD_NOT_REGULAR`); lectura stateless `pread64` (`FileExt::read_at`) en `spawn_blocking` con pool reutilizable de 256 KB (`<=4 MB` RAM); servidor Hyper `http1_only(true)` + Axum conforme a RFC 9110 (`HEAD`, `206` simple y `multipart/byteranges`, `416` con `bytes */<total>`, `ETag`/`If-Range`, sin compresión en `/media/*`, `Cache-Control: no-store` en `/`, rutas versionadas `/media/<sid>/*`); clasificación `EPIPE`/`ECONNRESET` como `DEBUG: CLIENT_SEEK_ABORT`; semáforo de 8 conexiones multimedia concurrentes (`503` + `Retry-After: 1` → `ERR_HTTP_MAX_CONNS`); inspector de códecs y frontera sin transcodificación (`ERR_MEDIA_*`); Direct Play MP4 Fast-Start y Virtual Fast-Start MP4 (`shiguredo_mp4`, reescritura en RAM con promoción automática `stco` → `co64` >4 GB); ring buffer de 500 eventos; puente JNI directo (`<10` funciones, `catch_unwind`, `android_logger::init_once` bajo `cfg(target_os = "android")`); harness BDD `cucumber-rs` (`**/tests/bdd.rs`) enlazado a `specs-workspace/specs/`.
- **Fronteras `AP-002` completas:** ver `shared-architecture` (incluye `.unchained/invariants.yaml` al aterrizar `Cargo.toml`; prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repo).
- **Estado técnico:** *Detalles de diseño interno pendientes de Fase 3 tras `/clear`.*
<!-- /sot:increment -->

<!-- sot:increment id="legacy-tv-web-client" -->
### `legacy-tv-web-client`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "TV legacy webOS/Tizen"
  outcomes:
    - {id: OUT-1, observable: "HTML5+ES5 unico en / con D-Pad"}
    - {id: OUT-2, observable: "CAPABILITY_PROBE y watchdog 3s"}
  non_goals:
    - {rule: "Sin ES6+ ni CDN", because: "Chromium 26-53"}
  falsified_by: ["Error JS o pantalla negra muda"]
  authority_boundaries:
    objective: "Cliente web TV ES5"
    artifacts_allowed: ["specs-workspace/**","web/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Active Increment` (Orden 2 | Depende de: `rust-http-mp4-engine`).
- **Alcance CFF aprobado:** documento único HTML5 + CSS2.1 + ES5 estricto (`"use strict";`, `var`, `function () {}`, sin `let`/`const`/`=>`/`Promise`/`fetch`/CSS Grid/`--var`/`gap`/`aspect-ratio`) servido en `/` desde el mismo origen sin CORS ni `crossorigin`; botón central preenfocado y gesto único OK (`13`) → `video.play()` + subtítulos + fullscreen sobre `#player-stage` probando prefijos estándar/`webkit`/`moz`/`ms`; navegación Pointer + 5-Way (`37–40`, `13`, `415`/`19`/`10252`/`32`, `412`/`417`, `413`, `461`/`27`/`8`, Amarilla `405`, Azul `406`/Info `457`); `CAPABILITY_PROBE` + eventos (`loadedmetadata`, `playing`, ráfagas `waiting`/`stalled`, `seeked`, `window.onerror` → `ERR_TV_JS_RUNTIME`, `video.onerror` con `MediaError.code` 1–4 y `err.message || ""`) vía `XMLHttpRequest` con timeout a `POST /api/telemetry`; watchdog de 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`); panel diagnóstico `ERR_*` de alto contraste en el TV.
- **Default técnico anclado (`OQ-4`):** perfil seguro de referencia H.264 8-bit ≤ L4.1 / 20 Mbps / 30p (advertencia ante >20 Mbps o 60p en TVs ≤2015) y mapeo base `461`/`27`/`8` para volver/cerrar diagnóstico; los límites exactos de 60p/bitrate en NetCast y teclas Return de otros fabricantes se ajustan tras prueba real vía telemetría.
- **Estado técnico:** *Detalles de diseño interno pendientes de Fase 3 tras `/clear`.*
<!-- /sot:increment -->

<!-- sot:increment id="android-server-survival-saf" -->
### `android-server-survival-saf`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "A53 One UI"
  outcomes:
    - {id: OUT-1, observable: ":server connectedDevice y Locks"}
    - {id: OUT-2, observable: "SAF detachFd e IPC 500ms"}
  non_goals:
    - {rule: "Sin Play", because: "APK privada SAF"}
  falsified_by: ["One UI mata :server"]
  authority_boundaries:
    objective: "App :server SAF"
    artifacts_allowed: ["specs-workspace/**","android/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Active Increment` (Orden 3 | Depende de: `rust-http-mp4-engine`, `legacy-tv-web-client`).
- **Alcance CFF aprobado:** app Kotlin + Jetpack Compose Material 3 (`Scaffold` `edge-to-edge`); servicio `LanStreamService` en `android:process=":server"` (`exported="false"`, `foregroundServiceType="connectedDevice"`); permisos `INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`, `CHANGE_NETWORK_STATE`, `CHANGE_WIFI_STATE`, `WAKE_LOCK`, `POST_NOTIFICATIONS`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_CONNECTED_DEVICE`; inicio solo desde Activity visible; `Service.onTimeout` defensivo cerrando sockets (`ERR_AND_FGS_TIMEOUT`); re-publicación si se desliza la notificación; `PARTIAL_WAKE_LOCK` renovable y `WIFI_MODE_FULL_LOW_LATENCY` liberados en `onDestroy()`; auditoría `PowerManager.isIgnoringBatteryOptimizations` (`ERR_AND_BATTERY_RESTRICTED`); `ConnectivityManager.NetworkCallback` `TRANSPORT_WIFI` (`LinkProperties.linkAddresses`, bind `0.0.0.0:8080` con reintento `8081–8090`, `ERR_NET_WIFI_DROPPED` en `onLost`); `networkSecurityConfig` cleartext LAN; SAF `ACTION_OPEN_DOCUMENT` (`*/*`) + `takePersistableUriPermission` + `detachFd()`; polling IPC `250–500 ms` desde UI visible y compilación `cargo-ndk` (`arm64-v8a`, perfil release compacto).
- **Estado técnico:** *Detalles de diseño interno pendientes de Fase 3 tras `/clear`.*
<!-- /sot:increment -->

<!-- sot:increment id="subtitles-dual-pipeline" -->
### `subtitles-dual-pipeline`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "Subtitulo externo"
  outcomes:
    - {id: OUT-1, observable: "UTF-8 sin BOM JSON y VTT"}
    - {id: OUT-2, observable: "Overlay ES5 y <track>"}
  non_goals:
    - {rule: "Sin OCR PGS", because: "Cero transcode"}
  falsified_by: ["Overlay oculto o 0 cues"]
  authority_boundaries:
    objective: "Subtitulos duales"
    artifacts_allowed: ["specs-workspace/**","rust/**","web/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Next Increment` (Orden 1 | Depende de: `legacy-tv-web-client`, `android-server-survival-saf`).
- **Alcance CFF aprobado:** detección heurística de charset con `chardetng` + `encoding_rs` y conversión a UTF-8 sin BOM (`SRT`/`ASS`/`SSA`/`WebVTT`/`MicroDVD` con FPS del video); entrega dual en mismo origen (`/media/<sid>/subs.json` para `#sub-overlay` con `ontimeupdate` + `setInterval(..., 100)`, búsqueda binaria `O(log N)` y ajuste de tamaño/desfase `±0.5 s`; `/media/<sid>/subs.vtt` con `text/vtt; charset=utf-8` y cabecera `WEBVTT\n\n` para `<track>` forzando `mode = 'showing'`); extracción de subtítulos de texto embebidos MP4 `tx3g` y MKV; aborto determinista de PGS/VobSub (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`), aviso `ERR_SUB_ENCODING_FALLBACK` y `ERR_SUB_PARSE_EMPTY`.
- **Default técnico anclado (`OQ-3`):** iniciar siempre con Overlay DOM ES5 (`#sub-overlay`) como modo principal y permitir conmutación a `<track>` WebVTT con tecla Amarilla (`405`) o pantalla completa nativa (ocultando `#sub-overlay` para evitar duplicados); si el TV ignora `<track>`, revertir a Overlay y emitir `ERR_SUB_TRACK_IGNORED_BY_TV`. La visibilidad real en fullscreen se confirma en TV físico.
- **Estado técnico:** *Detalles de diseño interno pendientes de Fase 3 tras `/clear`.*
<!-- /sot:increment -->

<!-- sot:increment id="mkv-virtual-hls-and-fallbacks" -->
### `mkv-virtual-hls-and-fallbacks`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "MKV H.264 + AAC"
  outcomes:
    - {id: OUT-1, observable: "HLS v3 TS 2-4s IDR <15MB"}
    - {id: OUT-2, observable: "Fallback MP4 o fMP4 ?t="}
  non_goals:
    - {rule: "No recodificar", because: "Frontera ERR_*"}
  falsified_by: ["MKV/HLS fallan en TV"]
  authority_boundaries:
    objective: "Remux MKV HLS v3"
    artifacts_allowed: ["specs-workspace/**","rust/**","web/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Next Increment` (Orden 2 | Depende de: `rust-http-mp4-engine`, `legacy-tv-web-client`).
- **Alcance CFF aprobado:** parseo EBML (`SegmentInfo`, `Tracks`, `CodecPrivate`, `Cues`) con `matroska-demuxer` + empaquetador MPEG-TS propio (paquetes de 188 bytes, `PAT`/`PMT`/`PES`, AVCC → Annex-B con SPS/PPS antes del IDR, AAC crudo → ADTS 7 bytes) sintetizando en RAM playlist Virtual VOD HLS v3 (`#EXT-X-VERSION:3`, `#EXT-X-PLAYLIST-TYPE:VOD`, `#EXT-X-ENDLIST`, sin `EXT-X-MEDIA` ni `EXT-X-INDEPENDENT-SEGMENTS`, segmentos de `2–4 s` `<15 MB` con duración coincidente A/V); aviso/error `ERR_MEDIA_MKV_NO_CUES` si falta `Cues`; fallbacks sin transcodificación (reempaquetado temporal explícito a MP4 Fast-Start en caché UFS 2.2 y fMP4 progresivo `?t=` con `Accept-Ranges: none`); validación empírica en TV real vía telemetría.
- **Default técnico anclado (`OQ-1`):** cascada determinista (1) Virtual VOD HLS v3 si `canPlay.hls_native` no está vacío; (2) si el navegador rechaza `.m3u8`, probar Direct Play MKV solo si `canPlay.mkv` es positivo; (3) fallback pragmático a reempaquetado temporal MP4 Fast-Start en caché UFS 2.2 o fMP4 progresivo `?t=` (`[Requiere prueba en TV real]`).
- **Estado técnico:** *Detalles de diseño interno pendientes de Fase 3 tras `/clear`.*
<!-- /sot:increment -->
