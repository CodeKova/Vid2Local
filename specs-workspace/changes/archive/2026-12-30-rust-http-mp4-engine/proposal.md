# Proposal: `rust-http-mp4-engine`

**Risk Tier:** Tier 3
**Horizon:** `Active Increment` (`now` — Orden 1 | Depende de: ninguna)
**Intent Anchor:** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L154-L200` (`intent_hash: 8f57cb556a5af9fb8ac511a20647a06916e2f167283fd1134e468da42532e521`) | `decision-log.yaml` (`DEC-01..DEC-08`)

## Why

Vid2Local necesita un motor nativo en Rust (`liblanstream.so`) capaz de servir películas MP4 1080p por LAN hacia navegadores legacy de Smart TV (webOS/NetCast, Tizen, Vewd) sin transcodificación ni pausas de GC de la JVM. El plano de datos debe operar en memoria acotada (`<= 4 MB` en buffers de lectura), exponer HTTP/1.1 estricto RFC 9110 sobre descriptores SAF de solo lectura (`pread64`) y fallar de forma determinista con códigos `ERR_*` ante medios fuera de frontera.

## What Changes

- Crear el crate Rust `rust/` (`liblanstream.so`, perfil release `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "unwind"`, `strip = "none"`) con `build.rs` que embebe `../web/index.html` o un fallback HTML5/ES5 mínimo con marcador `/*__VID2LOCAL_SESSION_JSON__*/null`.
- Implementar puente JNI directo (`7` funciones, sin `cacheDir`, `catch_unwind`, `android_logger::init_once` bajo `cfg(target_os = "android")`, cero bytes de video por JNI).
- Implementar propiedad SAF (`OwnedFd` + `fstat64` `S_IFREG` `st_size > 0`) y pool reutilizable `pread64` (`12 × 256 KB = 3 MB <= 4 MB` RAM).
- Implementar servidor Hyper `http1_only(true)` + Axum (RFC 9110: `HEAD`, `200`/`206`/coalescing/`multipart/byteranges`, `416`, `410`, `415`, `ETag`/`If-Range`, semáforo `8` streams → `503`/`ERR_HTTP_MAX_CONNS`, `EPIPE`/`ECONNRESET` → `CLIENT_SEEK_ABORT`, `POST /api/telemetry <= 16 KB` y `CAPABILITY_PROBE`).
- Implementar `mp4_inspector`, `virtual_faststart` (`shiguredo_mp4`, promoción `stco` → `co64`, priorización multipista AAC-LC/MP3) y ring buffer de `500` eventos.
- Incorporar suite de integración y harness `cucumber-rs` (`rust/tests/bdd.rs`) enlazado a `specs-workspace/specs/`.

## Non-goals

- Cero transcodificación de video o audio, `because` degrada batería/térmica del Galaxy A53 y rompe el contrato determinista `ERR_*` (`DEC-02`).
- Sin TLS/HTTPS ni acceso fuera de LAN ni CORS, `because` Smart TVs legacy rechazan certificados autofirmados y el servicio es mismo origen (`DEC-02`, `DEC-04`).
- Sin subtítulos (`subs.json`/`subs.vtt`) ni MKV/HLS v3 en este incremento, `because` pertenecen a `Next Increment` (`DEC-03`).
- Sin `cache_mp4` temporal en disco ni parámetro `cacheDir`, `because` quedó descartado por `DEC-08`.
- Sin cliente web completo (`web/index.html`) ni código Android (`android/`), `because` corresponden a Orden 2 y Orden 3 (`AP-002`).

## Falsified by

- Cualquier archivo > 4 GB que no promueva `stco` a `co64` en cascada o filtre bytes de `moov` original al cruzar a `mdat`.
- Pool de buffers `pread64`/streaming que supere `4 MB` de RAM o fuga de `OwnedFd` / `panic` cruzando JNI.
- `9.ª` conexión multimedia simultánea aceptada sin `503` + `Retry-After: 1`, o `nativeStopServer()` tardando `> 2 s` con cliente colgado.

## Open Questions

- **OQ-2 (Passthrough AC-3/E-AC-3 en navegador TV real):** `kind: technical_default` | `owner: CodeKova` | `trigger: validación canPlay.ac3 / canPlay.eac3 en TV real` | `anchor_ref: specs-workspace/artifacts/vid2local-lan-v1/sot.md#shared-architecture`. Resuelta operativamente en este incremento mediante carga `LoadedProvisional` + evaluación en `CAPABILITY_PROBE` (`415` si no soportado) y priorización de pista secundaria AAC-LC/MP3 en `virtual_faststart_mp4`.
