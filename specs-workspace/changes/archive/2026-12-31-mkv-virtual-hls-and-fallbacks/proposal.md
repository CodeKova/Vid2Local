# Propuesta: `mkv-virtual-hls-and-fallbacks`

- **Risk Tier:** `3` (demux EBML MKV, empaquetador MPEG-TS 188 B con síntesis DTS monotónico para B-frames, concurrencia de remux HLS v3/fMP4 con semáforo dedicado de 2 permisos y techo RAM 15 MB por GOP, fallback progresivo `fmp4_progressive`, nuevas rutas HTTP y cascada ES5 en Smart TVs legacy)
- **Horizonte:** `Active Increment` (`now` — Orden 2; depende de `rust-http-mp4-engine`, `legacy-tv-web-client`, `android-server-survival-saf`, `subtitles-dual-pipeline`)
- **Rama:** `feat/mkv-virtual-hls-and-fallbacks`
- **SoT (solo lectura):** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L328-L359` (`shared-architecture` `L5-L152`)
- **Intent Digest:** `682c6eb0f08f8a5f742150d5164fa559223367c711dc6dadbf827ca89c6d73ff`
- **Decisiones:** `DEC-01`, `DEC-02`, `DEC-03`, `DEC-04`, `DEC-06` (`OQ-1`/`OQ-2` resueltas bajo `anchored_only` el `2026-12-30`), `DEC-08` (fallback único `fmp4_progressive` `?t=<sec>` sin `cache_mp4`)
- **Fronteras `AP-002` (`artifacts_allowed`):** `specs-workspace/**`, `rust/**`, `web/**` (prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repositorio; `release_actions: human_only`).

## Why

El motor actual solo inspecciona y sirve MP4 (`direct_mp4` / `virtual_faststart_mp4`). Para reproducir Matroska (`.mkv` H.264 + AAC/MP3/AC-3) en navegadores Smart TV legacy sin transcodificar ni consumir almacenamiento UFS 2.2, Vid2Local requiere demultiplexar EBML en Rust, sintetizar Virtual VOD HLS v3 con segmentos MPEG-TS de 188 bytes alineados a IDR, extraer subtítulos embebidos `S_TEXT/*` y ofrecer una cascada determinista (`virtual_hls_v3` → `direct_mkv` → `fmp4_progressive` `?t=<sec>`).

## What Changes

- Agregar `matroska-demuxer = "0.8.3"` en `rust/Cargo.toml` y crear `rust/src/mkv_demux.rs` para extraer `SegmentInfo`, `Tracks`, `CodecPrivate` (`AVCC` con `lengthSizeMinusOne` en `{0,1,3}` → `nal_length_size` `1`/`2`/`4` bytes, rechazando `2` con `ERR_MEDIA_MKV_PARSE_FAILED`), `ContentEncodings` (header stripping), `Cues`, `ERR_MEDIA_MKV_NO_CUES` (en `warnings[]`), `S_TEXT/UTF8`/`ASS`/`SSA` (`<= 10 MB`) y rechazo `S_HDMV/PGS`/`S_VOBSUB` (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`).
- Crear `rust/src/mpegts_mux.rs` (188 B, `PAT 0x0000`, `PMT 0x1000` al inicio de cada segmento, video `0x0100`, audio `0x0101`, `PCR <= 100 ms`, AUD NALU 9, AVCC → Annex-B con SPS/PPS previo al IDR, DTS monotónico `0 <= DTS <= PTS` con lookahead y offset de GOP, `AAC-LC` ADTS `profile = AOT - 1 = 1` > `MP3` > `AC-3`/`E-AC-3` con descriptores PMT).
- Crear `rust/src/virtual_hls.rs` y `rust/src/fmp4_progressive.rs`, extender `rust/src/types.rs` (`SessionPayload`), `rust/src/lib.rs`, `rust/src/jni_bridge.rs` y `rust/src/http_server.rs` con `/media/<sid>/master.m3u8`, `/seg_<n>.ts`, `/video.mkv` y `/stream.mp4?t=<sec>` (`Accept-Ranges: none`, `hls_remux_sem` de 2 permisos adquirido antes de `media_sem`, timeout `10 s` → `503`/`ERR_HTTP_MAX_CONNS`, fail-fast `413`/`ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` si GOP `>= 15 MB`).
- Actualizar `web/index.html` (ES5 estricto) con cascada `virtual_hls_v3` → `direct_mkv` → `fmp4_progressive` `?t=` (`HEAD` previo para leer `X-Vid2Local-Base-Offset-Ms` snappeado) y ajuste de `isSessionReady`, `updateProgressUI`, `seekBy`, `buildVttUrl` y `video.onerror`.

## Non-goals

- Cero transcodificación A/V ni OCR de subtítulos bitmap (`DEC-02`).
- Sin `cache_mp4` en UFS 2.2 ni `cacheDir` en `nativeInit` (`DEC-08`).
- Sin Plan B C++/NDK `rsmpeg`/`libavformat` (LGPLv2.1) ni `.ts`/`.m2ts` sin `Cues` (`DEC-03`).

## Falsified by

- Reproducción/seek roto en TVs legacy por DTS no monotónico, falta de SPS/PPS antes de IDR o `baseTimeOffsetMs` desfasado.
- Desbordamiento de RAM (`>= 15 MB` por GOP) o starvation entre remux y `media_sem`.
- Pérdida de video ante PGS/VobSub o `ERR_MEDIA_MKV_NO_CUES`.

## Open Questions

- Ninguna pregunta `intent_or_outcome` abierta. `OQ-1` y `OQ-2` (`kind: technical_default`) quedaron documentadas bajo `anchored_only` el `2026-12-30` en `specs-workspace/roadmap.md`; su validación física en TV real sigue `DEC-06`/`DEC-08`.
