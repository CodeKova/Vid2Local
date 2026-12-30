# Roadmap

Active Roadmap Artifact: specs-workspace/artifacts/vid2local-lan-v1
Arquitectura compartida (shared-architecture): [artifacts/vid2local-lan-v1/sot.md#L5-L180](artifacts/vid2local-lan-v1/sot.md#L5-L180) `L5-L180`

Hoja de ruta formalizada en Compuerta Humana CFF (`es-AR`, Risk Tier `3`). Referencia detallada de intención y fronteras en `specs-workspace/artifacts/vid2local-lan-v1/`; Fase 3 completó `2` rondas Goldfish Tier 3 (`goldfish-review.md` en `Status: open`, `pending_human_at_cap`). El futuro sellado de `resolve-contract.yaml` contempla `open_questions_policy: anchored_only`, `allow_autopilot: true`, `allow_autoroadmap: true` y `approver: CodeKova` (`DEC-06`), pendiente de aprobación humana explícita y sellado `roadmap-resolve --seal`.

## Active Increment

- `rust-http-mp4-engine` (Orden 1 | Depende de: ninguna | SoT: [artifacts/vid2local-lan-v1/sot.md#L182-L228](artifacts/vid2local-lan-v1/sot.md#L182-L228) `L182-L228`) — Motor nativo `liblanstream.so` (JNI directo `<10` funciones, `catch_unwind`), lector SAF `OwnedFd` + `fstat64` + `pread64` en chunks de 256 KB (`<=4 MB` RAM buffers), servidor HTTP/1.1 estricto RFC 9110 (techo 8 conexiones → `503`/`ERR_HTTP_MAX_CONNS`, `EPIPE`/`ECONNRESET` → `CLIENT_SEEK_ABORT`), frontera sin transcodificación (`ERR_MEDIA_*`), Direct Play MP4 Fast-Start, Virtual Fast-Start MP4 (`shiguredo_mp4`, promoción `stco` → `co64` >4 GB), ring buffer de 500 eventos y harness `cucumber-rs`.
- `legacy-tv-web-client` (Orden 2 | Depende de: `rust-http-mp4-engine` | SoT: [artifacts/vid2local-lan-v1/sot.md#L230-L283](artifacts/vid2local-lan-v1/sot.md#L230-L283) `L230-L283`) — Cliente web legacy autocontenido en `/` (HTML5 + CSS2.1 + ES5 estricto, mismo origen, `Cache-Control: no-store`, `/media/<sid>/*`), gesto único `play()` + fullscreen en `#player-stage`, control D-Pad/Pointer, `CAPABILITY_PROBE` + `POST /api/telemetry`, watchdog de 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`), captura `MediaError` 1–4 / `window.onerror` y panel diagnóstico `ERR_*` en el TV.
- `android-server-survival-saf` (Orden 3 | Depende de: `rust-http-mp4-engine`, `legacy-tv-web-client` | SoT: [artifacts/vid2local-lan-v1/sot.md#L285-L322](artifacts/vid2local-lan-v1/sot.md#L285-L322) `L285-L322`) — App Kotlin + Compose Material 3 (`edge-to-edge`), proceso aislado `:server` con `LanStreamService` (`connectedDevice`, `POST_NOTIFICATIONS`, `Service.onTimeout`), `PARTIAL_WAKE_LOCK`, `WIFI_MODE_FULL_LOW_LATENCY`, `ConnectivityManager.NetworkCallback` IPv4 (bind `0.0.0.0:8080` con reintento `8081–8090`), `networkSecurityConfig` (HTTP saliente deshabilitado; servidor LAN entrante en Rust), auditoría batería One UI (`ERR_AND_BATTERY_RESTRICTED`), selector SAF (`*/*` + `takePersistableUriPermission` + `detachFd()`), consola IPC `250–500 ms` y build `cargo-ndk` (`arm64-v8a`).

## Next Increment

- `subtitles-dual-pipeline` (Orden 1 | Depende de: `legacy-tv-web-client`, `android-server-survival-saf` | SoT: [artifacts/vid2local-lan-v1/sot.md#L324-L354](artifacts/vid2local-lan-v1/sot.md#L324-L354) `L324-L354`) — Normalización de subtítulos externos (`SRT`/`ASS`/`SSA`/`WebVTT`/`MicroDVD` con BOM + `chardetng`/`encoding_rs` → UTF-8 sin BOM → `/subs.json` + `/subs.vtt`), Overlay DOM ES5 (`#sub-overlay`, búsqueda binaria, tamaño y desfase `±0.5 s`) + fallback `<track>` WebVTT (Amarilla `405` y conmutación `ERR_SUB_TRACK_IGNORED_BY_TV`), extracción de embebidos MP4 `tx3g` (MKV texto vía `matroska-demuxer` en Orden 2) y rechazo PGS/VobSub (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`).
- `mkv-virtual-hls-and-fallbacks` (Orden 2 | Depende de: `rust-http-mp4-engine`, `legacy-tv-web-client`, `android-server-survival-saf`, `subtitles-dual-pipeline` | SoT: [artifacts/vid2local-lan-v1/sot.md#L356-L387](artifacts/vid2local-lan-v1/sot.md#L356-L387) `L356-L387`) — Virtual VOD HLS v3 (`.m3u8` + segmentos MPEG-TS de 188 bytes objetivo `2–4 s` alineados a IDR `<15 MB` con `matroska-demuxer` + muxer propio AVCC→Annex-B, DTS y ADTS), fallback único sin transcodificación pendiente de decisión humana `COMP2-02` / `OQ-1` (MP4 Fast-Start en caché UFS 2.2 o fMP4 progresivo `?t=`) y validación empírica vía telemetría en TV real.

### Open Questions

- **OQ-1 (MKV directo vs Virtual VOD HLS v3 `.m3u8` vs fallback MP4 caché / fMP4 `?t=`):** Validar en Smart TV real (`[Requiere prueba en TV real]`) qué vía entrega inicio y seeking estables según `CAPABILITY_PROBE`.
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `mkv-virtual-hls-and-fallbacks` (prueba empírica en TV real vía `CAPABILITY_PROBE`)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1/sot.md#mkv-virtual-hls-and-fallbacks`
- **OQ-2 (Passthrough AC-3/E-AC-3 en navegador TV real):** Confirmar si el navegador del TV objetivo decodifica AC-3/E-AC-3 (`[Requiere prueba en TV real]`) sin quedar mudo.
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `rust-http-mp4-engine` y `mkv-virtual-hls-and-fallbacks` (validación `canPlay.ac3` / `canPlay.eac3` en TV real)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1/sot.md#shared-architecture`
- **OQ-3 (Visibilidad de `#sub-overlay` DOM sobre `<video>` en fullscreen y soporte `<track>`):** Verificar si el plano hardware de video oculta `#sub-overlay` en pantalla completa (`[Requiere prueba en TV real]`).
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `subtitles-dual-pipeline` (prueba fullscreen en TV real)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1/sot.md#subtitles-dual-pipeline`
- **OQ-4 (Techo real 60p/bitrate en NetCast y tecla Return de otros fabricantes):** Medir límites reales de reproducción FHD y códigos de retorno del control remoto (`[Requiere prueba en TV real]`).
  - `kind`: `technical_default`
  - `owner`: `CodeKova`
  - `trigger`: `legacy-tv-web-client` (prueba de control remoto y bitrate en TV real)
  - `anchor_ref`: `specs-workspace/artifacts/vid2local-lan-v1/sot.md#legacy-tv-web-client`

## Future Possibilities

- Salida pragmática Plan B (C++/NDK `libavformat` vía `rsmpeg` bajo LGPLv2.1 con `--disable-encoders --disable-decoders --disable-gpl`) únicamente si pruebas con bibliotecas MKV reales exceden el subconjunto soportado por `matroska-demuxer`.
- Soporte para contenedores MPEG-TS (`.ts`/`.m2ts`) sin índice Cues y perfiles adicionales de navegadores Smart TV legacy.
