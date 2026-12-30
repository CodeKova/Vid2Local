# Goldfish Review — `legacy-tv-web-client`

Status: resolved
Risk Tier: Tier 3
isolation_mode: fresh_subagent
reviewers_not_run: []
rounds_used: 1

## Revisores ejecutados en paralelo directo

| Revisor | Persona | `isolation_mode` | `BLOCKER` | `MAJOR` | `ESCALATE` | `NIT` |
| :--- | :--- | :--- | ---: | ---: | ---: | ---: |
| `gf-comp` | `comprehension` | `fresh_subagent` (`[HOST ISOLATION HEADER — OQ-IG-01]`) | 0 | 5 | 0 | 5 |
| `gf-fid` | `decision_fidelity` | `fresh_subagent` | 0 | 0 | 0 | 4 |
| `gf-code` | `codebase_details` | `fresh_subagent` | 0 | 0 | 0 | 4 |

## Resoluciones aplicadas (pre-lock)

- **`MAJOR` (`gf-comp` #1 — ubicación de 3 `<script>`, guarda anti-bucle y hook temprano):** resuelto en `design.md` §2.2 (`<script>` #1 en `<head>` con `_errCount < 3` / `_errInFlight` y cola `window.__VID2LOCAL_PENDING_ERROR__`; `<script>` #2 y #3 al cierre de `<body>`).
- **`MAJOR` (`gf-comp` #2 + `gf-code` #1/#2 — `204 No Content`, `JSON.parse` solo en `200` y `warnings[i].code`):** resuelto en `design.md` §1 y §4.2 (solo parsear JSON con `xhr.status === 200`; `warnings[i].code` porque `WarningDto` es `{code, detail}`; fallback silencioso ante timeout/`204`/red sin abrir error falso).
- **`MAJOR` (`gf-comp` #3 — precedencia `Back`, `Stop (413)` y clamping de seek):** resuelto en `design.md` §3.3 (`±10 s`/`±30 s` acotados a `0..duration`, `Stop` cancela watchdog/stall y sale de fullscreen).
- **`MAJOR` (`gf-comp` #4 + `gf-fid` #4 — `ERR_NET_THROUGHPUT_STALL` y heurística no anclada):** resuelto en `design.md` §4.5 (aviso no bloqueante en `#toast-banner`, debounce `1000 ms` evita doble emisión entre 3er evento y timer `2500 ms`, eliminada heurística `"p. ej. > 5000 ms"`).
- **`MAJOR` (`gf-comp` #5 — verificación sintáctica ES5 en Node 22):** `web/tests/verify_legacy_tv.mjs` valida tanto parseo con `node:vm` (`new vm.Script`) antes de sustitución como auditoría léxica ES5 estricta (incluyendo `for..of`, spread `...`, shorthand de métodos/propiedades, `catch {}`, `let`/`const`/`=>`/`Promise`/`async`/`await`/`fetch(`/template literals/`class`/`.includes(`/`Object.assign`) y aserciones vía `node:assert` sin `process.exit`.
- **`NIT` (`gf-code` #3 — `escape_json_for_html_script` es `pub(crate)`):** anotado en `tasks.md` (`w1-rust-embed` prueba escape vía `GET /` usando `runtime().session` bajo `Mutex`).
