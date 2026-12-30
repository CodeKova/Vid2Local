# Diseño Técnico: `legacy-tv-web-client`

> **Origen autorizado:** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L202-L255` y `#shared-architecture` (`L5-L152`). `Risk Tier: Tier 3`. `DEC-02`, `DEC-04`, `DEC-06`, `DEC-07` (`1a = Opción 1`, `1b = Opción 1`).

## 1. Artefactos y Fronteras de Integración

- **`web/index.html`** (único artefacto web de producto): documento HTML5 autocontenido con CSS2.1 e inline JS ES5 estricto. Cero dependencias externas, cero CDN, mismo origen `http://<IP>:<PUERTO>`, sin CORS ni atributo `crossorigin` en `<video>` o `<track>`.
- **Integración con `rust-http-mp4-engine` (sin editar `rust/src/**` ni `rust/build.rs`):**
  - `rust/build.rs` emite `cargo:rerun-if-changed=../web/index.html`, lee `../web/index.html` y exige exactamente `1` ocurrencia del marcador literal `/*__VID2LOCAL_SESSION_JSON__*/null`.
  - `rust/src/lib.rs` expone `EMBEDDED_INDEX_HTML` con el contenido compilado.
  - `rust/src/http_server.rs` (`handle_index_any`) sirve `GET /` con `Content-Type: text/html; charset=utf-8`, `Cache-Control: no-store, no-cache, must-revalidate` y `Pragma: no-cache`, reemplazando el marcador por el `SessionDto` escapado (`<` → `\u003c`, `>` → `\u003e`, `\u2028`, `\u2029`). No existe `GET /api/session` (`404`).
  - `POST /api/telemetry` acepta JSON `<= 16 KB` (con timeout de lectura `10 s` en servidor): `type: "CAPABILITY_PROBE"` con `session_id` activo devuelve `200 OK` `{ok: true, session: SessionDto}`; con `session_id` no nulo distinto/inexistente devuelve `204 No Content` vacío; `type: "EVENT" | "ERROR"` devuelve `204 No Content`.

## 2. Estructura de `web/index.html` (CSS2.1 y 3 bloques `<script>`)

### 2.1 CSS2.1 estricto (motores 2013–2016)
- **Prohibido:** `display: grid`, `grid-*`, variables CSS (`--*`), `var(`, `gap`, `row-gap`, `column-gap`, `aspect-ratio`.
- **Contenedor raíz `#player-stage`:** `position: fixed; top: 0; left: 0; width: 100%; height: 100%; background: #000000; overflow: hidden;` (fullscreen aplicado sobre `#player-stage` para preservar visibilidad de `#sub-overlay` futuro).
- **Elementos de UI:**
  - `#tv-video` ocupando `100%`×`100%` dentro de `#player-stage`, sin atributo `crossorigin`, con `preload="metadata"` y `playsinline`.
  - `#sub-overlay` contenedor reservado (oculto en `Active Increment`, preparado como hook para `subtitles-dual-pipeline`).
  - `#initial-overlay` con estado de sesión (`Empty` / cargando / error / lista) y botón central preenfocado `#btn-start` (`display: inline-block; font-size: 24px` o mayor).
  - `#controls-bar` inferior con botones `display: inline-block`, tipografía `>= 24px`, foco `3px solid #FFD600`: Play/Pause (`#btn-play-pause`), RW -30s (`#btn-rw`), FF +30s (`#btn-ff`), Stop (`#btn-stop`), Subtítulos (`#btn-subs`), Info/Diag (`#btn-diag`), más barra de progreso/tiempo simple.
  - `#toast-banner` para avisos inocuos (ej. tecla Amarilla `405` en `Active Increment`: `"Subtítulos disponibles en Next Increment"`) y alertas transitorias (`WARN_MEDIA_HIGH_PROFILE_OR_FPS`, `ERR_NET_THROUGHPUT_STALL`).
  - `#diag-panel` de alto contraste (`background: #000000; color: #FFFFFF; border: 3px solid #FFD600;`), mostrando código `ERR_*`, detalle, `state`, `session_id`, `mode`, `codec_summary`, `warnings`, `MediaError`/estado del `<video>`, `ua`, `viewport` y botón de cierre/reintento (`>= 24px`, foco `3px solid #FFD600`).
- **Legibilidad:** diseño fluido basado en porcentajes y márgenes clásicos (sin `gap`/Grid) legible tanto en `1280×720` como en `1920×1080`.

### 2.2 Los 3 bloques `<script>` separados (ES5 estricto)
1. **`<script>` #1 (en `<head>`, guardia temprana `window.onerror`):**
   - ES5 estricto con `var` y `function () {}`.
   - Instala `window.onerror = function (msg, url, line, col, err) { ... }` antes de cargar la sesión o el motor principal.
   - Guarda anti-bucle (`var _errInFlight = false; var _errCount = 0;` con tope `_errCount < 3`) para evitar recursión si `XMLHttpRequest` a `POST /api/telemetry` falla.
   - Si `<script>` #3 aún no registró `window.__VID2LOCAL_SHOW_DIAG__`, guarda el último error en `window.__VID2LOCAL_PENDING_ERROR__` para mostrarlo apenas inicialice el DOM.
   - Envía `{type: "ERROR", session_id: (window.__VID2LOCAL__ && window.__VID2LOCAL__.session_id) || null, code: "ERR_TV_JS_RUNTIME", detail: ...}` vía `XMLHttpRequest` con `xhr.timeout = 5000` (después de `xhr.open()`) dentro de `try/catch` y respaldo `setTimeout(..., 5000)` + `xhr.abort()`.
2. **`<script>` #2 (al cierre de `<body>`, inyección server-side exacta):**
   - Contiene **únicamente**: `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;`
   - ES5 válido incluso antes de la sustitución en servidor (`__VID2LOCAL__ === null`).
3. **`<script>` #3 (al cierre de `<body>`, lógica principal):**
   - Inicia con `"use strict";`.
   - Permitido únicamente `var` y `function () {}`.
   - **Prohibido:** `let`, `const`, `=>`, `Promise`, `async`, `await`, `fetch(`, template literals (`` ` ``), desestructuración, `class`, `Array.prototype.includes`, `Object.assign`, `Map`/`Set`/`Symbol`, `for..of`, spread `...`, `catch {}` sin parámetro y sintaxis ES6+.

## 3. Flujo de Gesto Único, Fullscreen y Máquina de Estados D-Pad/Pointer

### 3.1 Estados modales
- `initial`: pantalla inicial con botón central preenfocado. En `Empty` muestra `"Sin película cargada en el teléfono — pulsá OK para reintentar"` (`OK (13)` ejecuta `window.location.reload()`).
- `playing_hidden_bar`: reproducción activa con `#controls-bar` oculto.
- `controls_visible`: reproducción/pausa con `#controls-bar` visible y foco navegable entre botones.
- `diag_open`: panel diagnóstico `#diag-panel` visible con foco en sus controles.

### 3.2 Gesto único OK (`13`) / `onclick`
Cuando la sesión está lista (`active === true`, `video_url` no nulo y `error === null`):
1. Asigna `video.src = session.video_url` (si aún no está asignado).
2. Invoca `video.play()` de forma defensiva compatible con ES5 y motores modernos:
   ```js
   var p = video.play();
   if (p && typeof p.then === "function") {
     p.then(null, onPlayErr);
   }
   ```
   Donde `onPlayErr(err)` ignora silenciosamente `err && err.name === "AbortError"`; para cualquier otro rechazo envía `ERR_TV_MEDIA_ERROR` a `POST /api/telemetry` y abre `#diag-panel`.
3. Prepara hook no-op/placeholder de subtítulos para `Next Increment`.
4. Solicita fullscreen **sobre `#player-stage`** (nunca fullscreen nativo del elemento `<video>`) probando `requestFullscreen`, `webkitRequestFullscreen`, `mozRequestFullScreen` y `msRequestFullscreen` dentro de `try { ... } catch (e) {}`.
5. Transiciona a `playing_hidden_bar` (mostrando controles brevemente o al presionar flechas/OK).

### 3.3 Mapeo de teclas (`document.onkeydown`) y Pointer
- Ejecuta `event.preventDefault()` (si existe; si no, `event.returnValue = false`) para `keyCode` `8`, `461`, `32`, `37`, `38`, `39`, `40`.
- Soporta eventos Pointer (`onclick`, `onmouseover` para actualizar foco visual en controles).

| Tecla / Evento | `keyCode` | Acción |
| :--- | :--- | :--- |
| Flechas | `37`, `38`, `39`, `40` | En `controls_visible` o `diag_open`: mover foco entre botones enfocables. En `playing_hidden_bar`: `37`/`39` seek corto (`±10 s`), `38`/`40` muestran controles (`controls_visible`). |
| OK / Enter | `13` (y `onclick`) | En `Empty`: `window.location.reload()`. En `initial` con sesión lista: gesto único `play()` + fullscreen `#player-stage`. En `playing_hidden_bar`: alternar a `controls_visible`. En `controls_visible` / `diag_open`: activar botón enfocado. |
| Play (dedicada) | `415` | Invocar `video.play()` defensivo si `video.paused`. |
| Pause (dedicada) | `19` | Invocar `video.pause()`. |
| Play/Pause (toggle) | `10252`, `32` | Alternar reproducción/pausa sobre `#tv-video`. |
| RW / FF | `412`, `417` | Retroceder / avanzar salto largo (`±30 s`, acotado a `0..duration` si es finita). |
| Stop | `413` | Pausar, resetear `currentTime = 0`, cancelar watchdog y timer de stall, salir de fullscreen si está activo y volver a `initial`. |
| Back / Return | `461`, `27`, `8` | Si `diag_open`: cerrar panel y volver al estado previo (`initial` o `playing_hidden_bar`/`controls_visible`). Si `controls_visible`: ocultar controles (`playing_hidden_bar`). Si está en fullscreen: salir de fullscreen (`exitFullscreen` con prefijos). Ancla `OQ-4`. |
| Amarilla | `405` | En `Active Increment`: mostrar aviso inocuo `"Subtítulos disponibles en Next Increment"` sin abrir panel de error ni romper reproducción. |
| Azul / Info | `406`, `457` | Abrir/cerrar `#diag-panel` mostrando el `SessionDto` actual (recibido en `window.__VID2LOCAL__` y actualizado por `200 OK` de `CAPABILITY_PROBE`). |

## 4. Bootstrap, Telemetría XHR, Watchdog y Stall Detector

### 4.1 `sendTelemetry(payload, onSuccess, onError)`
- Usa exclusivamente `new XMLHttpRequest()` hacia `/api/telemetry` (mismo origen).
- `xhr.open("POST", "/api/telemetry", true);`
- `xhr.setRequestHeader("Content-Type", "application/json");`
- Timeout protegido: `xhr.timeout = 5000;` envuelto en `try/catch` (después de `xhr.open()`), más respaldo `setTimeout(..., 5000)` que llama `xhr.abort()` si no completó; limpia el timer en `onreadystatechange` (`readyState === 4`).
- Serializa JSON de forma acotada (`<= 16 KB`; trunca `detail`/`message`/`ua` si hiciera falta).

### 4.2 `CAPABILITY_PROBE` en `window.onload`
Evalúa `video.canPlayType(...)` en `try/catch` (retornando `""` si falla) con las `10` claves exactas compatibles con `CanPlayDto` en `rust/src/types.rs`:
- `h264_bp`: `video/mp4; codecs="avc1.42E01E"`
- `h264_hp`: `video/mp4; codecs="avc1.640029"`
- `aac`: `audio/mp4; codecs="mp4a.40.2"`
- `mp3`: `audio/mpeg`
- `ac3`: `audio/ac-3`
- `eac3`: `audio/ec-3`
- `hevc`: `video/mp4; codecs="hvc1.1.6.L93.B0"`
- `vp9_mp4`: `video/mp4; codecs="vp09.00.10.08"`
- `mkv`: `video/x-matroska`
- `hls_native`: `application/vnd.apple.mpegurl`

Incluye `apis`:
- `fullscreen`: boolean (`!!(stage.requestFullscreen || stage.webkitRequestFullscreen || stage.mozRequestFullScreen || stage.msRequestFullscreen)`)
- `textTracks`: boolean (`!!(video && video.textTracks)`)
- `xhrTimeout`: boolean (si asignar `timeout` en XHR no lanza excepción)

Envía `{type: "CAPABILITY_PROBE", session_id: sessionIdOrNull, ua: navigator.userAgent || "", viewport: {w, h}, canPlay: {...}, apis: {...}}`.
Al recibir respuesta de `POST /api/telemetry`:
- Solo invoca `JSON.parse` cuando `xhr.status === 200` (si retorna `204 No Content`, timeout o error de red, conserva `window.__VID2LOCAL__` sin abrir error falso).
- Si `xhr.status === 200` con `{ok: true, session: SessionDto}`:
  - Actualiza `currentSession = data.session`.
  - Si `currentSession.error !== null && currentSession.error !== undefined`: abre `#diag-panel` mostrando `error.code` y `error.detail` sin intentar reproducir.
  - Si `currentSession.state === "Empty"`: muestra `"Sin película cargada en el teléfono — pulsá OK para reintentar"`.
  - Si `currentSession.warnings` contiene un objeto `WarningDto` con `warnings[i].code === "WARN_MEDIA_HIGH_PROFILE_OR_FPS"`: muestra aviso transitorio en `#toast-banner` sin bloquear reproducción.

### 4.3 Eventos de video y `ERR_TV_MEDIA_ERROR`
- Reporta `type: "EVENT"` con códigos `loadedmetadata`, `playing`, `seeked`.
- En `video.onerror`: extrae `MediaError` (`code` 1–4 o `0` si `video.error === null`, `message || ""`), `networkState`, `readyState` y `currentTime`, envía `{type: "ERROR", session_id, code: "ERR_TV_MEDIA_ERROR", detail, media: {error_code, network_state, ready_state, current_time, message}}` y abre `#diag-panel`.

### 4.4 Watchdog de `3 s` (`ERR_TV_BLACK_SCREEN_NO_VIDEO`)
- Único handle `watchdogTimer`.
- Al disparar `playing`: cancela cualquier timer previo (`clearTimeout`), guarda `watchdogT0 = video.currentTime` y arma `setTimeout(..., 3000)`.
- Se cancela en `pause`, `ended`, `emptied`, `seeking` y `error`.
- Al vencer: si `!video.paused && video.currentTime > watchdogT0 && video.videoWidth === 0`, envía `{type: "ERROR", session_id, code: "ERR_TV_BLACK_SCREEN_NO_VIDEO", detail: ...}` y abre `#diag-panel`.
- *Límite documentado:* `videoWidth === 0` no detecta pantalla negra del decodificador HW con metadatos `videoWidth > 0`.

### 4.5 Detector `ERR_NET_THROUGHPUT_STALL`
- Mantiene array de timestamps de eventos `waiting`/`stalled` en ventana deslizante de `30000 ms`, timer de espera continua `2500 ms` y timestamp `lastStallEmitMs` para debounce de `1000 ms` (evita doble emisión entre el 3er evento y el timer `2500 ms`).
- Al disparar `waiting` o `stalled`:
  1. Descarta timestamps anteriores a `now - 30000` y agrega `now`.
  2. Si `stallTimestamps.length >= 3`: emite `ERR_NET_THROUGHPUT_STALL` (respetando debounce `1000 ms`).
  3. Rearma timer de espera continua (`2500 ms`) si no está armado; si vence estando aún esperando (`!video.paused && !video.ended`), emite `ERR_NET_THROUGHPUT_STALL` (respetando debounce `1000 ms`).
- Al disparar `playing` / `timeupdate` estable (cuando `currentTime` avanza) o `pause` / `ended` / `error`: cancela el timer de espera continua; al reanudar reproducción estable (`playing` sin `waiting`/`stalled`), limpia la ventana de timestamps.
- Muestra aviso no bloqueante en `#toast-banner` con `ERR_NET_THROUGHPUT_STALL` indicando posible cuello de botella Wi-Fi 2.4 GHz o ahorro DTIM.

## 5. Estrategia de Verificación (sin tocar `locked_paths_during_apply`)

- **`web/tests/verify_legacy_tv.mjs`** (Node.js 22 estándar, cero paquetes npm adicionales):
  - Análisis estático de `web/index.html`: autocontención (sin URLs externas ni `crossorigin`), CSS2.1 (cero Grid/`--var`/`var(`/ `gap`/`aspect-ratio`, presencia de `#player-stage`/`#000000`/`overflow: hidden`/`inline-block`/`>= 24px`/`3px solid #FFD600`), exactamente 3 `<script>` con sus roles exactos, marcador literal `/*__VID2LOCAL_SESSION_JSON__*/null` exacto (1 ocurrencia), parseo sintáctico limpio antes de sustitución y auditoría léxica ES5 estricta sobre los 3 `<script>` (sin `let`/`const`/`=>`/`Promise`/`async`/`await`/`fetch(`/`` ` ``/desestructuración/`class`/`.includes(`/`Object.assign` fuera de comentarios y literales string).
  - Pruebas funcionales en `node:vm` con mocks deterministas de `window`, `document`, `XMLHttpRequest`, `HTMLVideoElement` y reloj simulado (`setTimeout`/`clearTimeout`/`Date.now`), cubriendo todos los escenarios comportamentales (`OUT-1`, `OUT-2`, `falsified_by`).
- **`rust/tests/web_client_embed.rs`** (nuevo test de integración Rust fuera de `locked_paths_during_apply`):
  - Valida que `EMBEDDED_INDEX_HTML` coincide con `../web/index.html`, que `GET /` reemplaza el marcador con `SessionDto` escapado (`<`, `>`, `\u2028`, `\u2029`), conserva los 3 `<script>`, sirve `Cache-Control: no-store, no-cache, must-revalidate` y `Pragma: no-cache`, que `GET /api/session` da `404`, y que `POST /api/telemetry` acepta el `CAPABILITY_PROBE` con las `10` claves `canPlay` y `apis` devolviendo `200 OK` `{ok: true, session: SessionDto}`.
- **No-regresión BDD existente:** ejecutar `cargo test --manifest-path rust/Cargo.toml --test bdd` sin modificar `rust/tests/bdd.rs` ni `rust/tests/bdd/steps.rs` (evitando conflictos con `locked_paths_during_apply` y `tamper-check.js` v2.2.0).

## 6. Decisiones de Entrevista (`anchored_only`) y Notas `SOURCE_OF_TRUTH`

- **`OQ-4`** (`kind: technical_default`, `anchor_ref: specs-workspace/artifacts/vid2local-lan-v1/sot.md#legacy-tv-web-client`): auto-resuelta bajo política `anchored_only` manteniendo perfil seguro H.264 8-bit `<= L4.1` / `20 Mbps` / `30p` y mapeo base `461`/`27`/`8`. Revisión empírica en TV real pendiente (`[Requiere prueba en TV real]`).
- **`DEC-07` (`1a`, `1b`)**: ya selladas; sin necesidad de enmiendas a `sot.md`.
- **`SOURCE_OF_TRUTH_NOTES`:** Ninguna.
