# Goldfish Tier 3 Review — `rust-http-mp4-engine`

Status: resolved
isolation_mode: fresh_subagent
risk_tier: 3
rounds_executed: 1
reviewers_requested: [comprehension, decision_fidelity, codebase_details, design_critic]
reviewers_completed: [comprehension, decision_fidelity, codebase_details, design_critic]
reviewers_not_run: []
unresolved_blockers: 0
unresolved_majors: 0
unresolved_escalates: 0

## Resumen de Ronda 1 (4 revisores frescos paralelos)

- `gf-comprehension` (`isolation_mode: fresh_subagent`, `[HOST ISOLATION HEADER — OQ-IG-01]`): `BLOCKER: 1 | MAJOR: 6 | ESCALATE: 1 | NIT: 5`. Reporte: `.unchained/.swarm-tmp/rust-http-mp4-engine/digests/gf-comprehension.md`.
- `gf-fidelity`: `BLOCKER: 1 | MAJOR: 4 | ESCALATE: 0 | NIT: 5`. Reporte: `.unchained/.swarm-tmp/rust-http-mp4-engine/digests/gf-fidelity.md`.
- `gf-details`: `BLOCKER: 1 | MAJOR: 6 | ESCALATE: 0 | NIT: 5`. Reporte: `.unchained/.swarm-tmp/rust-http-mp4-engine/digests/gf-details.md`.
- `gf-critic`: `BLOCKER: 1 | MAJOR: 8 | ESCALATE: 2 | NIT: 6`. Reporte: `.unchained/.swarm-tmp/rust-http-mp4-engine/digests/gf-critic.md`.

## Resoluciones Aplicadas

### BLOCKER (todos resueltos)
1. **Coalescing vs `multipart/byteranges` en `@sc-rust-http-mp4-engine-07`** (`gf-comprehension B-1`, `gf-critic C-01`, `gf-fidelity FID-M01`): Reformulado `@sc-07` en `.feature` y `delta.yaml` (paridad exacta `12606` bytes UTF-8) para enviar `> 16` sub-rangos que tras fusionar adyacentes dejan `2..=16` rangos disjuntos.
2. **Premisa invertida `moov`/`mdat` en `@sc-rust-http-mp4-engine-04..07`** (`gf-fidelity FID-B01`): Corregido a `"con moov posterior a mdat"` en `.feature` y `delta.yaml`.
3. **Contradicción `[[test]] name = "bdd" harness = false` entre `T0` y `T8`** (`gf-details B-1`): Documentada en `design.md` §1 y `tasks.md` (`STEP_GLOBS_NOTES` + `T0`). El coordinador pre-scaffoldea `rust/tests/bdd.rs` mínimo antes de `unchained lock` y completa `T8` bajo `LEGITIMATE_TEST_EXTENSION`.

### MAJOR y ESCALATE (todos resueltos)
- **Esquemas JSON y JNI inline** (`gf-comprehension M-1`, `gf-fidelity FID-M03`): Añadidos en `design.md` §6–§8 (`SessionDto`, `CAPABILITY_PROBE`, `EVENT`/`ERROR`, retornos de las 7 funciones JNI, `logLevel` `0..=3`, `latest_probe` limpiado en unload/reemplazo).
- **`CAPABILITY_PROBE` write-once y `E-02`** (`gf-comprehension M-3`, `gf-critic E-02`): Fijado *write-once* por `session_id` bajo el mismo lock de sesión; probes posteriores (distinto o mismo `ua`) devuelven `200 OK` con el `SessionDto` actual sin sobrescribir el veredicto fijado y actualizan `last_known_probe` (`TTL 600_000 ms`, reloj monotónico `Instant`).
- **Timeout de escritura `15 s` y `E-01`** (`gf-critic C-08, E-01`): Wrapper `AsyncWrite` sobre `TcpStream`; al expirar reutiliza `DEBUG: CLIENT_SEEK_ABORT` (`detail: "write_timeout_15s"`) sin alterar `sot.md`.
- **Frontera `mdat` única y aritmética segura** (`gf-comprehension M-4`, `gf-critic C-02, C-09`, `gf-details M-5`): `Segment 0` contiene `ftyp` + `moov` parcheado + cabecera `mdat` de `8`/`16` bytes; `Segment 1` cubre estrictamente el payload `original_mdat_payload_start..original_mdat_payload_end`. Soporte `size == 0`, aritmética `i128` + `checked_*`, promoción monótona `stco -> co64`, eliminación física de `trak` de audio incompatibles cuando se prioriza secundaria compatible, `avcC` corto para `66`/`77` y `chroma_format_idc == 1 && bit_depth == 8` para `100`.
- **Stack Rust/Hyper/Axum/`shiguredo_mp4`/`metadata()`** (`gf-details M-1, M-2, M-3, M-4, M-6`): Pines de versión compatibles en `design.md` §1, `hyper::server::conn::http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(10s)` + `TowerToHyperService` + `socket2`, lista `UnknownBox` de `shiguredo_mp4 2026.5.0`, `std::fs::File::metadata()` sin `libc` extra, y regla de barrera `cargo test` en Wave 1/2.
- **Precedencia `specs-workspace/specs/` en `T8` y `delta.yaml`** (`gf-comprehension M-5`, `gf-fidelity FID-M02`, `gf-details N-2`): `T8` lee primero `../specs-workspace/specs/rust-http-mp4-engine.feature` con fallback a `../specs-workspace/changes/rust-http-mp4-engine/features/rust-http-mp4-engine.feature`; `rust/Cargo.lock` añadido a `impact_map`.
- **Concurrencia HTTP y `POST /api/telemetry`** (`gf-critic C-03, C-04, C-05, C-06, C-07`): Mutex de ciclo de vida para `load`/`stop`, `Connection: close` en `413`/`408`, rechazo temprano por `Content-Length > 16_384`, precedencia `410 -> 415 -> 405 -> Range/If-Range -> 416 -> 503`, `std::sync::Mutex` con recuperación de poison y `detail <= 2048` bytes en `TelemetryRing`.
- **Clarificaciones `.feature` (`N-1`)**: Definición de `T` en `@sc-11`, código `0`/`1` en `@sc-19`, reemplazo exitoso + cierre de `subFd` en `@sc-22`.
