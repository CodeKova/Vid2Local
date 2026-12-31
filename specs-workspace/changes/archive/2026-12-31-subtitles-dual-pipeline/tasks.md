# Tasks: `subtitles-dual-pipeline`

## Parallel Execution Plan

| Wave | Lane | Tasks | Exclusive files | Depends on |
| :--- | :--- | :--- | :--- | :--- |
| Wave 0 | `w0-contracts` | T0 | `rust/Cargo.toml`, `rust/src/types.rs`, `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`, `android/app/src/main/java/com/codekova/vid2local/LanStreamContracts.kt` | — |
| Wave 1 | `w1-sub-core` | T1 | `rust/src/subtitles.rs` | w0-contracts |
| Wave 1 | `w1-mp4-tx3g` | T2 | `rust/src/mp4_inspector.rs` | w0-contracts |
| Wave 1 | `w1-web-es5` | T3 | `web/index.html`, `web/tests/verify_legacy_tv.mjs` | w0-contracts |
| Wave 1 | `w1-android-sub` | T4 | `android/app/src/main/java/com/codekova/vid2local/LanStreamService.kt`, `android/app/src/main/java/com/codekova/vid2local/MainActivity.kt`, `android/app/src/main/java/com/codekova/vid2local/SafDocumentHelper.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamUiState.kt`, `android/app/src/test/java/com/codekova/vid2local/LanStreamServiceLifecycleTest.kt`, `android/app/src/test/java/com/codekova/vid2local/SafDocumentHelperTest.kt` | w0-contracts |
| Wave 2 | `w2-integration` | T5 | `rust/src/lib.rs`, `rust/src/saf_io.rs`, `rust/src/jni_bridge.rs`, `rust/src/http_server.rs`, `rust/tests/subtitles_integration.rs` | w1-sub-core, w1-mp4-tx3g |
| Wave 3 | `w3-ndk-build` | T6 | `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` | w1-web-es5, w2-integration |

Parallelism: 4 lanes — Wave 0 centraliza los contratos compartidos (`rust/Cargo.toml`, `rust/src/types.rs`, `ILanStreamService.aidl`, `LanStreamContracts.kt`). Wave 1 ejecuta en paralelo 4 lanes 100% disjuntos (`w1-sub-core`, `w1-mp4-tx3g`, `w1-web-es5`, `w1-android-sub`). Wave 2 (`w2-integration`) cablea los módulos Rust, rutas HTTP `/subs.json` y `/subs.vtt`, y tests de integración. Wave 3 (`w3-ndk-build`) recompila `liblanstream.so` (`arm64-v8a`, `PT_LOAD >= 0x4000`) embebiendo el nuevo `web/index.html` y el motor Rust de subtítulos.

> **Nota `STEP_GLOBS_NOTES` (`locked_paths_during_apply`):** `rust/tests/bdd.rs` y `rust/tests/bdd/**/*.rs` están bloqueados en `.unchained/invariants.yaml` (`locked_paths_during_apply`). Ningún lane los modifica durante `spec-apply`. Los tests nuevos viven en `rust/src/subtitles.rs` (`#[cfg(test)]`), `rust/src/mp4_inspector.rs` (`#[cfg(test)]`), `rust/tests/subtitles_integration.rs`, `web/tests/verify_legacy_tv.mjs` y `android/app/src/test/java/com/codekova/vid2local/*.kt`.
> **Conflicto de transición explícito (`@sc-rust-http-mp4-engine-22`):** en `Active Increment`, `specs-workspace/specs/rust-http-mp4-engine.feature:206` y sus steps en `rust/tests/bdd/steps.rs` (bloqueado bajo lock) verificaban `WARN_SUB_IGNORED_IN_ACTIVE` cuando `subFd >= 0`. Al activar `subtitles-dual-pipeline`, `core_load_media` procesa `subFd` real y deja de emitir `WARN_SUB_IGNORED_IN_ACTIVE`; `T5` actualiza los unit tests de `rust/src/saf_io.rs:400` y `rust/src/jni_bridge.rs:725,734`. La actualización de `@sc-rust-http-mp4-engine-22` en `specs-workspace/specs/` y `rust/tests/bdd/steps.rs` requiere conciliación controlada post-apply o permiso explícito de `@s1-pilot` fuera del lock de `spec-apply`.

## Implementation Tasks

- [x] T0: Agregar `chardetng = "0.1"` y `encoding_rs = "0.8"` en `rust/Cargo.toml`; extender `rust/src/types.rs` con `MAX_SUBTITLE_BYTES = 10_485_760`, códigos `ERR_SUB_TOO_LARGE`, `ERR_SUB_ENCODING_FALLBACK`, `ERR_SUB_PARSE_EMPTY`, `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`, `WARN_SUB_MICRODVD_FPS_FALLBACK`, structs `SubtitleCue`, `SubtitleDocument` (`to_json_bytes` pre-serializado/cacheado, `to_vtt_bytes(offset_ms: i64)`), `Mp4Tx3gTrackInfo`, campos `nominal_fps_milli: Option<u32>` (preserva `Eq` en `MediaInspection`!)/`is_vfr`/`tx3g_tracks` en `MediaInspection` y `subtitles: Option<Arc<SubtitleDocument>>` en `ActiveSession` (exponiendo `subs_json_url` / `subs_vtt_url` en `to_dto()`). Actualizar `ILanStreamService.aidl` (`loadMedia(in ParcelFileDescriptor videoPfd, String fileName, in ParcelFileDescriptor subPfd, String subFileName)`) y `LanStreamContracts.kt`.
  - Lane: `w0-contracts`
  - Files: `rust/Cargo.toml`, `rust/src/types.rs`, `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`, `android/app/src/main/java/com/codekova/vid2local/LanStreamContracts.kt`
  - Depends on: —
  - Verify: `cargo check --manifest-path rust/Cargo.toml --lib`

- [x] T1: Crear `rust/src/subtitles.rs` implementando: lectura acotada (`take(MAX_SUBTITLE_BYTES + 1)`) antes de alocar `Vec<u8>` y techo `<= 10 MB` (`ERR_SUB_TOO_LARGE`), detección por bytes mágicos (MicroDVD texto vs VobSub/PGS bitmap → `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`), sniffing explícito de BOM antes de `chardetng` (UTF-8, UTF-16 LE/BE vía `encoding_rs`, **UTF-32 LE/BE decodificado manualmente en Rust**), fallback `chardetng` + `encoding_rs` → UTF-8 sin BOM (`ERR_SUB_ENCODING_FALLBACK`), parsers `SRT`, `ASS`/`SSA` (quita `{...}`, `\N` → `\n`), `WebVTT` y `MicroDVD` (precedencia `{1}{1}<fps>` > CBR `mdhd`/`stts` vía `nominal_fps_milli` > `23.976` + `WARN_SUB_MICRODVD_FPS_FALLBACK`), ordenamiento por `(start_ms, end_ms)`, `ERR_SUB_PARSE_EMPTY` si `0` cues, serialización JSON pre-cacheada (`{cues: [[start_ms, end_ms, text], ...]}`) y WebVTT (`WEBVTT\n\n`, `?offset_ms=<int>` aplicando `cue + offset_ms` saturado `>= 0`). Incluir tests unitarios completos en `#[cfg(test)] mod tests`.
  - Lane: `w1-sub-core`
  - Files: `rust/src/subtitles.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib subtitles -- --test-threads=1`

- [x] T2: Extender `rust/src/mp4_inspector.rs` para popular `nominal_fps_milli`/`is_vfr` en `MediaInspection`, detectar pistas embebidas MP4 `tx3g` con etiqueta de idioma ISO-639-2 desde `mdhd`, implementar selección de precedencia (`es`/`spa` > primera compatible) y helper de extracción por lotes `pread64` con verificación acotada de `sample_size` acumulado (`<= 10 MB` → `ERR_SUB_TOO_LARGE` antes de alocar) quitando prefijo BE de 2 bytes y cajas de estilo posteriores. Incluir tests unitarios en `#[cfg(test)] mod tests`.
  - Lane: `w1-mp4-tx3g`
  - Files: `rust/src/mp4_inspector.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib mp4_inspector -- --test-threads=1`

- [x] T3: Actualizar `web/index.html` (ES5 estricto, sin `let`/`const`/arrow/`fetch`/`Promise`/template literals) para: descargar `subs_json_url` vía `XMLHttpRequest` (`timeout = 5000`), renderizar `#sub-overlay` estrictamente con `textContent`/`createTextNode` (cero `innerHTML` crudo ante `<i>`/`<script>`), búsqueda binaria `O(log N)` precomputando `maxEndPrefix` para cubrir cues largos solapados no contiguos, `baseTimeOffsetMs` hook para `fmp4_progressive`, `ontimeupdate` + `setInterval(..., 100)`, menú D-Pad con tecla Amarilla (`405`: `Overlay` / `<track>` / `Tamaño S-M-L` / `Desfase ±0.5 s`, recargando `/subs.vtt?offset_ms=` en modo `<track>`), mantener `#sub-overlay` en fullscreen de `#player-stage`, y conmutar a `<track>` (`mode = 'showing'`, ocultando `#sub-overlay`) en conmutación manual o fullscreen nativo exclusivo de `<video>`, revirtiendo a `#sub-overlay` con `ERR_SUB_TRACK_IGNORED_BY_TV` si `textTracks` falta, falla o revierte manualmente. Ampliar `web/tests/verify_legacy_tv.mjs` (actualizando la aserción de tecla `405` existente si ahora abre menú D-Pad en lugar de no-op).
  - Lane: `w1-web-es5`
  - Files: `web/index.html`, `web/tests/verify_legacy_tv.mjs`
  - Depends on: T0
  - Verify: `node web/tests/verify_legacy_tv.mjs`

- [x] T4: Ampliar `android/` (`android/**` permitido según `sot.md#L319`): agregar botón opcional de segundo archivo SAF (`ACTION_OPEN_DOCUMENT` `*/*`) en `MainActivity.kt` y estado en `LanStreamUiState.kt`; adaptar `SafDocumentHelper.kt` para selección/cierre seguro de subtítulo; actualizar `LanStreamService.kt` para verificar `isEngineInitialized()` antes de `detachFd()` de `videoPfd` y `subPfd`, cerrar cualquier PFD no detached en retornos tempranos, y cerrar explícitamente el `videoFd` ya detached si `subPfd.detachFd()` falla o `engine.loadMedia(...)` lanza excepción (pasando `subFd`/`subFileName` = `-1`/`null` si ausente). Actualizar `LanStreamServiceLifecycleTest.kt` y `SafDocumentHelperTest.kt`.
  - Lane: `w1-android-sub`
  - Files: `android/app/src/main/java/com/codekova/vid2local/LanStreamService.kt`, `android/app/src/main/java/com/codekova/vid2local/MainActivity.kt`, `android/app/src/main/java/com/codekova/vid2local/SafDocumentHelper.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamUiState.kt`, `android/app/src/test/java/com/codekova/vid2local/LanStreamServiceLifecycleTest.kt`, `android/app/src/test/java/com/codekova/vid2local/SafDocumentHelperTest.kt`
  - Depends on: T0
  - Verify: `gradle -p android :app:testDebugUnitTest`

- [x] T5: Cablear `pub mod subtitles;` en `rust/src/lib.rs`, adaptar `rust/src/saf_io.rs` (`into_validated_video_file` / helper para `subFd` devolviendo `Option<Arc<File>>` sin emitir `WARN_SUB_IGNORED_IN_ACTIVE` cuando hay pipeline real, manteniendo `duplicate_fd` → `ERR_SAF_FD_NOT_REGULAR`), conectar en `rust/src/jni_bridge.rs` la precedencia externo > MP4 `tx3g` (`es`/`spa` > primera compatible) preservando video reproducible ante `ERR_SUB_*`, actualizar unit tests en `rust/src/saf_io.rs:400` y `rust/src/jni_bridge.rs:725,734`, agregar rutas Axum 0.8 `GET /media/{sid}/subs.json` (usando JSON cacheado) y `GET /media/{sid}/subs.vtt` (con `?offset_ms=<int>`, header `X-Content-Type-Options: nosniff`, fuera del semáforo de `8` conexiones) en `rust/src/http_server.rs`, y crear `rust/tests/subtitles_integration.rs` cubriendo pipeline e2e + HTTP + embed + no-bloqueo con 8 streams activos.
  - Lane: `w2-integration`
  - Files: `rust/src/lib.rs`, `rust/src/saf_io.rs`, `rust/src/jni_bridge.rs`, `rust/src/http_server.rs`, `rust/tests/subtitles_integration.rs`
  - Depends on: T1, T2
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib -- --test-threads=1 && cargo test --manifest-path rust/Cargo.toml --test subtitles_integration && cargo test --manifest-path rust/Cargo.toml --test http_integration && cargo test --manifest-path rust/Cargo.toml --test web_client_embed`

- [x] T6: Recompilar `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` tras `T3` y `T5` para embeber el `web/index.html` actualizado y el motor Rust de subtítulos con alineación `PT_LOAD >= 0x4000`.
  - Lane: `w3-ndk-build`
  - Files: `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so`
  - Depends on: T3, T5
  - Verify: `bash android/scripts/build_native_arm64.sh`

## Must-Be-True

- **`OUT-1` (BOM, UTF-32 manual, fallback encoding, ASS/SSA, MicroDVD FPS y magic bytes):** `@sc-subtitles-dual-pipeline-01..06` en verde. Verify: T1, T5.
- **`OUT-1` (Precedencia externo > MP4 `tx3g` `es`/`spa`, rutas HTTP `/subs.json` y `/subs.vtt?offset_ms=`, `410 Gone`):** `@sc-subtitles-dual-pipeline-07..10` en verde. Verify: T2, T5.
- **`OUT-2` (`#sub-overlay` ES5 seguro sin XSS, búsqueda binaria solapada, menú `405`, fallback `<track>` y `ERR_SUB_TRACK_IGNORED_BY_TV`):** `@sc-subtitles-dual-pipeline-11..14` en verde. Verify: T3.
- **`OUT-2` (Selector SAF opcional en Android, AIDL `subPfd`/`subFileName`, cero fugas PFD y `.so` `arm64-v8a` actualizado):** `@sc-subtitles-dual-pipeline-15` en verde. Verify: T0, T4, T6.

## Documentation Impact Classification (Diátaxis + Tier A/B/C)

- **`docs/` / `CHANGELOG.md`:** `AGENTS.md` difiere `/spec-docs` hasta consolidar el incremento; no se editan docs en este cambio.
- **`.unchained/invariants.yaml`:** Intacto durante esta propuesta.
- **`SOURCE_OF_TRUTH_NOTES`:** Se amplía `artifacts_allowed` con `android/**` conforme lo exige `sot.md#L319`; `sot.md` permanece sin editar.
- **`LATENT_DEFECTS_FOUND`:** Flake latente fuera de alcance en `rust/src/saf_io.rs:336` al correr tests unitarios en paralelo (mitigado con `-- --test-threads=1`). Conflicto de transición entre `@sc-rust-http-mp4-engine-22` (`WARN_SUB_IGNORED_IN_ACTIVE`) y el nuevo comportamiento real de `subFd`.
