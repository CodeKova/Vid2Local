# Tasks: `legacy-tv-web-client`

## Parallel Execution Plan

| Wave | Lane | Tasks | Exclusive files | Depends on |
| :--- | :--- | :--- | :--- | :--- |
| Wave 0 | `w0-web` | T0 | `web/index.html` | — |
| Wave 1 | `w1-web-verify` | T1 | `web/tests/verify_legacy_tv.mjs` | w0-web |
| Wave 1 | `w1-rust-embed` | T2 | `rust/tests/web_client_embed.rs` | w0-web |

Parallelism: 2 lanes — Wave 0 autoría de `web/index.html` (único archivo autocontenido por `DEC-04`/`DEC-07`); Wave 1 paraleliza en 2 lanes disjuntos la suite estática/funcional ES5 en Node.js (`web/tests/verify_legacy_tv.mjs`) y el test de integración de embebido HTTP/build.rs en Rust (`rust/tests/web_client_embed.rs`).

> **Nota `STEP_GLOBS_NOTES` (`locked_paths_during_apply`):** este plan **no** modifica `rust/tests/bdd.rs`, `rust/tests/bdd/steps.rs`, `rust/src/**` ni `.unchained/invariants.yaml`, evitando cualquier fricción con `tamper-check` v2.2.0 tras `unchained lock`. El test `rust/tests/web_client_embed.rs` vive fuera de `locked_paths_during_apply` y la suite `cargo test --manifest-path rust/Cargo.toml --test bdd` se ejecuta en solo lectura para confirmar no-regresión de los `34` escenarios previos con el `web/index.html` real embebido.

## Implementation Tasks

- [x] T0: Crear `web/index.html` autocontenido (HTML5 + CSS2.1 sin Grid/`--var`/`gap`/`aspect-ratio`, `#player-stage` `#000000` `overflow: hidden`, botones `inline-block` `>= 24px` con foco `3px solid #FFD600`, sin CDN ni `crossorigin`) con exactamente **3 bloques `<script>` separados** (`<script>` #1 `window.onerror` anti-bucle → `ERR_TV_JS_RUNTIME`; `<script>` #2 literal exacto `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;`; `<script>` #3 `"use strict";` ES5 estricto solo `var`/`function () {}`), gesto único OK (`13`)/`onclick` con `video.play()` defensivo (`AbortError` ignorado, otros → `ERR_TV_MEDIA_ERROR`) y fullscreen sobre `#player-stage` (prefijos estándar/`webkit`/`moz`/`ms`), máquina de estados D-Pad/Pointer (`initial`, `playing_hidden_bar`, `controls_visible`, `diag_open`) con `preventDefault()` en `8`/`461`/`32`/`37–40`, Play `415`/Pause `19`/Toggle `10252`/`32`/RW `412`/FF `417`/Stop `413`/Back `461`/`27`/`8`/Amarilla `405` (aviso inocuo en Active)/Azul `406`/Info `457`, `Empty` reload, `CAPABILITY_PROBE` (`10` claves `canPlay` + `apis`) vía XHR protegido (`xhr.timeout = 5000` en `try/catch` + respaldo `setTimeout`/`abort()`) consumiendo `200 OK` `{ok: true, session: SessionDto}`, `video.onerror` (`MediaError` 1–4 + `networkState`/`readyState`/`currentTime`/`message`), watchdog `3 s` con handle único (`ERR_TV_BLACK_SCREEN_NO_VIDEO`), detector `ERR_NET_THROUGHPUT_STALL` (ventana `30 s` / `>= 3` eventos / `>= 2500 ms` continuo, debounce `1000 ms`) y panel diagnóstico de alto contraste `#diag-panel`.
  - Lane: `w0-web`
  - Files: `web/index.html`
  - Depends on: —
  - Verify: `node -e "const fs=require('fs');const h=fs.readFileSync('web/index.html','utf8');const m=h.match(/\/\*__VID2LOCAL_SESSION_JSON__\*\/null/g)||[];if(m.length!==1)process.exit(1);console.log('placeholder=1 bytes='+Buffer.byteLength(h));"`

- [x] T1: Crear `web/tests/verify_legacy_tv.mjs` (Node.js 22 sin dependencias externas, usando `node:assert` sin `process.exit`) con (a) auditoría estática estricta de `web/index.html` (autocontención, cero URLs externas/`crossorigin`, CSS2.1 prohibiciones y reglas `#player-stage`/`#000000`/`overflow: hidden`/`inline-block`/`font-size >= 24px`/`3px solid #FFD600`, exactamente `3` bloques `<script>`, marcador literal `/*__VID2LOCAL_SESSION_JSON__*/null` único, parseo sintáctico con `new vm.Script` antes de sustitución y prohibición léxica de `let`/`const`/`=>`/`Promise`/`async`/`await`/`fetch(`/template literals/desestructuración/`class`/`.includes(`/`Object.assign`/`for..of`/`...`/`catch {}` fuera de comentarios/strings) y (b) suite funcional `node:vm` con DOM/XHR/video/reloj simulados validando los escenarios `@sc-legacy-tv-web-client-01..02` y `04..19`.
  - Lane: `w1-web-verify`
  - Files: `web/tests/verify_legacy_tv.mjs`
  - Depends on: T0
  - Verify: `node web/tests/verify_legacy_tv.mjs`

- [x] T2: Crear `rust/tests/web_client_embed.rs` validando que `EMBEDDED_INDEX_HTML` compilado vía `rust/build.rs` coincide byte a byte con `../web/index.html`, que `GET /` reemplaza el marcador literal por `SessionDto` con `<`, `>`, `\u2028` y `\u2029` escapados (escribiendo `runtime().session` bajo `Mutex` si hay >1 test, ya que `escape_json_for_html_script` es `pub(crate)`) preservando los `3` bloques `<script>` y las cabeceras `Cache-Control: no-store, no-cache, must-revalidate` y `Pragma: no-cache`, que `GET /api/session` responde `404`, y que `POST /api/telemetry` acepta el `CAPABILITY_PROBE` con las `10` claves `canPlay` y `apis` devolviendo `200 OK` `{ok: true, session: SessionDto}` (`@sc-legacy-tv-web-client-03` y parte de servidor de `@sc-legacy-tv-web-client-13`). Re-ejecutar `bdd` en solo lectura para verificar no-regresión de los `34` escenarios de `rust-http-mp4-engine`.
  - Lane: `w1-rust-embed`
  - Files: `rust/tests/web_client_embed.rs`
  - Depends on: T0
  - Verify: `cargo test --manifest-path rust/Cargo.toml --test web_client_embed && cargo test --manifest-path rust/Cargo.toml --test bdd`

## Must-Be-True

- **`OUT-1` / `falsified_by` (Autocontención, CSS2.1, ES5 estricto y 3 `<script>`):** `@sc-legacy-tv-web-client-01..02` en verde (cero CDN/`crossorigin`, `#player-stage` `#000000` `overflow: hidden`, botones `inline-block >= 24px` foco `3px solid #FFD600`, cero Grid/`--var`/`gap`/`aspect-ratio`, 3 `<script>` separados con marcador literal exacto `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;` y parseo ES5 limpio antes de sustitución). Verify: T0, T1.
- **`OUT-1` (Integración `rust/build.rs` e inyección escapada en `GET /`):** `@sc-legacy-tv-web-client-03` en verde (`EMBEDDED_INDEX_HTML` idéntico a `web/index.html`, escape `<`/`>`/`\u2028`/`\u2029`, 3 `<script>` conservados, `no-store`/`Pragma: no-cache` y no-regresión de `bdd` `34/34`). Verify: T2.
- **`OUT-1` (Gesto único, fullscreen en `#player-stage` y D-Pad/Pointer):** `@sc-legacy-tv-web-client-04..12` en verde (`Empty` reload en OK `13`, `play()` defensivo + fullscreen `#player-stage`, `preventDefault` en `8`/`461`/`32`/`37–40`, distinción `415`/`19`/`10252`/`32`/`37–40`/`412`/`417`/`413`, Back `461`/`27`/`8`, Amarilla `405` aviso inocuo en Active, Azul `406`/Info `457` panel diagnóstico y filtro `AbortError` vs `ERR_TV_MEDIA_ERROR`). Verify: T0, T1.
- **`OUT-2` (`CAPABILITY_PROBE` XHR protegido y consumo inmediato `200 OK`):** `@sc-legacy-tv-web-client-13` en verde (`10` claves `canPlay` + `apis`, `xhr.timeout = 5000` en `try/catch` + `setTimeout`/`abort()`, consumo de `SessionDto` mostrando `error` al instante y compatibilidad verificada con `POST /api/telemetry`). Verify: T0, T1, T2.
- **`OUT-2` / `falsified_by` (`ERR_TV_JS_RUNTIME`, `ERR_TV_MEDIA_ERROR`, watchdog `3 s` y `ERR_NET_THROUGHPUT_STALL`):** `@sc-legacy-tv-web-client-14..19` en verde (`window.onerror` anti-bucle, `MediaError` 1–4 con metadatos, watchdog `3000 ms` handle único cancelado en `pause`/`ended`/`emptied`/`seeking`/`error` y reiniciado en `playing`, disparo `ERR_TV_BLACK_SCREEN_NO_VIDEO` con `videoWidth === 0` avanzando tiempo, stall `30 s` / `>= 3` eventos / `>= 2500 ms` continuo con debounce `1000 ms`). Verify: T0, T1.

## Documentation Impact Classification (Diátaxis + Tier A/B/C)

- **`docs/USER_GUIDE.md` / `docs/.i18n-manifest.json` / `CHANGELOG.md`:** Aún no existen en el repositorio greenfield (`AGENTS.md` difiere `/spec-docs` hasta después del primer incremento consolidado); no se crean ni modifican en este cambio.
- **`README.md` (Tier A):** Sin cambios requeridos en Orden 2; prohibido añadir encabezados `###` huérfanos.
- **`.unchained/invariants.yaml` (Gobernanza):** Permanece intacto en este cambio.
- **`SOURCE_OF_TRUTH_NOTES`:** Ninguna (`sot.md` alineado 100%, `OQ-4` anclada bajo `anchored_only`).
