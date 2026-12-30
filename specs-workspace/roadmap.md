# Roadmap

Hoja de ruta inicial sembrada desde el blueprint técnico de Vid2Local (horizonte alto nivel en `es-AR`). Formalizar `specs-workspace/artifacts/<slug>/sot.md`, bloques `intent:`, `Open Questions` tipadas y sellado con `/spec-roadmap` antes de proponer cambios.

## Active Increment

- Fundación híbrida Kotlin + Rust (`liblanstream.so` vía JNI directo, proceso aislado `:server`, servidor HTTP/1.1 estricto RFC 9110 con `pread64` en chunks de 256 KB y techo de 8 conexiones concurrentes) más reproducción Direct Play MP4 Fast-Start y Virtual Fast-Start MP4 (`shiguredo_mp4` con promoción automática `stco` → `co64`).
- Supervivencia Android 13–16 / Samsung One UI (`ForegroundService` tipo `connectedDevice`, `POST_NOTIFICATIONS`, `PARTIAL_WAKE_LOCK`, `WIFI_MODE_FULL_LOW_LATENCY`, `ConnectivityManager` IPv4 y auditoría de batería One UI) junto con selección persistente vía SAF (`ACTION_OPEN_DOCUMENT` + `detachFd()`).
- Cliente web legacy autocontenido en `/` (HTML5 + CSS2.1 + ES5 estricto, control D-Pad/Pointer, `CAPABILITY_PROBE`, telemetría `POST /api/telemetry`, watchdog de pantalla negra de 3 s y panel diagnóstico `ERR_*` en TV y celular).

## Next Increment

- Normalización dual de subtítulos externos (`SRT`/`ASS`/`SSA`/`WebVTT`/`MicroDVD` con `chardetng`/`encoding_rs` → UTF-8 sin BOM → Overlay DOM ES5 + fallback `<track>` WebVTT; extracción de subtítulos embebidos MP4 `tx3g` y MKV).
- Remuxing virtual al vuelo para MKV compatibles (Virtual VOD HLS v3 `.m3u8` + segmentos MPEG-TS de 2–4 s alineados a keyframes IDR `<15 MB` con `matroska-demuxer` + muxer MPEG-TS propio) y fallbacks sin transcodificación (fMP4 progresivo `?t=` o reempaquetado temporal a MP4 Fast-Start en caché UFS 2.2).
- Validación empírica en TV real de las zonas `[Requiere prueba en TV real]` (reproducción directa de MKV, HLS nativo en navegador webOS/NetCast, passthrough AC-3/E-AC-3 y superposición DOM sobre `<video>` en pantalla completa).

## Future Possibilities

- Salida pragmática Plan B (C++/NDK `libavformat` vía `rsmpeg` bajo LGPLv2.1 sin codificadores ni decodificadores) únicamente si pruebas con bibliotecas MKV reales exceden el subconjunto soportado por `matroska-demuxer`.
- Soporte para contenedores MPEG-TS (`.ts`/`.m2ts`) sin índice Cues y perfiles adicionales de navegadores Smart TV legacy.
