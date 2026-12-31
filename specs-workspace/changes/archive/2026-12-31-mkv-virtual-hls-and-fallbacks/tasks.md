# Tasks: `mkv-virtual-hls-and-fallbacks`

## Parallel Execution Plan

| Wave | Lane | Tasks | Exclusive files | Depends on |
| :--- | :--- | :--- | :--- | :--- |
| Wave 0 | `w0-contracts` | T0 | `rust/Cargo.toml`, `rust/src/types.rs` | — |
| Wave 1 | `w1-mkv-demux` | T1 | `rust/src/mkv_demux.rs` | w0-contracts |
| Wave 1 | `w1-mpegts-mux` | T2 | `rust/src/mpegts_mux.rs` | w0-contracts |
| Wave 1 | `w1-web-es5` | T3 | `web/index.html`, `web/tests/verify_legacy_tv.mjs` | w0-contracts |
| Wave 2 | `w2-hls-fmp4` | T4 | `rust/src/virtual_hls.rs`, `rust/src/fmp4_progressive.rs` | w1-mkv-demux, w1-mpegts-mux |
| Wave 3 | `w3-integration` | T5 | `rust/src/lib.rs`, `rust/src/jni_bridge.rs`, `rust/src/http_server.rs`, `rust/tests/mkv_hls_integration.rs` | w2-hls-fmp4 |

Parallelism: 3 lanes — Wave 0 centraliza `rust/Cargo.toml` y `rust/src/types.rs`. Wave 1 ejecuta en paralelo 3 lanes 100% disjuntos (`w1-mkv-demux`, `w1-mpegts-mux`, `w1-web-es5`). Wave 2 (`w2-hls-fmp4`) construye Virtual VOD HLS v3 y el fallback único `fmp4_progressive`. Wave 3 (`w3-integration`) integra módulos en `lib.rs`, `jni_bridge.rs` y `http_server.rs` con tests de integración.

> **Nota de exclusión (`AP-002` / `sot.md#L344`):** `artifacts_allowed` es `specs-workspace/**`, `rust/**`, `web/**`. No se modifica `android/**` en este incremento (pendiente confirmación humana de `android/**` en `sot.md#L319`).
> **Nota de lock:** `rust/tests/bdd.rs` y `rust/tests/bdd/**/*.rs` permanecen bajo `locked_paths_during_apply` en `.unchained/invariants.yaml`.

## Implementation Tasks

- [x] T0: Agregar `matroska-demuxer = "0.8.3"` en `rust/Cargo.toml`; extender `rust/src/types.rs` con `SessionPayload { Mp4(VirtualFileLayout), Mkv(Arc<MkvSession>) }` en `ActiveSession` (sin romper `VirtualFileLayout` MP4), `ERR_MEDIA_MKV_NO_CUES`, `ERR_MEDIA_MKV_PARSE_FAILED`, `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE`, variantes `MediaMode::{VirtualHlsV3, DirectMkv, Fmp4Progressive}`, constantes `MAX_HLS_REMUX_CONNS = 2`, `HLS_REMUX_QUEUE_TIMEOUT_SECS = 10`, `MAX_HLS_SEGMENT_RAM_BYTES = 15_728_640`, y campos opcionales `has_cues`, `base_time_offset_ms`, `duration_ms`, `mkv_url`, `hls_url`, `fmp4_url` en `SessionDto`.
  - Lane: `w0-contracts`
  - Files: `rust/Cargo.toml`, `rust/src/types.rs`
  - Depends on: —
  - Verify: `cargo check --manifest-path rust/Cargo.toml --lib`

- [x] T1: Crear `rust/src/mkv_demux.rs` usando `matroska-demuxer` con `PreadReader` propio (`FileExt::read_at`, retry `EINTR`, buffer `256 KB`), extrayendo `SegmentInfo`, `Tracks`, `CodecPrivate` (`AVCC` con `lengthSizeMinusOne` en `{0,1,3}` → `nal_length_size = lengthSizeMinusOne + 1`, rechazando `2` con `ERR_MEDIA_MKV_PARSE_FAILED`; `AudioSpecificConfig`), `ContentEncodings` (header stripping), `Cues` (`ERR_MEDIA_MKV_NO_CUES` en `warnings[]` sin error fatal), allowlist H.264/audio (`AAC-LC > MP3 > AC-3/E-AC-3`), subtítulos embebidos `S_TEXT/UTF8`/`S_TEXT/ASS`/`S_TEXT/SSA` (`<= 10 MB`) y rechazo `S_HDMV/PGS`/`S_VOBSUB` (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`). Incluir tests unitarios en `#[cfg(test)] mod tests`.
  - Lane: `w1-mkv-demux`
  - Files: `rust/src/mkv_demux.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib mkv_demux -- --test-threads=1`

- [x] T2: Crear `rust/src/mpegts_mux.rs` empaquetando MPEG-TS de 188 bytes: `PAT 0x0000` + `PMT 0x1000` al inicio de cada `seg_<n>.ts`, `PCR` en cada PES de video (`<= 100 ms`, `pcr_base = dts_90k`, `pcr_ext = 0`), `nal_length_size` `1`/`2`/`4` (rechaza `lengthSizeMinusOne == 2`), AUD NALU 9, AVCC → Annex-B con SPS/PPS previo al IDR, offset inicial de DTS por GOP (`reorder_depth * frame_dur_90k`) garantizando `0 <= DTS <= PTS` monotónico, `AAC-LC` ADTS 7 B con `profile = AudioObjectType - 1 = 1`, `MP3`, y descriptores PMT para `AC-3` (`0x81`, reg `0x05`/`0x6A`) / `E-AC-3` (`0x87`, desc `0x7A`). Incluir tests unitarios en `#[cfg(test)] mod tests`.
  - Lane: `w1-mpegts-mux`
  - Files: `rust/src/mpegts_mux.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib mpegts_mux -- --test-threads=1`

- [x] T3: Actualizar `web/index.html` (ES5 estricto) en los 5 puntos reales: (1) `isSessionReady()` (`L595-L600`) aceptando `video_url || hls_url || mkv_url || fmp4_url`; (2) persistir `canPlay` (`L1739`) para la cascada `virtual_hls_v3 -> direct_mkv -> fmp4_progressive`; (3) `updateProgressUI()` (`L753-L764`) sumando `baseTimeOffsetMs / 1000` y usando `currentSession.duration_ms / 1000` si `video.duration` es `Infinity`/`NaN`; (4) `seekBy()` (`L1526-L1543`) delegando a `seekProgressive(targetSec)` con `HEAD /media/{sid}/stream.mp4?t=<targetSec>` previo vía XHR para leer `X-Vid2Local-Base-Offset-Ms` snappeado (deshabilitando FF/RW si `has_cues === false`, reseteando `baseTimeOffsetMs = 0` en cambio de modo/stop/nueva sesión); (5) `buildVttUrl()` (`L1244-L1251`) y `video.onerror` (`L1914-L1932`) ajustando `offset_ms` en `<track>` y suprimiendo `diagPanel` durante fallbacks intermedios. Ampliar `web/tests/verify_legacy_tv.mjs`.
  - Lane: `w1-web-es5`
  - Files: `web/index.html`, `web/tests/verify_legacy_tv.mjs`
  - Depends on: T0
  - Verify: `node web/tests/verify_legacy_tv.mjs`

- [x] T4: Crear `rust/src/virtual_hls.rs` (`master.m3u8` Virtual VOD HLS v3 sin `EXT-X-MEDIA`/`EXT-X-INDEPENDENT-SEGMENTS`, segmentación por `Cues` 2–4 s ideal, evaluación fail-fast `< 15 MB` antes de emitir `200 OK` retornando `413 Payload Too Large` JSON `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE`) y `rust/src/fmp4_progressive.rs` (`ftyp`/`moov` + `moof`/`mdat` progresivo desde `CuePoint <= t`, `Accept-Ranges: none`, `X-Vid2Local-Base-Offset-Ms`; ignora `t > 0` si `has_cues == false` e inicia en `t = 0` sin `cache_mp4`). Incluir tests unitarios en `#[cfg(test)] mod tests`.
  - Lane: `w2-hls-fmp4`
  - Files: `rust/src/virtual_hls.rs`, `rust/src/fmp4_progressive.rs`
  - Depends on: T1, T2
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib virtual_hls -- --test-threads=1 && cargo test --manifest-path rust/Cargo.toml --lib fmp4_progressive -- --test-threads=1`

- [x] T5: Exportar módulos y agregar `hls_remux_sem` (2 permisos) en `rust/src/lib.rs`; en `rust/src/jni_bridge.rs` despachar por magia EBML vs MP4 y generalizar `load_subtitles_non_fatal` para fuente embebida opcional (`Mp4Tx3g` / `MkvText`); registrar en `rust/src/http_server.rs` `/media/{sid}/master.m3u8`, `/media/{sid}/seg_{n}.ts`, `/media/{sid}/video.mkv` (`Range` RFC 9110) y `/media/{sid}/stream.mp4?t=<sec>` (`HEAD` sin `hls_remux_sem`, `GET` adquiriendo `hls_remux_sem` antes de `media_sem` con `OwnedSemaphorePermit` RAII y timeout `10 s` → `503`/`ERR_HTTP_MAX_CONNS`). Crear `rust/tests/mkv_hls_integration.rs`.
  - Lane: `w3-integration`
  - Files: `rust/src/lib.rs`, `rust/src/jni_bridge.rs`, `rust/src/http_server.rs`, `rust/tests/mkv_hls_integration.rs`
  - Depends on: T4
  - Verify: `cargo test --manifest-path rust/Cargo.toml --lib -- --test-threads=1 && cargo test --manifest-path rust/Cargo.toml --test mkv_hls_integration && cargo test --manifest-path rust/Cargo.toml --test http_integration`

## Must-Be-True

- **`OUT-1` (Demux EBML, `lengthSizeMinusOne` `{0,1,3}`, `Cues` en `warnings[]`, header stripping, subtítulos MKV `S_TEXT/UTF8|ASS|SSA` y rechazo PGS/VobSub):** `@sc-mkv-virtual-hls-and-fallbacks-01..05` en verde. Verify: T1, T5.
- **`OUT-1` (MPEG-TS 188 B, `PAT`/`PMT` por segmento, `PCR <= 100 ms`, DTS monotónico `0 <= DTS <= PTS`, ADTS `profile = 1`, audio priority AC-3 vs AAC-LC, semáforo `hls_remux_sem` 2 → 503 y fail-fast 413 GOP 15 MB):** `@sc-mkv-virtual-hls-and-fallbacks-06..12` en verde. Verify: T2, T4, T5.
- **`OUT-2` (`video.mkv` Range, `fmp4_progressive` `?t=` con `X-Vid2Local-Base-Offset-Ms` y `t=0` sin `Cues`, cascada ES5 con `HEAD` previo sumando `baseTimeOffsetMs`):** `@sc-mkv-virtual-hls-and-fallbacks-13..16` en verde. Verify: T3, T4, T5.

## Documentation Impact Classification (Diátaxis + Tier A/B/C)

- **`docs/` / `CHANGELOG.md`:** `AGENTS.md` difiere `/spec-docs`; no se editan docs en este cambio.
- **`.unchained/invariants.yaml`:** Intacto durante esta propuesta.
- **`SOURCE_OF_TRUTH_NOTES`:** Pendiente confirmación humana (no bloqueante) para ampliar `artifacts_allowed` con `android/**` en `sot.md#L319`; no se editó `sot.md`.
- **`LATENT_DEFECTS_FOUND`:** Flake latente `rust/src/saf_io.rs:336` en corrida paralela de `cargo test --lib` (mitigado con `-- --test-threads=1`); warning no bloqueante de AGP 8.5.2 sobre `compileSdk = 35`.
