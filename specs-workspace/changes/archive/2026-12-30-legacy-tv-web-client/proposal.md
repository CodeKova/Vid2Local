# Propuesta: `legacy-tv-web-client`

- **Risk Tier:** Tier 3 (cliente web embebido HTTP/JS/TV, `CAPABILITY_PROBE`, watchdog `3 s` y diagnóstico `ERR_*` para navegadores legacy)
- **Horizonte:** `Active Increment` (`now` — Orden 2, depende de `rust-http-mp4-engine`)
- **Rama:** `feat/legacy-tv-web-client`
- **SoT (solo lectura):** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L202-L255` (`shared-architecture` `L5-L152`)
- **Intent Digest:** `5e1d9e7e5f699bd14171d41469d5fd84c160f2ec226acc7517eb024ba4675232`
- **Decisiones:** `DEC-02`, `DEC-04`, `DEC-06`, `DEC-07` (`1a/1b = Opción 1`)

## Why

`rust-http-mp4-engine` sirve `GET /`, `/media/<sid>/video.mp4` y `POST /api/telemetry`, pero todavía embebe el HTML de respaldo mínimo de `rust/build.rs`. Para reproducir 1080p sin transcodificación en Smart TVs legacy (`LG webOS 1.0–4.x` Chromium 26–53, `NetCast`, `Tizen 2.x+`, `Vewd/Opera TV`), se requiere un documento HTML5 autocontenido en ES5 y CSS2.1 con gesto único, control 5-Way/Pointer, negociación `CAPABILITY_PROBE` y errores `ERR_*` visibles en pantalla.

## What Changes

- Crear `web/index.html` único (CSS2.1 + ES5 inline, mismo origen, sin CORS ni CDN) con **3 `<script>` separados**: `window.onerror` anti-bucle, `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;` y lógica `"use strict";`.
- Implementar `#player-stage` (`#000000`, `overflow: hidden`), botones `inline-block` (`>= 24px`, foco `3px solid #FFD600`), gesto único OK (`13`) → `video.play()` defensivo + fullscreen en `#player-stage`, y máquina de estados D-Pad/Pointer (`initial`, `playing_hidden_bar`, `controls_visible`, `diag_open`).
- Implementar `CAPABILITY_PROBE` (`10` claves `canPlay` + `apis`) vía `XMLHttpRequest` (`xhr.timeout = 5000` en `try/catch` + `setTimeout`/`abort()`), consumo de `200 OK` `{ok: true, session: SessionDto}`, `ERR_TV_JS_RUNTIME`, `ERR_TV_MEDIA_ERROR` (`MediaError` 1–4 y rechazo no-`AbortError`), `ERR_NET_THROUGHPUT_STALL` (`30 s` / `>= 2500 ms`, debounce `1000 ms`), watchdog `3 s` (`ERR_TV_BLACK_SCREEN_NO_VIDEO`) y `#diag-panel`.
- Agregar `web/tests/verify_legacy_tv.mjs` (estático ES5/CSS2.1 + `node:vm`) y `rust/tests/web_client_embed.rs` (embebido `build.rs`, escape JSON y `POST /api/telemetry`).

## Non-goals

- Sin ES6+, CDN, CSS Grid, `--var`, `gap` ni `aspect-ratio`, `because` rompen motores TV 2013–2016.
- Sin `GET /api/session` ni `fetch()`, `because` `DEC-07` fija inyección server-side y `XMLHttpRequest`.
- Sin subtítulos externos ni HLS v3, `because` corresponden a `Next Increment`.
- Sin editar `rust/src/**`, `rust/tests/bdd.rs` ni `rust/tests/bdd/steps.rs`, `because` el contrato de embebido ya existe.

## Falsified by

- Error sintáctico ES5, dependencia externa, CSS/JS moderno prohibido o alteración del marcador `/*__VID2LOCAL_SESSION_JSON__*/null` / 3 `<script>`.
- Pantalla negra muda: `videoWidth === 0` avanzando tiempo tras `3 s` en `playing` sin `ERR_TV_BLACK_SCREEN_NO_VIDEO` ni panel visible.
- Fallo de `CAPABILITY_PROBE`, `MediaError`, `window.onerror` o stall sin telemetría ni visibilidad diagnóstica.

## Open Questions

- **OQ-4 (60p/bitrate en NetCast y Return de otros fabricantes):** `kind: technical_default` — **owner:** `CodeKova` — **trigger:** prueba real vía telemetría — **anchor_ref:** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#legacy-tv-web-client`. Default anclado: H.264 8-bit `<= L4.1` / `20 Mbps` / `30p` (`WARN_MEDIA_HIGH_PROFILE_OR_FPS`) y teclas `461`/`27`/`8`. Sin preguntas `intent_or_outcome` pendientes.
