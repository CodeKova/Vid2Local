# Goldfish Pre-Code Review — Vid2Local (`vid2local-lan-v1`)

Status: open

> **Estado honesto al tope de Tier 3 (`rounds_executed: 2`):** se ejecutaron las `2` rondas máximas permitidas para Risk Tier `3` con `4` revisores paralelos frescos en cada ronda (`comprehension`, `decision_fidelity`, `codebase_details`, `design_critic`). Tras la Ronda 2 se aplicó un pase quirúrgico de correcciones deterministas sobre `sot.md` y `roadmap.md` (`fixed_post_r2_unverified`, **sin** simular una Ronda 3 ni auto-aprobar). Permanecen **`2` ítems `ESCALATE` para decisión humana explícita** (`COMP2-02` y `CODE-05` externo en `@codekova/unchained@2.2.0`), más la decisión humana entre cerrar vía `human_accepted_at_cap` (`Status: resolved`) o autorizar una Ronda 3 puntual previa a `roadmap-resolve --seal`.

## Metadatos de Auditoría

```yaml
roadmap_slug: "vid2local-lan-v1"
risk_tier: 3
isolation_mode: "fresh_subagent"
isolation_note: "OQ-IG-01: [HOST ISOLATION HEADER — OQ-IG-01] es una mitigación advisory (best-effort); fresh_subagent aísla el historial previo de conversación pero NO constituye frontera dura frente a reglas de host/workspace auto-inyectadas (AGENTS.md, GEMINI.md, .agents/rules/*.md), conforme al hallazgo empírico HOST_RULE_LEAKED."
reviewers_requested:
  - comprehension
  - decision_fidelity
  - codebase_details
  - design_critic
reviewers_completed:
  - comprehension
  - decision_fidelity
  - codebase_details
  - design_critic
reviewers_not_run: []
rounds_executed: 2
clean_rounds_consecutive: 0
convergence_status: "pending_human_at_cap"
findings:
  blockers_total: 9
  blockers_unresolved: 0
  blockers_fixed_post_r2_unverified: 1
  majors_total: 36
  majors_unresolved: 0
  majors_fixed_post_r2_unverified: 11
  escalations_total: 3
  escalations_unresolved: 2
  contested_with_evidence: 1
  declined_nits: 0
```

> *Nota sobre los contadores:* `blockers_fixed_post_r2_unverified: 1` (`COMP2-01`) y `majors_fixed_post_r2_unverified: 11` (`FID2-01`, `DES2-01`, `DES2-02`, `COMP2-03`..`COMP2-10`) fueron corregidos en el pase quirúrgico post-Ronda 2 pero **no** pasaron por una Ronda 3 automática (tope `<= 2` de Tier 3). `escalations_unresolved: 2` corresponde a `COMP2-02` (default único para `OQ-1`) y `CODE-05` (limitaciones externas de `@codekova/unchained@2.2.0`). `DES-13` (Ronda 1) quedó absorbido y mitigado por diseño y finalmente escalado en `COMP2-02`.

## Paraphrase First (`comprehension`)

### Ronda 1
1. **Problema:** reproducir una película 1080p en segundo plano desde un teléfono por LAN hacia navegadores Smart TV legacy sin transcodificar y con diagnóstico determinista `ERR_*`.
2. **Actor:** usuario con Galaxy A53 (Android 13–16 / One UI) sirviendo HTTP/1.1 local a navegadores webOS/NetCast, Tizen y Vewd.
3. **OUT-n observables:** `rust-http-mp4-engine` (`OUT-1`: `206/416/HEAD pread64 256KB y co64`; `OUT-2`: `ERR_MEDIA_* y 503 >8 sockets`); `legacy-tv-web-client` (`OUT-1`: `HTML5+ES5 unico en / con D-Pad`; `OUT-2`: `CAPABILITY_PROBE y watchdog 3s`); `android-server-survival-saf` (`OUT-1`: `:server connectedDevice y Locks`; `OUT-2`: `SAF detachFd e IPC 500ms`); `subtitles-dual-pipeline` (`OUT-1`: `UTF-8 sin BOM JSON y VTT`; `OUT-2`: `Overlay ES5 y <track>`); `mkv-virtual-hls-and-fallbacks` (`OUT-1`: `HLS v3 TS 2-4s IDR <15MB`; `OUT-2`: `Fallback MP4 o fMP4 ?t=`).
4. **Prohibido (`Non-goals`):** transcodificar audio/video u OCR PGS, acceso remoto fuera de LAN o TLS/HTTPS, catálogo multi-película o Chromecast/AirPlay/DLNA/UPnP, ES6+/CDN en el TV, `MANAGE_EXTERNAL_STORAGE` y Google Play Store (`human_only`).
5. **Prohibido (`artifacts_forbidden`):** `.agents/rules/**`, `.unchained/memory/adrs/**` (sin ADR superador), APKs firmados de producción y rutas fuera del repositorio.

### Ronda 2
El documento define Vid2Local (`vid2local-lan-v1`), un servidor HTTP/1.1 LAN híbrido (Android Kotlin/Compose + motor Rust `liblanstream.so` vía JNI directo) para que un usuario con Galaxy A53 (Android 13–16 / One UI) reproduzca con pantalla apagada 1 película 1080p (+ 1 subtítulo) en navegadores Smart TV legacy (webOS/NetCast, Tizen, Vewd) sin transcodificar y con diagnóstico `ERR_*`. Los `OUT-n` cubren `206/416/HEAD`/`co64` + `ERR_MEDIA_*`/`503` (Rust), HTML5+ES5 + `CAPABILITY_PROBE`/watchdog `3 s` (Web TV), `:server connectedDevice` + SAF `detachFd()`/IPC `500 ms` (Android), UTF-8 JSON/VTT + `#sub-overlay`/`<track>` (`Next` 1) y HLS v3 TS + fallback único (`Next` 2). Quedan prohibidos transcodificación, acceso remoto/TLS, catálogos/DLNA/Chromecast/AirPlay, `MANAGE_EXTERNAL_STORAGE`/Play Store, ES6+/CDN, OCR PGS y escrituras sobre `.agents/rules/**`, ADRs sin ADR superador, APKs firmados o rutas externas (`release_actions: human_only`).

## Resumen por Revisor

| Revisor | Ronda 1 | Ronda 2 | Estado tras pase quirúrgico post-Ronda 2 |
| :--- | :--- | :--- | :--- |
| `comprehension` | `2 BLOCKER`, `10 MAJOR`, `0 ESCALATE`, `5 NIT` | `1 BLOCKER`, `8 MAJOR`, `1 ESCALATE`, `2 NIT` | Fixes aplicados (`fixed_post_r2_unverified`); `COMP2-02` escalado a decisión humana. |
| `decision_fidelity` | `0 BLOCKER`, `4 MAJOR`, `0 ESCALATE`, `4 NIT` | `0 BLOCKER`, `1 MAJOR`, `0 ESCALATE`, `3 NIT` | `FID2-01`, `FID2-02`, `FID2-04` corregidos; `FID2-03` documentado sobre `decision-log.yaml` congelado. |
| `codebase_details` | `1 BLOCKER`, `4 MAJOR`, `1 ESCALATE`, `2 NIT` | **`0 BLOCKER`, `0 MAJOR`, `0 ESCALATE`**, `4 NIT` | Convergido en el repo; `CODE2-01..03` corregidos; `CODE-05` confirmado externo en `@codekova/unchained@2.2.0`. |
| `design_critic` | `5 BLOCKER`, `7 MAJOR`, `1 ESCALATE`, `1 NIT` | `0 BLOCKER`, `2 MAJOR`, `0 ESCALATE`, `3 NIT` | `DES2-01..05` corregidos (`fixed_post_r2_unverified`). |

## Trazabilidad — Ronda 1 (Verificada en Ronda 2)

| ID | Revisor | Severidad | Resumen | Disposición / Resultado en R2 |
| :--- | :--- | :--- | :--- | :--- |
| `CODE-01` | `codebase_details` | `BLOCKER` | `goldfish-review.md` no existía mientras banners lo citaban. | **Cerrado en R2.** Archivo creado y banners sincronizados. |
| `CODE-02` / `COMP-01` / `DES-01` | `codebase_details` / `comprehension` / `design_critic` | `BLOCKER`/`MAJOR` | Inversión de compilación Orden 1 ↔ Orden 2 bajo `include_str!("../../web/index.html")`. | **Cerrado en R2.** `rust/build.rs` con respaldo HTML5/ES5 mínimo y `rerun-if-changed=../web/index.html`. |
| `COMP-02` / `DES-02` | `comprehension` / `design_critic` | `BLOCKER` | Acoplamiento temporal entre `nativeLoadMedia` y `CAPABILITY_PROBE`. | **Refinado en R2 (`COMP2-01`/`DES2-01`).** Máquina `Empty`→`LoadedProvisional`→`Negotiated` cerrada post-R2. |
| `DES-03` | `design_critic` | `BLOCKER` | Fugas `ParcelFileDescriptor`/`raw_fd`, UB si `videoFd < 0` o `subFd == videoFd`, `st_size <= 0`. | **Cerrado en R2** (caso borde `videoFd < 0 && subFd >= 0` corregido post-R2). |
| `DES-04` | `design_critic` | `BLOCKER` | Semáforo `8` sin timeouts, buffers `spawn_blocking`, `nativeStopServer()` sin deadline. | **Refinado en R2 (`DES2-02`/`COMP2-04`).** Timeouts y deadline `<= 2 s` cerrados en R2; semántica pool fijada post-R2. |
| `DES-05` | `design_critic` | `BLOCKER` | `Virtual Fast-Start MP4` rígido, `1–2` iteraciones `stco`→`co64`, `moov` `Direct Play`, recorte `mdat`. | **Cerrado en R2.** Convergencia `<= T + 1`, `moov <= 32 MB`, `mdat 64-bit`, `original_mdat_start..end`, `virtual_len`. |
| `CODE-03` | `codebase_details` | `MAJOR` | Prefijos `rust/`/`android/`, elipsis `...` en paquete Kotlin, etiquetas greenfield. | **Cerrado en R2.** Paquete `com.codekova.vid2local` y prefijos completos (`CODE2-02` limpiado post-R2). |
| `CODE-04` | `codebase_details` | `MAJOR` | `.agents/rules/**` fuera de `CLASS_0_INVIOLABLE_PATHS`/`invariants.yaml` y `hooks.yaml` `targets: []`. | **Cerrado en R2 (documentado).** Brecha explicitada en `sot.md` sin editar `.unchained/invariants.yaml` ni `.unchained/hooks.yaml`. |
| `CODE-05` | `codebase_details` | `ESCALATE` | Limitaciones externas en `@codekova/unchained@2.2.0`: `corpus.js:171` (`domainLang === 'es'` vs `es-AR`), `main.js:1981` (`roadmap-index --check` sin `validateIntents`), `roadmap-resolve.js` (`buildDefaultGoldfishAudit` fija `rounds_executed: 1` y `findings: 0`; `evaluateOpenQuestionsPolicy` no valida `#fragment`). | **Abierto / Escalado (`escalations_unresolved`):** externo a `Vid2Local`. `validateIntents` y `#fragment` verificados con script Node; visible para decisión humana en pausa ociosa previa a `--seal`. *(Ver también nota `--verify-commit-order` en `roadmap-resolve.js:351-396`.)* |
| `CODE-06` | `codebase_details` | `MAJOR` | Códigos faltantes, `GET /api/session` provisional, `CAPABILITY_PROBE`, `subFd = -1`, `10` permisos. | **Cerrado en R2.** |
| `FID-01` | `decision_fidelity` | `MAJOR` | Encabezados omitían `anchored_only`, `allow_autopilot`, `allow_autoroadmap`, `approver: CodeKova`. | **Cerrado en R2.** |
| `FID-02` | `decision_fidelity` | `MAJOR` | Promoción `next` → `now` contradecía `DEC-03` y creaba circularidad con `DEC-06`. | **Remanente `FID2-01` corregido post-R2** (`sot.md` alineado con `DEC-03`). |
| `FID-03` | `decision_fidelity` | `MAJOR` | Asimetría/ranking implícito y *strawman* `ContentProvider.call()` en tablas de trade-offs. | **Cerrado en R2** (sub-mecanismo `startService` en Tabla 3 Opción 3 corregido post-R2 por `FID2-02`). |
| `FID-04` | `decision_fidelity` | `MAJOR` | Bloques YAML `intent:` truncaban `artifacts_forbidden` y omitían `.unchained/invariants.yaml`. | **Refutado con evidencia (`contested_with_evidence`) — Aceptado por `decision_fidelity` en R2:** bloques congelados byte-por-byte por CFF y tope `INTENT_MAX_TOKENS = 140` (`131–139/140`), con puntero explícito a `shared-architecture` en los 5 incrementos. |
| `COMP-03` / `DES-07` / `FID-07` | Varios | `MAJOR`/`NIT` | Presupuesto `RAM >4MB` vs `moov <= 32 MB`, subtítulos `<= 10 MB`, HLS `< 15 MB`. | **Cerrado en R2.** |
| `COMP-04`..`COMP-12`, `DES-06`, `DES-08`..`DES-12`, `DES-14`, `CODE-07`..`CODE-08`, `FID-05`..`FID-06`, `FID-08` | Varios | `MAJOR`/`NIT` | Detalles de `CAPABILITY_PROBE`, subtítulos, HLS v3, permisos Android (`10`), `networkSecurityConfig`, `WakeLock`, `NetworkCallback`, ES5, RFC 9110 y `OQ-2`. | **Cerrados en R2** (residuos menores tratados en Ronda 2 abajo). |
| `DES-13` | `design_critic` | `ESCALATE` | Sobre-alcance de 4 rutas MKV antes de `OQ-1` y caché UFS 2.2 sin limpieza de huérfanos. | **Absorbido en R2 y escalado como `COMP2-02`** para fijar un único fallback primario por decisión humana. |

## Trazabilidad — Ronda 2 y Disposición Post-Ronda 2

| ID | Revisor | Severidad | Resumen | Disposición |
| :--- | :--- | :--- | :--- | :--- |
| `COMP2-01` / `DES2-01` | `comprehension` / `design_critic` | `BLOCKER` / `MAJOR` | `CAPABILITY_PROBE` respondía `204` sin devolver veredicto al TV; `/media/<sid>/*` indefinido ante `Negotiated.error != null`; estado `Empty`, probes `session_id: null`/obsoletos y visor único sin definir. | **`fixed_post_r2_unverified`:** `POST /api/telemetry` responde `200 OK` con `{ok: true, session: SessionDto}` para `CAPABILITY_PROBE`; `/media/<sid>/*` responde `415 Unsupported Media Type` si `Negotiated.error != null`; `Empty` reintenta en `OK (13)`; `last_known_probe` con TTL `10 min`; `session_id` obsoleto → `204`; supuesto explícito de visor único LAN por `ua`. |
| `COMP2-02` | `comprehension` | `ESCALATE` | `OQ-1` bajo `anchored_only` / `allow_autoroadmap` no fija un único fallback default entre `cache_mp4` UFS 2.2 y `fmp4_progressive` `?t=`, generando circularidad temporal y conflicto con `ERR_MEDIA_MKV_NO_CUES`. | **Abierto / Escalado (`escalations_unresolved`):** presentado explícitamente al humano en pausa ociosa con tabla no rankeada de 3 opciones antes de sellar. |
| `COMP2-03` | `comprehension` | `MAJOR` | `direct_mp4` y `virtual_faststart_mp4` no explicaban cómo priorizar pista secundaria AAC-LC/MP3 sobre AC-3/E-AC-3/DTS; HLS v3 sin regla de selección `0x0101`. | **`fixed_post_r2_unverified`:** se fuerza `virtual_faststart_mp4` si la pista principal es incompatible pero existe secundaria compatible (omitiendo/deshabilitando la incompatible en `moov`); `direct_mp4` solo si la principal ya es compatible; HLS v3 prioriza `AAC-LC > MP3 > AC-3/E-AC-3` validado. |
| `DES2-02` / `COMP2-04` | `design_critic` / `comprehension` | `MAJOR` | Contradicción del pool `12 × 256 KB` (`"nunca retenido esperando ACK"` vs liberación inmediata en `EPIPE` dentro de `<= 4 MB`). | **`fixed_post_r2_unverified`:** semántica única cero-copia: cada `GET` retiene a lo sumo `1` slot durante `read_at` + `write_all` (timeout `15 s`), techo total `3 MB <= 4 MB` RAM y liberación inmediata en `EPIPE`/`ECONNRESET`. |
| `COMP2-05` | `comprehension` | `MAJOR` | Faltaba marcador literal de inyección `window.__VID2LOCAL__` y criterio en Orden 3 que verifique `web/index.html` real embebido en `liblanstream.so`. | **`fixed_post_r2_unverified`:** marcador ES5 válido `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;` en `<script>` #2 de 3 bloques y criterio #4 de Orden 3 actualizado. |
| `COMP2-06` | `comprehension` | `MAJOR` | `PARTIAL_WAKE_LOCK` loop `60 s` tras pausa `> 15 min` sin callback JNI bajo Doze. | **`fixed_post_r2_unverified`:** adquisición inmediata en `nativeLoadMedia` y reanudación UI; documentada explícitamente la latencia `<= 60 s` y dependencia de exención One UI sin adjuntar hilos Rust a la JVM. |
| `COMP2-07` | `comprehension` | `MAJOR` | Disyuntiva `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` vs streaming, semáforo `1..=2` y salto a `direct_mkv` sin `Cues`. | **`fixed_post_r2_unverified`:** semáforo fijo de `2` remuxes (cola `10 s` antes de `503`), streaming por chunks (`ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` solo si un GOP requiere bufferizar `>= 15 MB`), y `direct_mkv` permitido sin `Cues` si `canPlay.mkv` es no vacío. |
| `COMP2-08` | `comprehension` | `MAJOR` | Dueño del segundo selector SAF en `android/` indefinido y dependencias faltantes en `mkv-virtual-hls-and-fallbacks`. | **`fixed_post_r2_unverified`:** explicitado que `/spec-propose` de `subtitles-dual-pipeline` ampliará `artifacts_allowed` para `android/**`; `Depende de:` de `mkv-virtual-hls-and-fallbacks` actualizado en `roadmap.md` y `sot.md`. |
| `COMP2-09` | `comprehension` | `MAJOR` | Fuga de `subFd` si `videoFd < 0`, atomicidad de `nativeLoadMedia` al fallar y esquemas JSON incompletos (`EVENT`/`ERROR`, `mode`, `warnings`, `session_state`, `ua` vs `client_ua`). | **`fixed_post_r2_unverified`:** ambos FDs válidos se envuelven antes de cualquier retorno temprano; fallo preserva sesión previa; esquemas JSON, `mode`, `WarningDto`, `SessionDto` y `ua` unificados. |
| `COMP2-10` | `comprehension` | `MAJOR` | Extracción FPS/VFR/bitrate en `mp4_inspector.rs`, MIME `avc1`/`vp09` en `CAPABILITY_PROBE`, allowlist vs denylist y etiqueta `122`/`244`. | **`fixed_post_r2_unverified`:** `mvhd`/`mdhd`/`stts` especificados; MIME `avc1.640029` y `video/mp4; codecs="vp09.00.10.08"` agregados; allowlist estricta; `122`/`244` corregidos a 4:2:2/4:4:4; ausencia de pista de video rechazada. |
| `FID2-01` / `DES2-04` | `decision_fidelity` / `design_critic` | `MAJOR` / `NIT` | Frase residual en `sot.md:366` (*"antes de promover este incremento a `now`"*) contradecía `DEC-03` y `sot.md:368`. | **`fixed_post_r2_unverified`:** alineada a `/spec-propose` sin bloquear promoción a `now`. |
| `FID2-02` | `decision_fidelity` | `NIT` | Tabla 3 Opción 3 mencionaba `ParcelFileDescriptor` en `Intent` de `startService`. | **`fixed_post_r2_unverified`:** corregido a `Bundle` de mensaje `Messenger`. |
| `FID2-03` | `decision_fidelity` | `NIT` | Deriva menor en `decision-log.yaml` congelado (`DEC-06.scope_increments` sin `rust-http-mp4-engine`; `DEC-05` *"networkSecurityConfig cleartext LAN"*). | **Documentado para pausa ociosa:** `decision-log.yaml` se mantuvo sin editar en Fase 3; se consulta al humano si desea sincronizarlo. |
| `FID2-04` | `decision_fidelity` | `NIT` | Etiqueta provisional ausente en menciones puntuales a `GET /api/session`. | **`fixed_post_r2_unverified`:** añadido `"(si aplica Trade-off #1)"`. |
| `DES2-03` | `design_critic` | `NIT` | `If-Range` ignorado en `HEAD` (desvío RFC 9110 §9.3.2 / §13.1.5). | **`fixed_post_r2_unverified`:** misma evaluación fuerte de `If-Range` en `GET` y `HEAD`. |
| `DES2-05` | `design_critic` | `NIT` | `encoding_rs` no soporta UTF-32; timeout de cuerpo `POST /api/telemetry`; `múltiples mdat`; `3` `<script>`. | **`fixed_post_r2_unverified`:** decodificación manual UTF-32 LE/BE, timeout `10 s` lectura de cuerpo, `"múltiples mdat"` unificado y `3` `<script>` explícitos. |
| `CODE2-01`..`CODE2-04` | `codebase_details` | `NIT` | Resumen `roadmap.md:12`, prefijos `android/...`, `.unchained/skills/**` y transparencia de `escalations_unresolved`. | **`fixed_post_r2_unverified`:** los 3 ajustes en `sot.md`/`roadmap.md` aplicados; `escalations_unresolved: 2` reflejado honestamente arriba. |
| `COMP2-11`..`COMP2-12` | `comprehension` | `NIT` | Leyenda de siglas/`DEC-*`, códigos `WARN_*` en catálogo, `Vewd`, nota de rama temporal, `minSdk = 33`, `bindAddr` nullable, `nativeStopServer()`→`Empty`, ventana stall `30 s`, tecla `405` en Active, múltiples subtítulos embebidos / techo `10 MB`. | **`fixed_post_r2_unverified`:** todos incorporados en `sot.md`. |
