# Propuesta: `subtitles-dual-pipeline`

- **Risk Tier:** Tier 3 (pipeline de decodificación/normalización en Rust con límite de memoria `10 MB`, extracción MP4 `tx3g`, nuevas rutas HTTP `/subs.json` y `/subs.vtt`, Overlay DOM ES5 + fallback `<track>` con manejo de XSS y extensión AIDL/SAF en Android)
- **Horizonte:** `Active Increment` (`now` — Orden 1 promovido desde `Next Increment`, depende de `legacy-tv-web-client`, `android-server-survival-saf`)
- **Rama:** `feat/subtitles-dual-pipeline`
- **SoT (solo lectura):** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L296-L326` (`shared-architecture` `L5-L152`)
- **Intent Digest:** `d8d28344d8b9842a0ec06915d7340713ef9afd83646c1eaf22f622bef1052aff`
- **Decisiones:** `DEC-01`, `DEC-02`, `DEC-03`, `DEC-06` (`OQ-3` auto-resuelta bajo `anchored_only` el `2026-12-30`), `DEC-07` (`1b/1c = Opción 1`)
- **`artifacts_allowed` ampliado (`sot.md#L319`):** `specs-workspace/**`, `rust/**`, `web/**`, `android/**` (incorporación explícita del segundo selector SAF opcional y envío de `subFd`/`subFileName` vía AIDL)

## Why

Los tres incrementos iniciales (`rust-http-mp4-engine`, `legacy-tv-web-client` y `android-server-survival-saf`) ya están integrados en `main`, pero actualmente `subFd` se cierra sin procesarse (`WARN_SUB_IGNORED_IN_ACTIVE`) y `subs_json_url`/`subs_vtt_url` siempre devuelven `null`. Para reproducir películas con subtítulos externos o embebidos en Smart TVs legacy sin recodificar ni depender de OCR, Vid2Local necesita un pipeline dual UTF-8 sin BOM que alimente tanto un Overlay DOM ES5 (`#sub-overlay`) como el fallback nativo `<track>` WebVTT.

## What Changes

- Agregar `rust/src/subtitles.rs` (`chardetng`, `encoding_rs`) con techo `<= 10 MB` (`ERR_SUB_TOO_LARGE`), sniffing de BOM (incluyendo decodificación manual UTF-32 LE/BE), fallback de encoding (`ERR_SUB_ENCODING_FALLBACK`), detección por bytes mágicos de MicroDVD vs VobSub/PGS (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`) y parsers `SRT`, `ASS`/`SSA`, `WebVTT` y `MicroDVD` (`WARN_SUB_MICRODVD_FPS_FALLBACK`, `ERR_SUB_PARSE_EMPTY`).
- Extender `rust/src/mp4_inspector.rs` para exponer `nominal_fps`/`is_vfr` en `MediaInspection` y extraer pistas embebidas MP4 `tx3g` agrupando lecturas `pread64` (`<= 10 MB`), priorizando `es`/`spa` cuando no hay subtítulo externo.
- Conectar `rust/src/saf_io.rs`, `rust/src/jni_bridge.rs` y `rust/src/http_server.rs` para leer `subFd` real (sin `WARN_SUB_IGNORED_IN_ACTIVE`), poblar `subs_json_url`/`subs_vtt_url` en `SessionDto` y servir `/media/<sid>/subs.json` y `/media/<sid>/subs.vtt` (con `?offset_ms=<int>`), fuera del semáforo de `8` conexiones.
- Implementar en `web/index.html` (ES5 estricto) `#sub-overlay` con `textContent`, búsqueda binaria `O(log N)` con retroceso por solapamiento, `ontimeupdate` + `setInterval(..., 100)`, menú D-Pad tecla Amarilla (`405`: `Overlay` / `<track>` / `Tamaño S-M-L` / `Desfase ±0.5 s`) y fallback `<track>` (`mode = 'showing'`, `ERR_SUB_TRACK_IGNORED_BY_TV`).
- Ampliar `ILanStreamService.aidl`, `LanStreamService.kt`, `SafDocumentHelper.kt`, `LanStreamUiState.kt` y `MainActivity.kt` (`android/**`) para un segundo selector SAF opcional enviando `subFd`/`subFileName` sin fugas de PFD.
- Recompilar `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` (`PT_LOAD >= 0x4000`) con `web/index.html` actualizado.

## Non-goals

- Sin OCR para subtítulos bitmap PGS o VobSub (`because` viola la frontera sin transcodificación; se deshabilita la pista con `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`).
- Sin extracción de subtítulos embebidos MKV (`S_TEXT/*`, `S_HDMV/PGS`, `S_VOBSUB`), `because` se activa al aterrizar `matroska-demuxer` en `mkv-virtual-hls-and-fallbacks` (Orden 2).
- Sin múltiples subtítulos simultáneos ni edición de `sot.md` o `.agents/rules/**`.

## Falsified by

- Subtítulos con BOM, UTF-32 o codificación legacy que producen texto corrupto, `0` cues silenciosos o superan `10 MB` bloqueando el video.
- Inyección HTML/XSS vía etiquetas `<i>`/`<script>` en `#sub-overlay`, o `#sub-overlay` y `<track>` visibles duplicados al mismo tiempo.
- Fuga de `ParcelFileDescriptor` de subtítulo en Android o fallo al revertir a `#sub-overlay` cuando el TV ignora `<track>`.

## Open Questions

- Ninguna pregunta `intent_or_outcome` abierta ni sin ancla. `OQ-3` (`kind: technical_default`, `anchor_ref: specs-workspace/artifacts/vid2local-lan-v1/sot.md#subtitles-dual-pipeline`) quedó auto-resuelta bajo `anchored_only` el `2026-12-30` en `specs-workspace/roadmap.md`; su verificación física en TV real sigue `DEC-06`.
