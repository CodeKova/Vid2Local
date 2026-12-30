# Legacy Smart TV Web Client Rule — Vid2Local

Aplica al documento web autocontenido servido en `/` para navegadores legacy (LG webOS 1.0–4.x Chromium 26–53, NetCast, Tizen 2.x+, Vewd/Opera TV).

1. **Autocontención y mismo origen:** Servir `/` como un único archivo HTML con CSS y JS incrustados, sin frameworks externos ni dependencias de CDN. Todo (`/`, `/media/<sid>/*`, `/api/telemetry`) comparte esquema, host y puerto (`http://<IP>:<PUERTO>`) para evitar CORS y `crossorigin` en `<track>`.
2. **JavaScript ES5 estricto (`"use strict";`):**
   - Permitido únicamente `var` y `function () {}`.
   - **Prohibido:** `let`, `const`, funciones flecha (`=>`), `Promise`, `async/await`, `fetch()`, template literals, desestructuración, `class`, `Array.prototype.includes` y `Object.assign`.
   - Toda petición HTTP (subtítulos JSON y telemetría) usa `XMLHttpRequest` con timeout explícito (p. ej. `5000 ms`).
3. **CSS2.1 compatible con motores 2013–2016:**
   - **Prohibido:** CSS Grid, variables CSS (`--var`), `gap` y `aspect-ratio`.
   - Contenedor raíz `#player-stage` fijo a pantalla completa (`#000000`, `overflow: hidden`), botones `display: inline-block` con tipografía mínima `24px` y borde de foco `3px solid #FFD600` (legible en 1280×720 y 1920×1080).
4. **Gesto único y control remoto transversal:**
   - Pantalla inicial con botón central preenfocado; pulsar OK (`13`) ejecuta `video.play()`, activa subtítulos y solicita pantalla completa sobre `#player-stage` probando prefijos estándar/webkit/moz/ms.
   - Soportar modo Pointer (`onclick`/`onmouseover`) y 5-Way (`document.onkeydown`): flechas `37–40`, OK `13`, Play/Pause `415`/`19`/`10252`/`32`, RW/FF `412`/`417`, Stop `413`, Back `461`/`27`/`8`, Amarilla `405` (subtítulos) y Azul `406` / Info `457` (diagnóstico).
5. **Subtítulos duales:**
   - Modo principal: Overlay DOM ES5 (`#sub-overlay`) alimentado por `/media/<sid>/subs.json`, sincronizado con `ontimeupdate` + `setInterval(..., 100)` y búsqueda binaria `O(log N)` (ajuste de tamaño y desfase `±0.5 s`).
   - Modo fallback: `<track kind="subtitles">` desde `/media/<sid>/subs.vtt`, forzando `video.textTracks[0].mode = 'showing'` en `load`, `loadedmetadata` y `playing`; ocultar `#sub-overlay` al activarlo para evitar duplicados. Conmutar a Overlay y reportar `ERR_SUB_TRACK_IGNORED_BY_TV` si el TV ignora el track.
6. **Telemetría, watchdog y diagnóstico en TV:**
   - Al ejecutar `window.onload`, enviar `CAPABILITY_PROBE` (`ua`, `viewport`, `canPlayType`, `apis`) vía `POST /api/telemetry`.
   - Reportar `loadedmetadata`, `playing`, ráfagas de `waiting`/`stalled`, `seeked`, `window.onerror` (`ERR_TV_JS_RUNTIME`) y `video.onerror` (`MediaError.code` 1–4, `networkState`, `readyState`, `currentTime`, `err.message || ""`).
   - Ejecutar watchdog de `3 s` tras `playing`: si el tiempo avanza con `video.videoWidth === 0`, disparar `ERR_TV_BLACK_SCREEN_NO_VIDEO`.
   - Mostrar panel diagnóstico de alto contraste con el código `ERR_*` ante error fatal o tecla Azul/Info.
