# Lineamientos del Proyecto — Vid2Local

Guía del plano blando (Soft Plane) derivada del blueprint arquitectónico y las decisiones de onboarding. Los invariantes duros en `.unchained/invariants.yaml` y `.agents/rules/` siempre prevalecen.

## Prefer

- **Arquitectura híbrida Kotlin + Rust con separación de procesos:** alojar `LanStreamService` y `liblanstream.so` en un proceso aislado (`android:process=":server"`), manteniendo el proceso UI (Jetpack Compose) libre de lógica multimedia y sin transferir bytes de video por JNI.
- **JNI directo y acotado:** usar el crate `jni` con `<10` funciones de control, `std::panic::catch_unwind` obligatorio en cada punto de entrada y sondeo no bloqueante (250–500 ms) desde Kotlin sin adjuntar hilos de Rust a la JVM.
- **Motor Rust en memoria acotada:** `tokio` + `hyper` (`http1_only`) + `axum`, `OwnedFd` + `fstat64` (`S_IFREG`) + lectura stateless `pread64` (`FileExt::read_at`) en `spawn_blocking` con pool reutilizable de chunks de 256 KB (`<= 4 MB` RAM) y semáforo de 8 conexiones multimedia concurrentes (`503 Retry-After: 1`).
- **Remuxing sin transcodificación y subtítulos normalizados:** `shiguredo_mp4` para Virtual Fast-Start MP4 (`stco` → `co64` >4 GB), `matroska-demuxer` + muxer MPEG-TS propio (188 bytes, segmentos 2–4 s IDR `<15 MB`) para Virtual VOD HLS v3, y `chardetng` + `encoding_rs` hacia UTF-8 sin BOM (`/subs.json` + `/subs.vtt`).
- **Observabilidad sin caja negra:** buffer circular de 500 eventos en Rust, `android_logger::init_once` hacia Logcat y panel diagnóstico `ERR_*` tanto en Android como en el navegador del TV.
- **Supervivencia Android 13–16 / Samsung One UI:** `ForegroundService` tipo `connectedDevice`, `POST_NOTIFICATIONS`, `PARTIAL_WAKE_LOCK` (temporizador renovable y liberación por inactividad), `WIFI_MODE_FULL_LOW_LATENCY`, auditoría `isIgnoringBatteryOptimizations`, `ConnectivityManager.NetworkCallback` IPv4, `networkSecurityConfig` cleartext LAN y SAF `ACTION_OPEN_DOCUMENT` (`*/*`) + `takePersistableUriPermission` + `detachFd()`.
- **Cliente web legacy autocontenido en `/`:** mismo origen sin CORS, `Cache-Control: no-store`, HTML5 + CSS2.1 + ES5 estricto (`"use strict";`, `var`, `function () {}`, `XMLHttpRequest` con timeout), D-Pad + Pointer, subtítulos duales (Overlay DOM ES5 + fallback `<track>` WebVTT), `CAPABILITY_PROBE` + `POST /api/telemetry` y watchdog de 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`).
- **Fallo determinista:** abortar con códigos `ERR_*` accionables ante medios fuera de la frontera sin transcodificación.
- **Alineación BDD y memoria:** specs vivas en `specs-workspace/specs/` consumidas directamente por `cucumber-rs` (`**/tests/bdd.rs`); consultar memoria de Unchained siempre con `--phase <fase>`.

## Avoid

- **Transcodificación y alcance externo:** recodificar video/audio, acceso remoto fuera de la LAN, catálogos multi-película y protocolos propietarios (Chromecast, AirPlay, DLNA/UPnP).
- **Antipatrones FFI e I/O:** `UniFFI`/JNA (`libjnidispatch.so`), reabrir `/proc/self/fd/N` o rutas absolutas desde Rust, `lseek+read`, `mmap()` sobre películas de gigabytes y `sendfile(2)`.
- **Librerías y crates descartados:** `MediaMuxer` / `FragmentedMp4Muxer`, `NanoHTTPD`, `Ktor CIO`, `tiny_http` y el crate independiente `tokio-sync` (usar `tokio::sync` integrado).
- **APIs Android obsoletas o con cuota:** tipos FGS `dataSync`, `mediaProcessing` o `shortService`; `WIFI_MODE_FULL_HIGH_PERF`; `WifiManager.getConnectionInfo().getIpAddress()`.
- **Incompatibilidades de protocolo LAN:** TLS/HTTPS autofirmado en LAN, HTTP/2 o HTTP/3 obligatorios y compresión HTTP (`gzip`/`deflate`) sobre rutas `/media/*`.
- **Sintaxis moderna en el cliente del TV:** `let`, `const`, funciones flecha (`=>`), `Promise`, `async/await`, `fetch()`, template literals, destructuring, `class`, `Array.prototype.includes`, `Object.assign`, CSS Grid, variables `--var`, `gap` y `aspect-ratio`.
- **Desalineación de gobernanza:** duplicar carpetas `features/`, fabricar comandos en `.unchained/invariants.yaml` o editar `sot.md` fuera de `/spec-roadmap`.

## Context-Dependent

- **Plan B C++/NDK (`libavformat` vía `rsmpeg` bajo LGPLv2.1):** evaluar únicamente si pruebas reales con MKV del usuario exceden el subconjunto soportado por `matroska-demuxer`, compilado con `--disable-encoders --disable-decoders --disable-gpl`.
- **Fallbacks MKV sin HLS nativo:** si el navegador rechaza MKV directo y `.m3u8`, evaluar fMP4 progresivo (`?t=`) o reempaquetado temporal a MP4 Fast-Start en caché UFS 2.2 (sin recodificar), validando en TV real.
- **Zonas `[Requiere prueba en TV real]`:** reproducción directa de MKV, passthrough de AC-3/E-AC-3, soporte de `.m3u8` en navegador webOS/NetCast y superposición DOM sobre `<video>` en pantalla completa; validar con telemetría antes de asumir soporte universal.
- **FGS `specialUse`:** alternativa aceptable únicamente para una APK estrictamente privada instalada por sideload fuera de Google Play Store.
