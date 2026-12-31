# Revisión Goldfish Pre-Código — `mkv-virtual-hls-and-fallbacks`

Status: resolved
Risk Tier: 3
Isolation Mode: fresh_subagent
Reviewers Requested: [comprehension, decision_fidelity, codebase_details, design_critic]
Reviewers Completed: [comprehension, decision_fidelity, codebase_details, design_critic]
Reviewers Not Run: []
Rounds Executed: 1

## Resumen de Hallazgos y Resoluciones (Ronda 1)

| Revisor | Veredicto Inicial | BLOCKER | MAJOR | ESCALATE | NIT | Estado Post-Corrección |
| :--- | :--- | :---: | :---: | :---: | :---: | :--- |
| `comprehension` | `NEEDS_FIX` | 0 | 3 | 0 | 4 | Resuelto |
| `decision_fidelity` | `CLEAN` | 0 | 0 | 0 | 4 | Resuelto |
| `codebase_details` | `NEEDS_FIX` | 0 | 4 | 0 | 2 | Resuelto |
| `design_critic` | `NEEDS_FIX` | 1 | 4 | 1 | 4 | Resuelto |

### Decisiones / Correcciones Aplicadas
1. **`lengthSizeMinusOne` en AVCC (`BLOCKER`/`MAJOR`):** Corregido en `proposal.md`, `design.md`, `features/mkv-virtual-hls-and-fallbacks.feature`, `delta.yaml` y `tasks.md` al dominio ISO/IEC 14496-15 `{0, 1, 3}` (`nal_length_size = lengthSizeMinusOne + 1` en `{1, 2, 4}` bytes), rechazando `2` con `ERR_MEDIA_MKV_PARSE_FAILED`.
2. **Sincronización de `baseTimeOffsetMs` con snap `CuePoint <= t` (`MAJOR`):** `seekProgressive(targetSec)` ejecuta `HEAD /media/{sid}/stream.mp4?t=<targetSec>` vía XHR (sin `hls_remux_sem`) para leer `X-Vid2Local-Base-Offset-Ms` antes de recargar `video.src`.
3. **Orden anti-deadlock de semáforos y RAII (`MAJOR`):** `hls_remux_sem` (2 permisos, compartido por TS y GET `stream.mp4`, timeout `10 s` → `503`/`ERR_HTTP_MAX_CONNS`) se adquiere primero antes de `media_sem`, moviendo ambos `OwnedSemaphorePermit` al stream para liberación inmediata en drop/`EPIPE`/`ECONNRESET`.
4. **MPEG-TS / ADTS / PMT (`MAJOR`):** `PAT`+`PMT` al inicio de cada `seg_<n>.ts`, `PCR` en cada PES de video (`<= 100 ms`), offset inicial DTS por GOP garantizando `0 <= DTS <= PTS` monotónico, `ADTS profile = AudioObjectType - 1 = 1` para AAC-LC y descriptores PMT `AC-3` (`0x81`, reg `0x05`/`0x6A`) / `E-AC-3` (`0x87`, desc `0x7A`).
5. **Contrato `ActiveSession` / `web/index.html` (`MAJOR`):** `ActiveSession` extendido con `SessionPayload { Mp4(VirtualFileLayout), Mkv(Arc<MkvSession>) }` preservando `GET /media/{sid}/video.mp4`. `T3` y `design.md §7` actualizados con `isSessionReady()`, `canPlay` persistido, `updateProgressUI()`, `seekBy()` → `seekProgressive()`, `buildVttUrl()` y supresión de `diagPanel` en saltos de cascada.
6. **Códigos HTTP faltantes (`ESCALATE`):** `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` evaluado fail-fast `< 15 MB` antes de `200 OK` respondiendo `413 Payload Too Large` JSON. En MKV sin `Cues`, `GET /media/{sid}/stream.mp4?t=30` ignora `t > 0`, inicia linealmente desde `t = 0` con `X-Vid2Local-Base-Offset-Ms: 0` y deshabilita FF/RW en `web/index.html`.
7. **Desacoplamiento `load_subtitles_non_fatal` y `PreadReader` (`MAJOR`):** Generalización `EmbeddedSubtitleSource::{Mp4Tx3g, MkvText}`; `PreadReader` propio con `FileExt::read_at` y retry `EINTR`; referencia `core_load_media_with_pair` corregida a `rust/src/jni_bridge.rs`; `ERR_MEDIA_MKV_NO_CUES` en `SessionDto.warnings[]` sin poblar `SessionDto.error`.
8. **Escenarios Gherkin (`NIT`):** `feature` y `delta.yaml` re-sincronizados a `16` escenarios (`-09` y `-10` separados, `S_TEXT/SSA` incluido). Validados con `unchained lint` y `archive --dry-run` (`EXIT 0`).
