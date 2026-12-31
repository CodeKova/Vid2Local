# Roadmap

Active Roadmap Artifact: specs-workspace/artifacts/vid2local-lan-v1
Arquitectura compartida (shared-architecture): [artifacts/vid2local-lan-v1_implemented/sot.md#L5-L152](artifacts/vid2local-lan-v1_implemented/sot.md#L5-L152) `L5-L152`

Hoja de ruta formalizada y sellada (`es-AR`, Risk Tier `3`, `DEC-01..DEC-08`). Referencia detallada en `specs-workspace/artifacts/vid2local-lan-v1_implemented/`; `goldfish-review.md` en `Status: resolved` (`human_accepted_at_cap`) y `resolve-contract.yaml` sellado por `CodeKova` (`open_questions_policy: anchored_only`, `allow_autopilot: true`, `allow_autoroadmap: true`).

## Active Increment


## Next Increment



### Open Questions

- **OQ-1 (MKV directo vs Virtual VOD HLS v3 `.m3u8` vs fallback `fmp4_progressive` `?t=`):** Validar en Smart TV real (`[Requiere prueba en TV real]`) qué vía entrega inicio y seeking estables según `CAPABILITY_PROBE` y pruebas de reproducción (fallback primario único fijado en `fmp4_progressive` por `DEC-08`).
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `mkv-virtual-hls-and-fallbacks` (prueba empírica en TV real vía `CAPABILITY_PROBE`)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1_implemented/sot.md#mkv-virtual-hls-and-fallbacks`
  - `resolved`: `2026-12-30` (`anchored_only` en `/spec-interview` de `mkv-virtual-hls-and-fallbacks`) — Se adopta la cascada determinista: (1) `virtual_hls_v3` si `canPlay.hls_native` es no vacío y el MKV posee `Cues`; (2) `direct_mkv` si el navegador rechaza `.m3u8` o falta `Cues` (`ERR_MEDIA_MKV_NO_CUES`) y `canPlay.mkv` es no vacío; (3) fallback primario único `fmp4_progressive` (`/media/<sid>/stream.mp4?t=<sec>`, `Accept-Ranges: none`, `baseTimeOffset` en ES5, sin `cache_mp4` según `DEC-08`). La prueba empírica física en Smart TV real sigue sujeta al `revisit_trigger` de `DEC-06`/`DEC-08`.
- **OQ-2 (Passthrough AC-3/E-AC-3 en navegador TV real):** Confirmar si el navegador del TV objetivo decodifica AC-3/E-AC-3 (`[Requiere prueba en TV real]`) sin quedar mudo.
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `rust-http-mp4-engine` y `mkv-virtual-hls-and-fallbacks` (validación `canPlay.ac3` / `canPlay.eac3` en TV real)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1_implemented/sot.md#shared-architecture`
  - `resolved`: `2026-12-30` (`anchored_only` en `/spec-interview` de `mkv-virtual-hls-and-fallbacks`) — En remux HLS v3 y MKV multipista se prioriza siempre pista compatible (`AAC-LC > MP3 > AC-3/E-AC-3` validado por `CAPABILITY_PROBE`); si AC-3/E-AC-3 es la única pista, la sesión entra en `LoadedProvisional` (`WARN_PENDING_CAPABILITY_PROBE`) y rechaza con `ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED` (`415`) cuando `canPlay.ac3`/`canPlay.eac3` retorna `""`. La prueba empírica física en Smart TV real sigue sujeta al `revisit_trigger` de `DEC-06`.
- **OQ-3 (Visibilidad de `#sub-overlay` DOM sobre `<video>` en fullscreen y soporte `<track>`):** Verificar si el plano hardware de video oculta `#sub-overlay` en pantalla completa (`[Requiere prueba en TV real]`).
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `subtitles-dual-pipeline` (prueba fullscreen en TV real)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1_implemented/sot.md#subtitles-dual-pipeline`
  - `resolved`: `2026-12-30` (`anchored_only` en `/spec-interview` de `subtitles-dual-pipeline`) — Se adopta `#sub-overlay` DOM ES5 como modo principal (incluido fullscreen sobre `#player-stage`), conmutación manual a `<track>` WebVTT vía tecla Amarilla (`405`) o ante fullscreen nativo exclusivo de `<video>` (ocultando `#sub-overlay` para evitar duplicados), y reversión automática a `#sub-overlay` emitiendo `ERR_SUB_TRACK_IGNORED_BY_TV` si `textTracks` no está disponible, falla `mode = 'showing'` o el usuario revierte manualmente. La verificación física en Smart TV real queda sujeta al `revisit_trigger` de `DEC-06`.
- **OQ-4 (Techo real 60p/bitrate en NetCast y tecla Return de otros fabricantes):** Medir límites reales de reproducción FHD y códigos de retorno del control remoto (`[Requiere prueba en TV real]`).
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `legacy-tv-web-client` (prueba de control remoto y bitrate en TV real)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1_implemented/sot.md#legacy-tv-web-client`

## Future Possibilities

- Salida pragmática Plan B (C++/NDK `libavformat` vía `rsmpeg` bajo LGPLv2.1 con `--disable-encoders --disable-decoders --disable-gpl`) únicamente si pruebas con bibliotecas MKV reales exceden el subconjunto soportado por `matroska-demuxer`.
- Soporte para contenedores MPEG-TS (`.ts`/`.m2ts`) sin índice Cues y perfiles adicionales de navegadores Smart TV legacy.

## Completed

- [x] `rust-http-mp4-engine` (archived 2026-12-30) — Motor nativo `liblanstream.so` (JNI directo `7` funciones, `catch_unwind`, sin `cacheDir`), pool `pread64` `12×256 KB` (`3 MB`), Hyper `http1_only` RFC 9110 (`HEAD`/`200`/`206`/`multipart`/`416`/`410`/`415`/`503`), `POST /api/telemetry <= 16 KB` + `CAPABILITY_PROBE`, Virtual Fast-Start MP4 (`shiguredo_mp4`, `stco` → `co64`), ring buffer `500` eventos y harness `cucumber-rs` (`34/34` escenarios, `212/212` steps).
- [x] `legacy-tv-web-client` (archived 2026-12-30) — Cliente web legacy autocontenido en `/` (`web/index.html`, HTML5 + CSS2.1 + ES5 estricto, mismo origen, `Cache-Control: no-store`, `/media/<sid>/*`), gesto único `play()` + fullscreen en `#player-stage`, control D-Pad/Pointer, `CAPABILITY_PROBE` + `POST /api/telemetry`, watchdog de 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`), captura `MediaError` 1–4 / `window.onerror`, panel diagnóstico `ERR_*` y pruebas de embed/verificación (`rust/tests/web_client_embed.rs`, `web/tests/verify_legacy_tv.mjs`).
- [x] `android-server-survival-saf` (archived 2026-12-30) — App Kotlin + Compose M3 (`edge-to-edge`), proceso aislado `:server` (`LanStreamService`, `connectedDevice`, `10` permisos exactos, `networkSecurityConfig`, `Service.onTimeout` API 35 `ERR_AND_FGS_TIMEOUT`), `WakeAndWifiLockManager` (`PARTIAL_WAKE_LOCK` `30 min`/`60 s`, `WIFI_MODE_FULL_LOW_LATENCY`), `BatteryOptimizationAuditor` (`ERR_AND_BATTERY_RESTRICTED`), `WifiNetworkMonitor` (`TRANSPORT_WIFI`, `ERR_NET_WIFI_DROPPED`), `ILanStreamService.aidl` + `NativeLanStream` (`7` funciones JNI), SAF `detachFd()` (`subFd = -1`) + polling `250–500 ms` pausado en `onStop()`, `liblanstream.so` (`arm64-v8a`, `PT_LOAD 0x4000`, `web/index.html` real embebido) y `42/42` tests unitarios JVM en verde.
- [x] `subtitles-dual-pipeline` (archived 2026-12-30) — Normalización UTF-8 sin BOM (BOM + UTF-32 manual + chardetng/encoding_rs, techo 10 MB, magic bytes MicroDVD vs VobSub/PGS), SRT/ASS/SSA/WebVTT/MicroDVD, extracción embebida MP4 `tx3g` (`es`/`spa`), rutas HTTP `/media/<sid>/subs.json` y `/subs.vtt?offset_ms=` fuera del semáforo de 8 conexiones, Overlay DOM ES5 (`#sub-overlay`, `textContent`, `maxEndPrefix`, menú Amarilla `405`) + fallback `<track>` (`ERR_SUB_TRACK_IGNORED_BY_TV`), selector SAF opcional en Android (`ILanStreamService.aidl`, cierre PFD/FD garantizado), conciliación `GF-06` (`@sc-rust-http-mp4-engine-22`), y `liblanstream.so` (`arm64-v8a`, `PT_LOAD 0x4000`).
- [x] `mkv-virtual-hls-and-fallbacks` (archived 2026-12-30) — Demux EBML (`matroska-demuxer` `0.8.3` + `PreadReader` `256 KB`, `AVCC` `lengthSizeMinusOne` `{0,1,3}`, `ContentCompAlgo::Stripping`, parser EBML de `Cues` con `ERR_MEDIA_MKV_NO_CUES` no fatal, subtítulos embebidos `S_TEXT/{UTF8,ASS,SSA}` `<= 10 MB` y rechazo `S_HDMV/PGS`/`S_VOBSUB`), muxer MPEG-TS 188 B (`PAT`/`PMT` por segmento, `PCR <= 100 ms`, AUD + SPS/PPS antes de IDR, DTS monotónico `0 <= DTS <= PTS`, `ADTS profile = 1`, descriptores PMT `AC-3`/`E-AC-3`), Virtual VOD HLS v3 (`master.m3u8`, `seg_<n>.ts`, semáforo `hls_remux_sem` de `2` remuxes / timeout `10 s` → `503` + `ERR_HTTP_MAX_CONNS`, fail-fast `413` `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` `< 15 MB`), `Direct Play` MKV (`Range` RFC 9110), fallback primario único `fmp4_progressive` (`/media/<sid>/stream.mp4?t=<sec>`, `Accept-Ranges: none`, `X-Vid2Local-Base-Offset-Ms`, sin `cache_mp4` por `DEC-08`) y cascada ES5 en `web/index.html` con `HEAD` previo (`baseTimeOffsetMs`, `duration_ms`, supresión de `diagPanel` en fallbacks intermedios).

