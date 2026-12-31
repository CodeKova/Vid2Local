# Goldfish Review — `subtitles-dual-pipeline`

- **Status:** resolved
- **Risk Tier:** Tier 3
- **Round:** 1 / 2
- **isolation_mode:** fresh_subagent
- **reviewers_not_run:** []
- **Reviewers run (parallel, read-only, No Code):** `comprehension` (`s1-gf-comp`, `[HOST ISOLATION HEADER — OQ-IG-01]`), `decision_fidelity` (`s1-gf-fid`), `codebase_details` (`s1-gf-code`), `design_critic` (`s1-gf-design`).

## Findings & Resolutions

| ID | Reviewer | Severity | Finding | Resolution |
| :--- | :--- | :--- | :--- | :--- |
| GF-01 | `s1-gf-code` | `BLOCKER` | `rust/src/types.rs:515` (`MediaInspection`) deriva `PartialEq, Eq`; agregar `nominal_fps: f64` no compila con `Eq`. | **Resolved:** T0 actualizado en `tasks.md` para usar `nominal_fps_milli: Option<u32>` (preserva `Eq` y evita errores de punto flotante) o quitar `Eq` si fuera estrictamente necesario. |
| GF-02 | `s1-gf-code` | `MAJOR` | `rust/src/saf_io.rs:58` se llama `into_validated_video_file` (no `into_validated_pair`); `rust/src/http_server.rs:361` usa sintaxis Axum 0.8 `/media/{sid}/...` (no `:sid`). | **Resolved:** T5 actualizado en `tasks.md` con los nombres y sintaxis exactos (`into_validated_video_file` / `/media/{sid}/subs.json`, `/media/{sid}/subs.vtt`). |
| GF-03 | `s1-gf-design` | `MAJOR` | OOM/lectura: exigir lectura acotada (`take(MAX_SUBTITLE_BYTES + 1)`) antes de alocar `Vec<u8>` (incluyendo `sample_size` en `tx3g`) y pre-serializar `subs.json`. | **Resolved:** T1, T2 y T5 actualizados en `tasks.md` para lectura acotada y cache de `subs_json_bytes` + header `X-Content-Type-Options: nosniff`. |
| GF-04 | `s1-gf-design` | `MAJOR` | Fuga PFD/FD en Android: cerrar explícitamente `videoFd` si `videoPfd.detachFd()` tiene éxito y luego `subPfd.detachFd()` falla o `engine.loadMedia(...)` lanza excepción. | **Resolved:** T4 actualizado en `tasks.md` con manejo explícito de cierre en `catch` / retorno temprano. |
| GF-05 | `s1-gf-design` | `MAJOR` | Búsqueda binaria en `#sub-overlay`: detener el retroceso en el primer `end_ms < nowMs` pierde cues largos solapados no contiguos. | **Resolved:** T3 actualizado en `tasks.md` para precomputar `maxEndPrefix` en `web/index.html`. |
| GF-06 | `s1-gf-comp` / `s1-gf-fid` / `s1-gf-code` / `s1-gf-design` | `ESCALATE` | Transición `@sc-rust-http-mp4-engine-22`: `specs-workspace/specs/rust-http-mp4-engine.feature:206` y `rust/tests/bdd/steps.rs:1324-1358` están bajo `locked_paths_during_apply` y verifican `WARN_SUB_IGNORED_IN_ACTIVE` cuando `subFd >= 0`. | **Accepted for post-apply reconciliation:** Ningún applier toca `specs-workspace/specs/**` ni `rust/tests/bdd/**` bajo lock. T5 actualiza solo los unit tests de `saf_io.rs:400` y `jni_bridge.rs:725,734`; el escenario `@sc-rust-http-mp4-engine-22` se documenta como conflicto de transición para conciliación explícita fuera del apply lock. |
| GF-07 | `s1-gf-comp` / `s1-gf-design` | `NIT` | `verify_legacy_tv.mjs:740` testea tecla `405` sin abrir `#diag-panel`; explicitar fórmula `cue + offset_ms` saturado `>= 0` y header `X-Content-Type-Options: nosniff`. | **Resolved:** Incluido en T1, T3 y T5 de `tasks.md`. |
