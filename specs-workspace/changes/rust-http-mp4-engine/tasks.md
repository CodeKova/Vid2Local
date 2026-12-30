# Tasks: `rust-http-mp4-engine`

## Parallel Execution Plan

| Wave | Lane | Tasks | Exclusive files | Depends on |
| :--- | :--- | :--- | :--- | :--- |
| Wave 0 | `w0-core` | T0 | `rust/Cargo.toml`, `rust/Cargo.lock`, `rust/build.rs`, `rust/src/lib.rs`, `rust/src/types.rs`, `rust/src/saf_io.rs`, `rust/src/telemetry_ring.rs`, `rust/src/mp4_inspector.rs`, `rust/src/virtual_faststart.rs`, `rust/src/http_server.rs`, `rust/src/jni_bridge.rs` | — |
| Wave 1 | `w1-saf-io` | T1 | `rust/src/saf_io.rs` | w0-core |
| Wave 1 | `w1-telemetry` | T2 | `rust/src/telemetry_ring.rs` | w0-core |
| Wave 1 | `w1-inspector` | T3 | `rust/src/mp4_inspector.rs` | w0-core |
| Wave 1 | `w1-faststart` | T4 | `rust/src/virtual_faststart.rs` | w0-core |
| Wave 2 | `w2-http` | T5 | `rust/src/http_server.rs` | w1-saf-io, w1-telemetry, w1-inspector, w1-faststart |
| Wave 2 | `w2-jni` | T6 | `rust/src/jni_bridge.rs` | w1-saf-io, w1-telemetry, w1-inspector, w1-faststart |
| Wave 3 | `w3-bdd-int` | T7, T8 | `rust/tests/http_integration.rs`, `rust/tests/bdd.rs`, `rust/tests/bdd/steps.rs` | w2-http, w2-jni |

Parallelism: 4 lanes — Wave 0 fija contratos y stubs compilables en 1 lane; Wave 1 paraleliza 4 módulos independientes (saf_io, telemetry_ring, mp4_inspector, virtual_faststart); Wave 2 paraleliza http_server y jni_bridge; Wave 3 integra HTTP/JNI y cucumber-rs en 1 lane.

> **Advertencia `STEP_GLOBS_NOTES` (`locked_paths_during_apply`):** `**/tests/bdd.rs`, `**/tests/bdd/**` y `**/tests/fixtures/**` están listados en `testing.step_definitions_globs` (`.unchained/project-profile.yaml`) y en `locked_paths_during_apply` (`.unchained/invariants.yaml`). Como `rust/Cargo.toml` debe declarar `[[test]] name = "bdd" harness = false` para `cucumber-rs`, el coordinador pre-scaffoldea un stub mínimo `rust/tests/bdd.rs` antes de `unchained lock` (evitando fallo en `--all-targets` de `T0`) y gestiona la implementación final de `T8` bajo `LEGITIMATE_TEST_EXTENSION` (`tamper-triage-protocol.md`). Evitar crear archivos bajo `rust/tests/fixtures/` (generar fixtures sintéticos en memoria o `tempfile`).

> **Nota sobre compilación concurrente en copia compartida:** en Rust, `cargo test --lib <mod>` compila el crate completo y bloquea `rust/target/.cargo-lock`. En Wave 1 y Wave 2, los lanes editan en paralelo sus archivos exclusivos y el coordinador (o `lverif`) ejecuta `cargo test --manifest-path rust/Cargo.toml --lib` una vez completadas las ediciones de la wave. El único dueño de `rust/Cargo.toml`/`rust/Cargo.lock` es `w0-core`.

## Implementation Tasks

- [ ] T0: Crear manifiesto `rust/Cargo.toml` (`cdylib` + `rlib`, `[[test]] name = "bdd" harness = false`, pines compatibles de `design.md` §1, `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "unwind"`, `strip = "none"`, `tokio::sync`, sin `tokio-sync`, sin UniFFI/JNA), `rust/build.rs` (embebe `../web/index.html` con `cargo:rerun-if-changed=../web/index.html` y fallback HTML5/ES5 mínimo con marcador `/*__VID2LOCAL_SESSION_JSON__*/null`), `rust/src/types.rs` (enums `ErrorCode`/`WarnCode`/`MediaMode`/`SessionState`, DTOs `SessionDto`/`ProbeDto`/`TelemetryEvent`/`TelemetrySnapshot`, `VirtualFileLayout` con cabecera `mdat` en Segment 0 y contratos/traits compartidos incluyendo `ServerControlPort` para desacoplar `jni_bridge.rs` y `http_server.rs`), `rust/src/lib.rs` (estado `EngineRuntime` con `OnceLock`, mutex de ciclo de vida y re-exports), y stubs compilables de los 6 módulos de Waves 1–2.
  - Lane: `w0-core`
  - Files: `rust/Cargo.toml`, `rust/Cargo.lock`, `rust/build.rs`, `rust/src/lib.rs`, `rust/src/types.rs`, `rust/src/saf_io.rs`, `rust/src/telemetry_ring.rs`, `rust/src/mp4_inspector.rs`, `rust/src/virtual_faststart.rs`, `rust/src/http_server.rs`, `rust/src/jni_bridge.rs`
  - Depends on: —
  - Verify: `cargo check --manifest-path rust/Cargo.toml --all-targets`

- [ ] T1: Implementar propiedad SAF (`OwnedSafPair::adopt` cerrando `subFd >= 0` incluso si `videoFd < 0`, evitando double-close si `subFd == videoFd`, emitiendo `WARN_SUB_IGNORED_IN_ACTIVE` si `subFd >= 0` distinto en Active), validación `fstat64` (`S_IFREG`, `st_size > 0` → `ERR_SAF_FD_NOT_REGULAR`), lectura stateless `FileExt::read_at` (`pread64`) en `spawn_blocking` y `ChunkPool` reutilizable de `12 × 256 KB` (`3 MB <= 4 MB` RAM) con liberación RAII en `Drop`, más tests unitarios `#[cfg(test)]`.
  - Lane: `w1-saf-io`
  - Files: `rust/src/saf_io.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib saf_io`

- [ ] T2: Implementar `TelemetryRing` (`VecDeque` acotado a `500` eventos con `seq`, `epoch_ms`, `level`, `code`, `detail`, `oldest_seq`, `dropped_count`), `last_http_activity_epoch_ms` atómico, `active_media_conns` atómico, `latest_probe` ligado a `session_id`, `last_known_probe` con TTL `10 min`, `snapshot(since_seq)` e inicialización `android_logger::init_once` bajo `#[cfg(target_os = "android")]`, más tests unitarios `#[cfg(test)]`.
  - Lane: `w1-telemetry`
  - Files: `rust/src/telemetry_ring.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib telemetry_ring`

- [ ] T3: Implementar inspector de contenedores y códecs MP4 (`ftyp`, `moov <= 32 MB`, `mvhd`/`mdhd`/`stts` para FPS nominal/VFR/bitrate, `avc1`/`avc3` + `avcC`, `mp4a` + `esds` `AudioObjectType` y MP3 `0x69`/`0x6B`, `ac-3`, `ec-3`, `av01`, `hvc1`/`hev1`, `vp09`, `dtsc`/`dtsx`/`mlpa`), allowlist estricta sin transcodificación (`ERR_MEDIA_CONTAINER_UNSUPPORTED`, `ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED`, `ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED`, `ERR_MEDIA_MP4_MOOV_TOO_LARGE`, `ERR_MEDIA_MP4_PARSE_FAILED`), `WARN_MEDIA_HIGH_PROFILE_OR_FPS` y detección `WARN_PENDING_CAPABILITY_PROBE` / priorización secundaria AAC-LC/MP3 (`force_faststart`), más tests unitarios `#[cfg(test)]`.
  - Lane: `w1-inspector`
  - Files: `rust/src/mp4_inspector.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib mp4_inspector`

- [ ] T4: Implementar selección `direct_mp4` vs `virtual_faststart_mp4` con `shiguredo_mp4`: reescritura de `moov` en RAM omitiendo pistas de audio incompatibles cuando aplique, bucle de punto fijo (`delta == 0`, máx. `T + 1` iteraciones), promoción automática `stco` → `co64` al superar `u32::MAX`, verificación `moov <= 32 MB` en cada iteración, cabecera `mdat` de `64` bits (`size == 1`/`largesize`), manejo explícito de `free`/`skip`/`uuid`/`udta` y `VirtualFileLayout` acotando Segmento 1 estrictamente a `original_mdat_start..original_mdat_end`, más tests unitarios `#[cfg(test)]` incluyendo cascada multipista `> 2` pistas cruzando `u32::MAX`.
  - Lane: `w1-faststart`
  - Files: `rust/src/virtual_faststart.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib virtual_faststart`

- [ ] T5: Implementar servidor `tokio` + `hyper` (`http1_only(true)`) + `axum` en `0.0.0.0:<puerto>` (`8080..=8090` → `ERR_HTTP_PORT_EXHAUSTED`), timeouts duros (`10 s` headers/body, `15 s` escritura), `GET /` (`Cache-Control: no-store, no-cache, must-revalidate`, `Pragma: no-cache`, reemplazo literal de `/*__VID2LOCAL_SESSION_JSON__*/null` escapado, sin `GET /api/session`), `GET | HEAD /media/<sid>/video.mp4` (RFC 9110 `HEAD`, `200`/`206` simple + coalescing + `multipart/byteranges` con fallback `> 16`, `416`, `410`, `415`, `ETag` fuerte e `If-Range` fuerte/débil, sin compresión en `/media/*`), semáforo `8` streams (`503` + `Retry-After: 1` → `ERR_HTTP_MAX_CONNS`), `POST /api/telemetry` (`<= 16 KB` chunked, `413`/`400`/`408`, `CAPABILITY_PROBE` → `200` + `SessionDto` + fijación primer `ua`, eventos → `204`), `EPIPE`/`ECONNRESET` → `DEBUG: CLIENT_SEEK_ABORT` liberando slot y cancelación `<= 2 s`, más tests unitarios `#[cfg(test)]`.
  - Lane: `w2-http`
  - Files: `rust/src/http_server.rs`
  - Depends on: T1, T2, T3, T4
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib http_server`

- [ ] T6: Implementar las `7` funciones JNI directas (`nativeInit` sin `cacheDir`, `nativeStartServer`, `nativeLoadMedia` con adopción `OwnedFd` previa y swap atómico preservando sesión anterior ante error y `session_id` CSPRNG `>= 64` bits hex, `nativeUnloadMedia`, `nativeStopServer` invocando `unload` con deadline `<= 2 s`, `nativePollTelemetrySnapshot`, `nativeRecordAndroidEvent`), envueltas en `std::panic::catch_unwind` sin adjuntar hilos Rust a la JVM, más tests unitarios `#[cfg(test)]` sobre los helpers `core_*` y fronteras de error.
  - Lane: `w2-jni`
  - Files: `rust/src/jni_bridge.rs`
  - Depends on: T1, T2, T3, T4
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib jni_bridge`

- [ ] T7: Escribir tests de integración `rust/tests/http_integration.rs` cubriendo los 5 criterios de aceptación de `sot.md#L194-L199` (RFC 9110 `HEAD`/`200`/`206`/coalescing/`multipart`/`416`/`410`/`415`/frontera `moov`→`mdat`, `stco`→`co64` >4 GB y priorización multipista, 9.ª conexión `503` + `POST /api/telemetry` chunked `> 16 KB` + `CAPABILITY_PROBE` single-viewer, `EPIPE` → `CLIENT_SEEK_ABORT` + `nativeStopServer <= 2 s` con cliente colgado, entradas SAF/códecs inválidos preservando sesión previa y ring buffer `> 500` eventos).
  - Lane: `w3-bdd-int`
  - Files: `rust/tests/http_integration.rs`
  - Depends on: T5, T6
  - Verify: `cargo test --manifest-path rust/Cargo.toml --test http_integration`

- [ ] T8: Implementar harness BDD `cucumber-rs` en `rust/tests/bdd.rs` y `rust/tests/bdd/steps.rs` resolviendo primero `../specs-workspace/specs/rust-http-mp4-engine.feature` (canónico tras archivar) y usando como fallback `../specs-workspace/changes/rust-http-mp4-engine/features/rust-http-mp4-engine.feature` mientras el cambio no esté archivado, ejecutando los escenarios `@sc-rust-http-mp4-engine-01..24`. *(Requiere manejo `LEGITIMATE_TEST_EXTENSION` si el lock está activo — ver `STEP_GLOBS_NOTES` arriba.)*
  - Lane: `w3-bdd-int`
  - Files: `rust/tests/bdd.rs`, `rust/tests/bdd/steps.rs`
  - Depends on: T5, T6
  - Verify: `cargo test --manifest-path rust/Cargo.toml --test bdd`

## Must-Be-True

- **`OUT-1` / RFC 9110 y frontera `moov`→`mdat`:** `@sc-rust-http-mp4-engine-01..10` en verde (`GET /` con `no-store` y `/*__VID2LOCAL_SESSION_JSON__*/null` sin `/api/session`; `HEAD` con `Range`/`If-Range` fuerte y débil sin leer `mdat` ni consumir semáforo/pool; `200`/`206` simple/`multipart/byteranges` con coalescing y fallback `> 16`; `416` `bytes */<virtual_len>`; `410` tras unload/reemplazo; cero bytes del `moov` original filtrados). Verify: T5, T7, T8.
- **`OUT-1` / `falsified_by` (`co64` >4 GB y RAM `<= 4 MB`):** `@sc-rust-http-mp4-engine-11..13` en verde (cascada `stco` → `co64` en `> 2` pistas con `mdat` de 64 bits convergiendo en `<= T + 1` iteraciones, `moov <= 32 MB` tras expansión, priorización secundaria AAC-LC/MP3 en `virtual_faststart_mp4`, rechazo `moof`/`mvex`/multi-`mdat`/sin video y `ChunkPool` `12 × 256 KB = 3 MB <= 4 MB` RAM). Verify: T1, T3, T4, T7, T8.
- **`OUT-2` / Concurrencia `503`, telemetría `16 KB` y `CAPABILITY_PROBE`:** `@sc-rust-http-mp4-engine-14..17` en verde (9.ª descarga `GET` devuelve `503` + `Retry-After: 1` + `ERR_HTTP_MAX_CONNS` sin bloquear `/`, `HEAD` ni telemetría; chunked `> 16 KB` → `413`; `CAPABILITY_PROBE` devuelve `200` + `SessionDto`, AC-3 único rechazado → `415` en `/media/<sid>/*` y segundo `ua` no sobrescribe veredicto). Verify: T5, T7, T8.
- **`OUT-2` / Resiliencia de socket y cierre `<= 2 s`:** `@sc-rust-http-mp4-engine-18..20` en verde (`EPIPE`/`ECONNRESET` registra `DEBUG: CLIENT_SEEK_ABORT` y libera slot/permiso de inmediato; `nativeStopServer` descarga sesión a `Empty` y finaliza en `<= 2 s` con cliente colgado; `nativeStartServer` reporta `ERR_HTTP_PORT_EXHAUSTED`). Verify: T5, T6, T7, T8.
- **`OUT-2` / Seguridad SAF, códecs y ring buffer:** `@sc-rust-http-mp4-engine-21..24` en verde (descriptores inválidos fallan con `ERR_SAF_FD_NOT_REGULAR` sin fuga/double-close preservando sesión previa; `subFd >= 0` en Active registra `WARN_SUB_IGNORED_IN_ACTIVE`; Hi10P, `4:2:2`/`4:4:4`, HE-AAC, Opus y `moov > 32 MB` abortan sin panic preservando sesión previa; ring buffer `> 500` eventos informa `oldest_seq` y `dropped_count`). Verify: T1, T2, T3, T6, T7, T8.

## Documentation Impact Classification (Diátaxis + Tier A/B/C)

- **`docs/USER_GUIDE.md` / `docs/.i18n-manifest.json` / `CHANGELOG.md`:** No existen todavía en este repositorio greenfield; no se crean ni modifican en este incremento (`AGENTS.md` difiere `/spec-docs` hasta después del primer incremento con código real).
- **`README.md` (Tier A):** Sin cambios requeridos en Orden 1; prohibido añadir encabezados `###` huérfanos.
- **`.unchained/invariants.yaml` (Gobernanza):** Permanece intacto (`invariants: []`) en este cambio; los comandos verificados de `cargo test` se registrarán en un cambio dedicado posterior al aterrizaje de `rust/Cargo.toml`.
- **`SOURCE_OF_TRUTH_NOTES`:** Ninguna (`sot.md` alineado 100%).
