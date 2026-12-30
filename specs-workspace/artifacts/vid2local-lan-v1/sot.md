# Source of Truth — Vid2Local (`vid2local-lan-v1`)

> **Estado:** Compuerta Humana CFF aprobada (`human_authorized` por `CodeKova`, Risk Tier `3`). Fase 3 completó `2` rondas Goldfish Tier 3 (tope máximo de Tier 3) y el pase quirúrgico de correcciones deterministas post-Ronda 2; `specs-workspace/artifacts/vid2local-lan-v1/goldfish-review.md` permanece en `Status: open` (`convergence_status: pending_human_at_cap`) esperando confirmación humana de `COMP2-02`, los 3 trade-offs subordinados, el cierre (`human_accepted_at_cap` o Ronda 3 opcional) y el sellado `roadmap-resolve --seal`. El futuro sellado de `resolve-contract.yaml` contempla `open_questions_policy: anchored_only`, `allow_autopilot: true`, `allow_autoroadmap: true`, Risk Tier `3` y `approver: CodeKova` (`DEC-06`), pendiente de aprobación humana explícita.

<!-- sot:section id="shared-architecture" -->
## Arquitectura Compartida {#shared-architecture}

Heredada de `ADR-0001` (`.unchained/memory/adrs/ADR-0001-arquitectura-hibrida-kotlin-y-rust-via-jni-directo-sin-transcodi.md`), `.unchained/project-guidelines.md` y el blueprint técnico de Vid2Local. Los términos del dominio (`Direct Play`, `Virtual Fast-Start MP4`, `Virtual VOD HLS v3`, `Proceso :server`, `Descriptor SAF`, `Overlay DOM ES5`, `Fallback <track> WebVTT`, `CAPABILITY_PROBE`, `Código ERR_*`, `Frontera sin Transcodificación`) siguen el glosario ubicuo de `.unchained/project-profile.yaml` y se describen al introducirlos en cada módulo.

**Leyenda de siglas de gobernanza:** `CFF` = Compuerta Humana de Intención (premortem + fronteras negativas + corte `/clear`); `AP-002` = contrato de fronteras de autoridad (`objective`, `artifacts_allowed`, `artifacts_forbidden`, `release_actions`); `DEC-01..DEC-06` = decisiones registradas en `specs-workspace/artifacts/vid2local-lan-v1/decision-log.yaml` (`DEC-01` arquitectura híbrida, `DEC-02` `Non-goals`/sin transcode, `DEC-03` corte de horizontes, `DEC-04` HTTP/1.1 + `pread64` + ES5, `DEC-05` supervivencia `:server`/One UI, `DEC-06` política `anchored_only` para `OQ-1..OQ-4`, `allow_autopilot`/`allow_autoroadmap`, `approver: CodeKova` y `revisit_trigger` de validación en TV real).

- **Topología de dos procesos:** UI principal en Kotlin + Jetpack Compose (Material 3 `edge-to-edge`) aislada por Binder IPC (`ServiceConnection`, polling `250–500 ms` solo con UI visible) respecto al proceso ligero `android:process=":server"` que aloja `LanStreamService` (`ForegroundService` tipo `connectedDevice`) y `liblanstream.so` sin contextos GPU/UI.
- **Puente JNI directo:** crate `jni` sin UniFFI/JNA (`libjnidispatch.so`), `<10` funciones de control, cero bytes de video cruzando JNI, `std::panic::catch_unwind` obligatorio en cada punto de entrada y sin adjuntar hilos de Rust a la JVM.
- **Frontera física sin transcodificación (allowlist estricta):**
  - **Video permitido:** H.264/AVC 8-bit 4:2:0 (`profile_idc` `66` Baseline / `77` Main / `100` High, `chroma_format_idc = 1`, `bit_depth = 8`) con nivel `<= L4.1` (`level_idc <= 41`) para máxima compatibilidad FHD antigua y `<= L4.2` (`level_idc <= 42`) para generaciones posteriores (emitiendo `WARN_MEDIA_HIGH_PROFILE_OR_FPS` en `L4.2`, `>20 Mbps` o `60p` sin heurística frágil por año del TV); o HEVC/VP9 únicamente cuando `CAPABILITY_PROBE` declare soporte positivo.
  - **Video rechazado:** H.264 Hi10P (`profile_idc = 110`), perfiles 4:2:2 / 4:4:4 (`profile_idc` `122` / `244`, independientemente de profundidad de bits), cualquier otro `profile_idc` fuera de allowlist (p. ej. `88`), nivel `> L4.2` (p. ej. L5.0/L5.1), AV1 legacy, HEVC/VP9 rechazado por `CAPABILITY_PROBE` y archivos sin pista de video.
  - **Audio permitido:** AAC-LC (`AudioObjectType = 2`), MP3 (`MPEG-1/2 Layer III`, `objectTypeIndication` `0x69`/`0x6B`) o AC-3/E-AC-3 validado por `CAPABILITY_PROBE`.
  - **Audio rechazado:** AAC Main (`AudioObjectType = 1`), HE-AAC/SBR/PS (`AudioObjectType` `5`/`29`), Opus, FLAC, PCM, DTS/TrueHD sin pista alternativa compatible, o AC-3/E-AC-3 único rechazado por `CAPABILITY_PROBE`.
  - **Contenedores/subtítulos rechazados:** AVI, WMV, FLV, MP4 fragmentado (`moof`/`mvex`), subtítulos bitmap PGS/VobSub. Todo flujo fuera de frontera aborta de forma determinista con `ERR_*`.
- **Regla determinista para passthrough AC-3/E-AC-3 (ancla de `OQ-2`):** ante pistas AC-3 o E-AC-3 (`[Requiere prueba en TV real]`), priorizar siempre pista secundaria AAC-LC/MP3 si el archivo es multipista. En MP4 multipista cuya pista principal es incompatible pero existe pista secundaria AAC-LC/MP3, se fuerza `virtual_faststart_mp4` (incluso si `moov` precede a `mdat`) para deshabilitar/omitir la pista incompatible en el `moov` reescrito en RAM; `direct_mp4` solo se usa cuando la pista principal ya es compatible. En HLS v3, el muxer selecciona la pista compatible prioritaria (`AAC-LC > MP3 > AC-3/E-AC-3` validado) para el PID `0x0101`. Si AC-3/E-AC-3 es la única pista, `nativeLoadMedia` carga en estado `LoadedProvisional` (`WARN_PENDING_CAPABILITY_PROBE`) y, al recibir `CAPABILITY_PROBE`, evalúa `canPlay.ac3` / `canPlay.eac3` pasando a `Negotiated` con `error: ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED` si el navegador retorna `""`.
- **Fronteras `AP-002` (regentes para los 5 incrementos):**
  - `objective`: Construir Vid2Local (servidor LAN Android 1080p sin transcodificación hacia navegadores legacy de Smart TV).
  - `artifacts_allowed`: `specs-workspace/**`, `.unchained/invariants.yaml` (solo cuando existan `rust/Cargo.toml`/`android/build.gradle.kts`), código Rust/Android/Web y tests/BDD del repositorio. *(Los bloques YAML `intent:` por incremento resumen esta lista por el tope estricto de `140` tokens; rige la lista completa de `shared-architecture`.)*
  - `artifacts_forbidden`: `.agents/rules/**`, `.unchained/memory/adrs/**` (sin ADR superador), APKs firmados de producción o rutas fuera del repositorio.
  - `release_actions`: `human_only`.
  - `revisit_trigger` (`DEC-02`): cambio explícito de producto autorizado por `CodeKova` en un nuevo ciclo `/spec-roadmap`.
- **`Non-goals` aprobados (`because` obligatorio):**
  1. Cero transcodificación de video o audio, `because` degrada batería/térmica del Galaxy A53 y rompe el contrato determinista de abortar con `ERR_*`.
  2. Sin acceso remoto fuera de la LAN ni TLS/HTTPS autofirmado, `because` navegadores Smart TV legacy rechazan certificados locales y suites criptográficas actuales.
  3. Sin catálogo multi-película ni protocolos propietarios (Chromecast, AirPlay, DLNA/UPnP), `because` el alcance es 1 película + 1 subtítulo preseleccionado vía HTTP/1.1 en el navegador del TV.
  4. Sin `MANAGE_EXTERNAL_STORAGE` ni requisitos de Google Play Store, `because` la APK es privada/sideload y lee solo mediante descriptores SAF persistentes (`detachFd()`).
- **Premortem aprobado (*Consider-the-Opposite*):**
  1. *Brecha navegador TV vs reproductor nativo* (pantalla negra con audio, `#sub-overlay` oculto en fullscreen, rechazo `.m3u8`/MKV) → mitigado por `CAPABILITY_PROBE`, watchdog 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`), subtítulos duales y panel `ERR_*` en el TV.
  2. *Ahorro energético agresivo en Samsung One UI (Android 13–16)* → mitigado por `:server`, `connectedDevice`, `PARTIAL_WAKE_LOCK`, `WIFI_MODE_FULL_LOW_LATENCY`, auditoría `isIgnoringBatteryOptimizations` (`ERR_AND_BATTERY_RESTRICTED`) y `Service.onTimeout` (`ERR_AND_FGS_TIMEOUT`).
  3. *Biblioteca real y Wi-Fi 2.4 GHz* → mitigado por rechazo determinista `ERR_MEDIA_*` y detección `ERR_NET_THROUGHPUT_STALL`.

### Topología de Repositorio (Greenfield) y Gobernanza Real

- **Artefactos existentes en el árbol:** `AGENTS.md`, `.gitignore`, `.gitattributes`, `LICENSE`, `README.md`, `.agents/rules/**`, `.agents/skills/**`, `.agents/skills-lock.json`, `.unchained/project-profile.yaml`, `.unchained/project-guidelines.md`, `.unchained/invariants.yaml` (`invariants: []`), `.unchained/hooks.yaml`, `.unchained/skills-registry.yaml`, `.unchained/skills/**`, `.unchained/memory/adrs/ADR-0001-arquitectura-hibrida-kotlin-y-rust-via-jni-directo-sin-transcodi.md`, `specs-workspace/roadmap.md`, `specs-workspace/specs/.gitkeep` y `specs-workspace/artifacts/vid2local-lan-v1/**`.
- **Directorios objetivo `[por crear en /spec-apply]`:** todo archivo bajo `rust/` (`rust/Cargo.toml`, `rust/build.rs`, `rust/src/**`, `rust/tests/bdd.rs`, `rust/tests/bdd/**`), `web/` (`web/index.html`) y `android/` (`android/settings.gradle.kts`, `android/build.gradle.kts`, `android/app/**`, incluyendo `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` y paquete Kotlin nominal `com.codekova.vid2local`). Ninguno existe todavía en el repositorio; cualquier mención posterior en este documento a archivos bajo `rust/`, `web/` o `android/` refiere a artefactos `[por crear en /spec-apply]`.
- **Compuerta de invariantes y brechas de enforcement verificadas:**
  - `.unchained/invariants.yaml` mantiene `invariants: []` hasta que aterricen `rust/Cargo.toml` y `android/build.gradle.kts`, momento en que se registrarán exclusivamente comandos de build/test verificados.
  - `.agents/rules/**` se protege por política editorial (`AP-002`), aunque `CLASS_0_INVIOLABLE_PATHS` y `locked_paths_during_apply` en `.unchained/invariants.yaml` actualmente no la listan (pendiente de decisión humana si se agrega en un cambio de gobernanza).
  - `.unchained/hooks.yaml` mantiene `targets: []` porque `@codekova/unchained@2.2.0` (`HookTargetSchema`) solo soporta `claude`, `cursor`, `codex` y `copilot`, no `antigravity`; por lo tanto, `guard-hook --mode apply-lock` no se engancha automáticamente en este entorno y se compensa con verificación determinista en `/spec-verify`.
  - Las reglas `.agents/rules/*` usan comodines (`ERR_MEDIA_*`, `ERR_SUB_*`, etc.); este `sot.md` constituye el catálogo normativo exhaustivo de códigos `ERR_*` / `WARN_*` sin editar `.agents/rules/**`.

### Presupuesto de Memoria Acotado (`:server`)

- **Pool de lectura `pread64` (`OUT-1` / `falsified_by` de `rust-http-mp4-engine`):** `12` slots reutilizables de `256 KB` (`262_144` bytes) = `3 MB` asignados (techo estricto `<= 4 MB` RAM exclusivamente para buffers de lectura/streaming cero-copia). Cada stream `GET` retiene a lo sumo `1` slot durante `read_at` + `write_all` (acotado por timeout duro de escritura `15 s`), liberándolo de inmediato al completar el envío o ante `EPIPE`/`ECONNRESET`.
- **Transformaciones transitorias de carga (liberadas al finalizar serialización):** átomo `moov` ≤ `32 MB` de entrada/expansión (tanto en `direct_mp4` como en `virtual_faststart_mp4`; AST descartado apenas se serializa `VirtualFileLayout`) y subtítulo (externo o embebido `tx3g`/`S_TEXT/*`) ≤ `10 MB` (`Next Increment`).
- **Remuxing HLS v3 (`Next Increment`):** semáforo dedicado de `2` remuxes TS simultáneos (peticiones `3..=8` aceptadas por el semáforo HTTP encolan con timeout `10 s` antes de responder `503` / `ERR_HTTP_MAX_CONNS`); si un único GOP requiere bufferizar `>= 15 MB` en RAM, falla con `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE`.
- **Objetivo operativo RSS en Galaxy A53:** mantener `:server` en reposo/`direct_mp4` muy por debajo de `64 MB` y picos transitorios de carga MP4 acotados (`< 160 MB` bajo `moov` máximo de `32 MB`) para evitar terminación por LMK en One UI.

### Catálogo Normativo de Códigos Diagnósticos (`ERR_*`, `WARN_*` y Eventos)

| Código | Capa | Severidad | HTTP (si aplica) | Disparador determinista y acción |
| :--- | :--- | :--- | :--- | :--- |
| `ERR_SAF_FD_NOT_REGULAR` | Rust / SAF | `ERROR` | — | `videoFd < 0`, `subFd == videoFd`, fallo de `fstat64`, modo distinto de `S_IFREG` o `st_size <= 0`; cierra descriptores válidos sin UB y aborta carga conservando sesión previa si existía. |
| `ERR_SAF_OPEN_FAILED` | Android / SAF | `ERROR` | — | `ContentResolver.openFileDescriptor(uri, "r")` retorna `null` o lanza excepción; cierra PFDs previos y notifica a la UI. |
| `ERR_SAF_PERMISSION_REVOKED` | Android / SAF | `ERROR` | — | `SecurityException` al leer una URI previamente persistida; solicita re-selección al usuario. |
| `ERR_HTTP_PORT_EXHAUSTED` | Rust / HTTP | `ERROR` | — | Falla bind en `8080` y todos los reintentos `8081..=8090`; aborta arranque y muestra detalle en UI Android. |
| `ERR_HTTP_MAX_CONNS` | Rust / HTTP | `WARN` | `503` + `Retry-After: 1` | Semáforo de `8` conexiones de streaming en `/media/<sid>/*` agotado (o cola de remux HLS `> 10 s`); rechaza socket excedente sin bloquear `/`, `/api/session` (si aplica Trade-off #1), `POST /api/telemetry` ni `HEAD`. |
| `ERR_MEDIA_CONTAINER_UNSUPPORTED` | Rust / Media | `ERROR` | — | Contenedor no soportado (AVI, WMV, FLV, MP4 fragmentado `moof`/`mvex`, múltiples `mdat`, ausencia de pista de video o cajas de offset absoluto `saio`/`iloc` no reescritas); aborta sin transcodificar. |
| `ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED` | Rust / Media | `ERROR` | `415` (si falla en `Negotiated`) | H.264 Hi10P (`110`), perfiles 4:2:2/4:4:4 (`122`/`244`), `profile_idc` fuera de allowlist (`66`/`77`/`100`), nivel `> L4.2`, AV1 legacy, o HEVC/VP9 rechazado por `CAPABILITY_PROBE`; aborta sin recodificar. |
| `ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED` | Rust / Media | `ERROR` | `415` (si falla en `Negotiated`) | Audio fuera de allowlist (AAC Main `AOT=1`, HE-AAC `5`/`29`, Opus, FLAC, PCM, DTS/TrueHD sin pista alternativa compatible, o AC-3/E-AC-3 único rechazado por `CAPABILITY_PROBE`). |
| `ERR_MEDIA_MP4_PARSE_FAILED` | Rust / Media | `ERROR` | — | Átomos MP4 truncados, tamaños inválidos, tablas `stbl`/`stco`/`co64` inconsistentes o no convergencia de punto fijo (`> T + 1` iteraciones); aborta carga sin panic. |
| `ERR_MEDIA_MP4_MOOV_TOO_LARGE` | Rust / MP4 | `ERROR` | — | Átomo `moov` (en `direct_mp4`, lectura inicial o tras expansión `stco` → `co64`) supera `32 MB` en RAM; aborta carga protegiendo memoria en `:server`. |
| `ERR_MEDIA_MKV_NO_CUES` | Rust / MKV | `ERROR` | — | MKV carece de índice `Cues` requerido para Virtual VOD HLS v3 `[Next Increment]`; omite HLS v3 (todavía puede intentar `direct_mkv` si `canPlay.mkv` es no vacío o fallback elegido tras `OQ-1`). |
| `ERR_MEDIA_MKV_PARSE_FAILED` | Rust / MKV | `ERROR` | — | Error estructural EBML (`SegmentInfo`/`Tracks`/`CodecPrivate`) en `matroska-demuxer` `[Next Increment]`; aborta carga. |
| `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` | Rust / MKV | `ERROR` | — | Un GOP alineado a IDR exige bufferizar `>= 15 MB` en RAM para emitir `seg_<n>.ts` `[Next Increment]`; aborta ruta HLS v3 sin transcodificar. |
| `ERR_CACHE_NO_SPACE` | Rust / Android | `ERROR` | — | Espacio libre en caché UFS 2.2 menor que `max(1.1 × size, size + 2 GB)` para remux temporal MP4 `[Next Increment]`; aborta fallback sin dejar archivos parciales. |
| `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED` | Rust / Subtítulos | `ERROR` | — | Subtítulo bitmap PGS (`S_HDMV/PGS`) o VobSub (`S_VOBSUB`) detectado por bytes mágicos/codec ID `[Next Increment]`; deshabilita esa pista sin OCR (mantiene el video reproducible). |
| `ERR_SUB_TOO_LARGE` | Rust / Subtítulos | `ERROR` | — | Subtítulo (externo o embebido `tx3g`/`S_TEXT/*`) supera `10 MB` `[Next Increment]`; descarta subtítulo y mantiene video reproducible con aviso en UI. |
| `ERR_SUB_ENCODING_FALLBACK` | Rust / Subtítulos | `WARN` | — | `chardetng`/`encoding_rs` aplicó decodificación de respaldo o reemplazos U+FFFD `[Next Increment]`; continúa y avisa. |
| `ERR_SUB_PARSE_EMPTY` | Rust / Subtítulos | `ERROR` | — | Subtítulo parseado produce `0` cues válidos `[Next Increment]`; deshabilita subtítulos e informa en UI. |
| `ERR_SUB_TRACK_IGNORED_BY_TV` | Web TV / Subtítulos | `WARN` | — | Ausencia de `textTracks[0]`, fallo al asignar `mode = 'showing'` o reversión manual con tecla Amarilla (`405`) `[Next Increment]`; revierte a `#sub-overlay`. |
| `ERR_TV_JS_RUNTIME` | Web TV | `ERROR` | — | Disparo de `window.onerror` en el cliente ES5; envía traza mínima vía XHR (con guarda anti-bucle) a `POST /api/telemetry` y abre panel diagnóstico. |
| `ERR_TV_MEDIA_ERROR` | Web TV | `ERROR` | — | Disparo de `video.onerror` (`MediaError.code` 1–4) o rechazo no-`AbortError` de `video.play()`; envía `networkState`, `readyState`, `currentTime` y `err.message || ""`. |
| `ERR_TV_BLACK_SCREEN_NO_VIDEO` | Web TV | `ERROR` | — | Watchdog de `3 s` tras `playing`: `!video.paused && video.currentTime > t0 && video.videoWidth === 0`; muestra panel `ERR_*`. |
| `ERR_AND_BATTERY_RESTRICTED` | Android | `WARN` | — | `PowerManager.isIgnoringBatteryOptimizations(packageName)` retorna `false`; muestra guía hacia "Sin restricciones" en One UI. |
| `ERR_AND_FGS_TIMEOUT` | Android | `ERROR` | — | Invocación de `Service.onTimeout(int, int)` (API 35+); registra evento, detiene motor nativo con deadline `<= 2 s`, libera locks y llama `stopSelf()`. |
| `ERR_AND_NOTIFICATION_DENIED` | Android | `WARN` | — | Permiso `POST_NOTIFICATIONS` denegado en tiempo de ejecución; advierte que la notificación persistente no será visible. |
| `ERR_NET_WIFI_DROPPED` | Android / Red | `ERROR` | — | `NetworkCallback.onLost` coincidiendo con el `Network` activo `TRANSPORT_WIFI`; limpia URL IPv4 activa y notifica caída LAN en UI. |
| `ERR_NET_THROUGHPUT_STALL` | Web TV / Red | `WARN` | — | `>= 3` eventos `waiting`/`stalled` en ventana deslizante de `30 s` (reiniciada tras reproducción estable) o `>= 2500 ms` de espera continua, con debounce de `1000 ms`; alerta cuello de botella Wi-Fi 2.4 GHz o ahorro DTIM. |
| `WARN_PENDING_CAPABILITY_PROBE` | Rust / Media | `WARN` | — | Sesión en `LoadedProvisional` con AC-3/E-AC-3 único o HEVC/VP9 pendiente del primer `CAPABILITY_PROBE` del TV. |
| `WARN_MEDIA_HIGH_PROFILE_OR_FPS` | Rust / Media | `WARN` | — | Video H.264 `L4.2`, bitrate medio `> 20 Mbps` o `60p` (riesgo de tirones en TVs FHD antiguos). |
| `WARN_SAF_NON_PERSISTABLE` | Android / SAF | `WARN` | — | Proveedor SAF no admitió `takePersistableUriPermission`; degrada a permiso temporal de sesión. |
| `WARN_SUB_IGNORED_IN_ACTIVE` | Rust / JNI | `WARN` | — | Se recibió `subFd >= 0` durante `Active Increment`; se envolvió en `OwnedFd` y cerró sin activar `Next Increment`. |
| `WARN_SUB_MICRODVD_FPS_FALLBACK` | Rust / Subtítulos | `WARN` | — | MicroDVD sin cabecera `{1}{1}<fps>` ni FPS nominal CBR disponible en video `[Next Increment]`; aplica `23.976` por defecto. |
| `CLIENT_SEEK_ABORT` | Rust / HTTP | `DEBUG` | — | No es error: `EPIPE`/`ECONNRESET` al escribir cuerpo HTTP durante seek/cierre del TV; libera slot de buffer de `256 KB` de inmediato. |

### Máquina de Estados de Sesión, Esquemas JSON y Negociación con `CAPABILITY_PROBE`

- **Enum canónico `mode`:** `"direct_mp4" | "virtual_faststart_mp4" | "virtual_hls_v3" | "direct_mkv" | "cache_mp4" | "fmp4_progressive"` (o `null` en `Empty`).
- **Esquema `WarningDto`:** `{code: string, detail: string}`.
- **Esquema `ErrorDto`:** `{code: string, detail: string}` (o `null`).
- **Esquema `SessionDto` (compartido por `window.__VID2LOCAL__`, `GET /api/session` y respuesta de `CAPABILITY_PROBE`):** `{state: "Empty"|"LoadedProvisional"|"Negotiated", active: bool, session_id: string|null, mode: string|null, video_url: string|null, subs_json_url: string|null, subs_vtt_url: string|null, codec_summary: string|null, warnings: WarningDto[], error: ErrorDto|null}`. *(En `Active Increment` o sin subtítulo, `subs_json_url` y `subs_vtt_url` son `null`.)*

1. **`Empty`** (arranque inicial, tras `nativeUnloadMedia()` o `nativeStopServer()`):
   - `GET /` responde `200 OK` mostrando `"Sin película cargada en el teléfono — pulsá OK para reintentar"`. Pulsar `OK (13)` consulta `GET /api/session` (Opción 2/3) o recarga `/` (Opción 1) y reenvía `CAPABILITY_PROBE`.
   - `GET /api/session` (si aplica Trade-off #1) responde `200 OK` con `SessionDto` (`state: "Empty"`, `active: false`).
   - `/media/*` responde `410 Gone`.
   - Un `CAPABILITY_PROBE` recibido con `session_id: null` se conserva como `last_known_probe` con TTL `10 min` (reutilizable como pista informativa, pero una sesión nueva se evalúa nuevamente con el probe real de esa sesión).
2. **`LoadedProvisional`** (inmediatamente tras `nativeLoadMedia` válido):
   - `nativeLoadMedia` ejecuta exclusivamente validaciones estáticas del archivo (FD regular, contenedor, allowlist H.264 8-bit 4:2:0 `<= L4.2`, presencia de video, audio allowlist, `moov <= 32 MB`, FPS/VFR/bitrate).
   - Si el archivo requiere validación del TV (AC-3/E-AC-3 único, HEVC/VP9 o cascada MKV/HLS v3 en `Next Increment`), queda en `LoadedProvisional` agregando `WARN_PENDING_CAPABILITY_PROBE` a `warnings`.
   - `session_id` (`<sid>`) se genera con entropía CSPRNG (`>= 64` bits hex) evitando colisiones entre reinicios de `:server`.
3. **`Negotiated`** (al recibir `POST /api/telemetry` con `type: "CAPABILITY_PROBE"` coincidiendo con el `session_id` activo):
   - **Supuesto explícito de visor único LAN:** el primer `ua` que envía `CAPABILITY_PROBE` para `<sid>` fija el veredicto de `Negotiated`; un segundo navegador distinto en la LAN (p. ej. PC de prueba o teléfono) **no** sobrescribe `error` ni el `ua` de la sesión activa. Probes con `session_id` obsoleto responden `204 No Content` sin mutar estado.
   - **Respuesta directa del probe:** `POST /api/telemetry` responde **`200 OK` (`application/json; charset=utf-8`) con `{ok: true, session: <SessionDto>}`** para `type: "CAPABILITY_PROBE"`, entregando inmediatamente al TV cualquier `error` de `Negotiated` sin depender de abrir Info ni recargar la página (funciona bajo las 3 opciones del Trade-off #1).
   - Si AC-3/E-AC-3 único o HEVC/VP9 reciben `""` en `canPlayType`, marca `error: {code: "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED" | "ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED", detail}` y **toda petición posterior a `/media/<sid>/*` responde `415 Unsupported Media Type`** (`Cache-Control: no-store`, cuerpo JSON `{code, detail}`), evitando audio mudo o pantalla negra.
   - **Regla de valores `canPlayType`:** `"probably"` y `"maybe"` se tratan como declarados soportados (registrando `confidence: "probably" | "maybe"`); `""` se trata como no soportado.
4. **Esquemas `POST /api/telemetry` (`<= 16 KB` en bytes reales del stream incluso con `Transfer-Encoding: chunked`, timeout de lectura de cuerpo `10 s`):**
   - `CAPABILITY_PROBE`: `{type: "CAPABILITY_PROBE", session_id: string|null, ua: string, viewport: {w: int, h: int}, canPlay: {h264_bp: string, h264_hp: string, aac: string, mp3: string, ac3: string, eac3: string, hevc: string, vp9_mp4: string, mkv: string, hls_native: string}, apis: {fullscreen: bool, textTracks: bool, xhrTimeout: bool}}` usando cadenas MIME/códec alineadas a los contenedores servidos (`video/mp4; codecs="avc1.42E01E"`, `video/mp4; codecs="avc1.640029"`, `audio/mp4; codecs="mp4a.40.2"`, `audio/mpeg`, `audio/ac-3`, `audio/ec-3`, `video/mp4; codecs="hvc1.1.6.L93.B0"`, `video/mp4; codecs="vp09.00.10.08"`, `video/x-matroska`, `application/vnd.apple.mpegurl`).
   - Evento no-probe (responde `204 No Content`): `{type: "EVENT"|"ERROR", session_id: string|null, code: string, detail?: string, media?: {error_code?: int, network_state?: int, ready_state?: int, current_time?: number, message?: string}}`.
5. **`revisit_trigger` (`DEC-04`):** cabeceras HTTP, `xhr.timeout = 5000`, watchdog `3000 ms` y semáforo de `8` conexiones se ajustan si la telemetría real del Smart TV demuestra incompatibilidad.

### Mapa Canónico de Rutas HTTP/1.1 (Mismo Origen, Sin CORS, Sin TLS)

- **Alcance de red:** `http://<IP>:<PUERTO>` (`0.0.0.0:8080`, reintento `8081..=8090`). Sin TLS/HTTPS, sin CORS ni atributo `crossorigin`, y sin compresión `gzip`/`deflate` en `/media/*`. El semáforo de `8` conexiones concurrentes protege exclusivamente respuestas `GET` de streaming multimedia (`/media/<sid>/video.mp4`, `/media/<sid>/seg_*.ts`, `/media/<sid>/video.mkv`, `/media/<sid>/stream.mp4`) y nunca bloquea `GET /`, `GET /api/session` (si aplica Trade-off #1), `POST /api/telemetry`, `HEAD` ni metadatos pequeños (`subs.json`, `subs.vtt`, `master.m3u8`).

| Método y Ruta | Horizonte | `Content-Type` | Notas de contrato |
| :--- | :--- | :--- | :--- |
| `GET /` | `Active` | `text/html; charset=utf-8` | `Cache-Control: no-store, no-cache, must-revalidate`, `Pragma: no-cache`. Reemplaza marcador literal `/*__VID2LOCAL_SESSION_JSON__*/null` por JSON escapado según Trade-off #1 (provisional Opción 3). |
| `GET /api/session` | `Active` *(si aplica Trade-off #1)* | `application/json; charset=utf-8` | `Cache-Control: no-store`. Retorna `SessionDto`. |
| `GET \| HEAD /media/<sid>/video.mp4` | `Active` | `video/mp4` | `Accept-Ranges: bytes`, `ETag` fuerte `"<sid>-<virtual_len>-<mode>"`, `200`/`206`/`416`/`If-Range` según RFC 9110. `<sid>` distinto → `410 Gone`. `Negotiated.error != null` → `415 Unsupported Media Type`. |
| `POST /api/telemetry` | `Active` | Entrada `application/json` | Límite duro `<= 16 KB` en bytes reales del stream (`413` si excede, `400` si JSON inválido, timeout lectura cuerpo `10 s`); `CAPABILITY_PROBE` → `200 OK` (`{ok: true, session: SessionDto}`); otros eventos → `204 No Content`. |
| `GET /media/<sid>/subs.json` | `Next` | `application/json; charset=utf-8` | `{cues: [[start_ms, end_ms, text], ...]}` UTF-8 sin BOM para `#sub-overlay`. |
| `GET /media/<sid>/subs.vtt` | `Next` | `text/vtt; charset=utf-8` | Prefijo `WEBVTT\n\n` para `<track kind="subtitles">`; admite `?offset_ms=<int>` opcional. |
| `GET \| HEAD /media/<sid>/master.m3u8` | `Next` | `application/vnd.apple.mpegurl` | Media playlist Virtual VOD HLS v3 directa en RAM (ruta conservada por compatibilidad de contrato; no es master multivariante). |
| `GET \| HEAD /media/<sid>/seg_<n>.ts` | `Next` | `video/mp2t` | Segmento MPEG-TS de `188` bytes alineado a IDR. |
| `GET \| HEAD /media/<sid>/video.mkv` | `Next` | `video/x-matroska` | Direct Play MKV solo si `CAPABILITY_PROBE` declara `canPlay.mkv` no vacío. |
| `GET \| HEAD /media/<sid>/stream.mp4?t=<sec>` | `Next` | `video/mp4` | Fallback fMP4 progresivo con `Accept-Ranges: none` (pendiente de decisión `COMP2-02` / `OQ-1`). |

### Superficie JNI Directa (`liblanstream.so` — 7 funciones `< 10`)

Todas las funciones se exponen mediante el crate `jni` directo (sin UniFFI ni JNA/`libjnidispatch.so`), envueltas en `std::panic::catch_unwind`, sin transferir bytes de video por JNI y sin adjuntar hilos Rust a la JVM:

1. `nativeInit(logLevel: Int, cacheDir: String?): Int` — Inicializa `android_logger::init_once` bajo `#[cfg(target_os = "android")]` (`logLevel`: `0`=Error, `1`=Warn, `2`=Info, `3`=Debug), guarda `cacheDir` opcional (limpieza de temporales huérfanos y futuro remux UFS 2.2 `[Next Increment]`) y crea el runtime Tokio en `OnceLock`. Retorna `0` en éxito o código negativo ante fallo.
2. `nativeStartServer(bindAddr: String?, portStart: Int, portEnd: Int): String` — Crea un `CancellationToken` fresco por arranque y enlaza `bindAddr` (`0.0.0.0` por defecto si es `null` o vacío) intentando `portStart..=portEnd` (`8080..=8090`). Retorna JSON `{ok, bound_port, error_code?, message?}` (`ERR_HTTP_PORT_EXHAUSTED` si falla el rango).
3. `nativeLoadMedia(videoFd: Int, fileName: String, subFd: Int, subFileName: String?): String` — **Regla anti-fuga, anti-UB y atomicidad:** como primerísima operación (antes de leer UTF-8, parsear o retornar error), envuelve en `OwnedFd` a `videoFd` si `videoFd >= 0`, y a `subFd` si `subFd >= 0 && subFd != videoFd` (de modo que si `videoFd < 0 && subFd >= 0`, `subFd` igualmente se cierra sin fuga; si `subFd == videoFd`, solo se envuelve una vez y se retorna `ERR_SAF_FD_NOT_REGULAR`). Si `nativeLoadMedia` falla habiendo una sesión previa activa, **la sesión previa se conserva intacta** (swap atómico solo en éxito; si tiene éxito, el `<sid>` anterior pasa a `410 Gone`). En `Active Increment`, `subFd` es `-1` (`subFileName = null`); si llega `>= 0`, se cierra por `Drop` registrando `WARN_SUB_IGNORED_IN_ACTIVE`. Retorna JSON `{ok, session_id, mode, codec_summary, warnings, error_code?, message?}`.
4. `nativeUnloadMedia(): Int` — Reemplaza atómicamente la sesión activa por `None` (estado `Empty`, invalida `CAPABILITY_PROBE` activo), responde `410 Gone` al `<sid>` previo y libera `Arc<File>` al caer lecturas en vuelo. Retorna `0` (idempotente).
5. `nativeStopServer(): Int` — Dispara el `CancellationToken` vigente, invoca `nativeUnloadMedia()` internamente (dejando estado `Empty` para cualquier reinicio), cierra el listener HTTP y drena sockets activos con **deadline duro `<= 2 s`** (abortando conexiones rezagadas para no agotar `Service.onTimeout`). Retorna `0` en cierre limpio o `1` si hubo aborto por deadline.
6. `nativePollTelemetrySnapshot(sinceSeq: Long): String` — Lectura no bloqueante del ring buffer de `500` eventos retornando JSON `{oldest_seq, dropped_count, active_media_conns, last_http_activity_epoch_ms, session_state: SessionDto, latest_probe: {session_id, ua, received_epoch_ms, viewport, canPlay, apis}|null, events: [...]}` (eventos con `seq > sinceSeq`).
7. `nativeRecordAndroidEvent(code: String, level: String, detail: String): Int` — Registra eventos de capa Android/red (`ERR_AND_*`, `ERR_NET_WIFI_DROPPED`, `ERR_SAF_*`, `WARN_SAF_*`) en la misma línea de tiempo de `500` eventos. Retorna `0` si se registró o `-1` si los argumentos son inválidos.

### Trade-offs Técnicos Subordinados Abiertos (No Rankeados)

> *Nota de gobernanza:* las tres decisiones de implementación abajo permanecen abiertas y **sin registrar en `decision-log.yaml`** hasta confirmación humana explícita en la pausa ociosa previa a `roadmap-resolve --seal`. Los incrementos modelan provisionalmente **Opción 3 / Opción 1 / Opción 1** únicamente como referencia coherente de lectura.

1. **Bootstrap de configuración de sesión en `/` (`rust-http-mp4-engine` + `legacy-tv-web-client`)**

| Opción | Qué optimiza | Qué sacrifica | Reversibilidad |
| :--- | :--- | :--- | :--- |
| Opción 1: Inyección server-side `window.__VID2LOCAL__` en `GET /` (marcador `/*__VID2LOCAL_SESSION_JSON__*/null` escapado) | Cero round-trips XHR al abrir el TV y disponibilidad inmediata de `session_id` en `window.onload`. | Requiere plantilla en `GET /` y serialización segura contra ruptura HTML5/ES5; actualizar estado tras `Empty` exige recargar `/`. | Alta: una sola función de serialización en Rust y un lector en `web/index.html`. |
| Opción 2: HTML estático en `GET /` + XHR `GET /api/session` en `window.onload` | Mantiene el HTML completamente estático y desacoplado de estado dinámico embebido en `<script>`. | Suma un round-trip XHR antes de iniciar reproducción y exige manejo de fallo/timeout del bootstrap en Chromium legacy. | Alta: un solo endpoint JSON y un lector en `web/index.html`. |
| Opción 3: Híbrido (inyección inicial en `GET /` + endpoint `GET /api/session` para refresco sin F5) | Inicio inmediato sin XHR bloqueante y lectura posterior de cambios de sesión desde Info o `OK` en `Empty` sin recargar el DOM. | Mantiene dos puntos de salida que exponen `SessionDto` (requiere paridad y un consumidor explícito en el cliente TV para el refresco). | Alta: ambos puntos comparten la misma función serializadora en Rust y se puede retirar cualquiera de los dos. |

   *Línea base provisional modelada en este documento:* **Opción 3**, sujeta a confirmación humana en pausa ociosa.

2. **Empaquetado de `web/index.html` (`legacy-tv-web-client` + `rust-http-mp4-engine`)**

| Opción | Qué optimiza | Qué sacrifica | Reversibilidad |
| :--- | :--- | :--- | :--- |
| Opción 1: Embebido en compilación dentro de `liblanstream.so` vía `rust/build.rs` (con HTML mínimo de respaldo si `../web/index.html` aún no existe) | Cero I/O en ejecución, compilación autónoma de Orden 1 y tests Rust/`cucumber-rs` autocontenidos sin JNI extra. | Cada cambio en `web/index.html` requiere recompilar `liblanstream.so` (`cargo-ndk`) y suma el tamaño del HTML al binario nativo. | Media-Alta: cambiar el proveedor detrás de `GET /` requiere ajustar el enlace JNI/Gradle si se pasa a Opción 2. |
| Opción 2: Asset en `android/app/src/main/assets/index.html` inyectado vía JNI | Permite iterar el HTML/ES5 recompilando solo la capa Android sin recompilar Rust y desacopla ambos builds. | Agrega lectura de `AssetManager` y una firma/parámetro JNI adicional; los tests puros de Rust deben cargar un archivo externo o fixture. | Media-Alta: encapsulado en el proveedor de HTML del servidor y en `android/app/src/main/java/com/codekova/vid2local/LanStreamBridge.kt`. |
| Opción 3: Lectura en tiempo de ejecución desde filesystem local | Permite editar y probar el HTML en caliente sin recompilar ni APK ni `.so`. | Agrega lógica de extracción inicial, permisos de lectura en `:server` y riesgo de versión desincronizada o archivo ausente si falla la copia. | Media: exige retirar posteriormente la lógica de extracción y manejo de rutas. |

   *Línea base provisional modelada en este documento:* **Opción 1**, sujeta a confirmación humana en pausa ociosa.

3. **Transporte Binder IPC entre proceso UI y proceso `:server` (`android-server-survival-saf`)**

| Opción | Qué optimiza | Qué sacrifica | Reversibilidad |
| :--- | :--- | :--- | :--- |
| Opción 1: AIDL tipado (`android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`) sobre `ServiceConnection` transfiriendo `ParcelFileDescriptor` | Contrato tipado en compilación, transferencia nativa de `ParcelFileDescriptor` entre procesos y llamadas acotadas sin claves string manuales. | Requiere mantener el archivo `.aidl` (`buildFeatures.aidl = true`) y compatibilidad de firma en cambios futuros. | Media: aislado detrás de un adaptador IPC Kotlin entre `MainActivity` y `LanStreamService`. |
| Opción 2: `Messenger` + `Bundle` con `replyTo` sobre `ServiceConnection` | Evita archivos `.aidl` usando exclusivamente APIs estándar del SDK Android en cola secuencial. | Pierde verificación estática de tipos (constantes `what` y claves string) y exige correlación manual solicitud-respuesta para errores y respuestas de estado. | Media-Alta: encapsulado en el mismo adaptador IPC Kotlin. |
| Opción 3: `ServiceConnection` híbrido (comandos de control por `Messenger` + `ParcelFileDescriptor` en `Bundle` de mensaje `Messenger`) | Separa el envío puntual de archivos SAF de los comandos ligeros de estado sin usar `.aidl`. | Duplica convenciones de empaquetado/claves string y exige disciplina de cierre del `ParcelFileDescriptor` ante envíos fallidos o repetidos. | Media: requiere unificar transporte y manejo de ciclo de vida si se migra a Opción 1 o 2. |

   *Línea base provisional modelada en este documento:* **Opción 1**, sujeta a confirmación humana en pausa ociosa.
<!-- /sot:section -->

<!-- sot:increment id="rust-http-mp4-engine" -->
### `rust-http-mp4-engine`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "A53 -> TV legacy"
  outcomes:
    - {id: OUT-1, observable: "206/416/HEAD pread64 256KB y co64"}
    - {id: OUT-2, observable: "ERR_MEDIA_* y 503 >8 sockets"}
  non_goals:
    - {rule: "Sin transcodificar", because: "Bateria y ERR_*"}
  falsified_by: ["co64 >4GB o RAM >4MB"]
  authority_boundaries:
    objective: "Motor Rust HTTP/MP4"
    artifacts_allowed: ["specs-workspace/**","rust/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Active Increment` (Orden 1 | Depende de: ninguna).
- **Alcance CFF aprobado:** biblioteca nativa `liblanstream.so`; encapsulación de `raw_fd` SAF en `OwnedFd::from_raw_fd` → `Arc<File>` validado con `fstat64` (`S_IFREG`, longitud `u64`, `ERR_SAF_FD_NOT_REGULAR`); lectura stateless `pread64` (`FileExt::read_at`) en `spawn_blocking` con pool reutilizable de 256 KB (`<=4 MB` RAM para buffers de lectura/streaming); servidor Hyper `http1_only(true)` + Axum conforme a RFC 9110 (`HEAD`, `206` simple y `multipart/byteranges`, `416` con `bytes */<total>`, `ETag`/`If-Range`, sin compresión en `/media/*`, `Cache-Control: no-store` en `/`, rutas versionadas `/media/<sid>/*`); clasificación `EPIPE`/`ECONNRESET` como `DEBUG: CLIENT_SEEK_ABORT`; semáforo de 8 conexiones multimedia concurrentes (`503` + `Retry-After: 1` → `ERR_HTTP_MAX_CONNS`); inspector de códecs y frontera sin transcodificación (`ERR_MEDIA_*`); Direct Play MP4 Fast-Start y Virtual Fast-Start MP4 (`shiguredo_mp4`, reescritura en RAM con promoción automática `stco` → `co64` >4 GB); ring buffer de 500 eventos; puente JNI directo (`<10` funciones, `catch_unwind`, `android_logger::init_once` bajo `cfg(target_os = "android")`); harness BDD `cucumber-rs` (`**/tests/bdd.rs`) enlazado a `specs-workspace/specs/`.
- **Fronteras `AP-002` completas:** ver `shared-architecture` (incluye `.unchained/invariants.yaml` en `artifacts_allowed` al aterrizar `rust/Cargo.toml`; prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repo). *(Nota sobre `intent.falsified_by`: `RAM >4MB` refiere exclusivamente al pool de buffers `pread64`/streaming; el presupuesto global de `:server` —incluyendo `moov <= 32 MB`— se detalla en `shared-architecture`.)*
- **Diseño técnico subordinado (Fase 3):**
  - **Módulos objetivo `[por crear en /spec-apply]`:** `rust/Cargo.toml`, `rust/build.rs`, `rust/src/lib.rs`, `rust/src/jni_bridge.rs`, `rust/src/saf_io.rs`, `rust/src/http_server.rs`, `rust/src/mp4_inspector.rs`, `rust/src/virtual_faststart.rs`, `rust/src/telemetry_ring.rs`, `rust/tests/bdd.rs` y `rust/tests/bdd/**/*.rs` (`cucumber-rs` leyendo directamente desde `specs-workspace/specs/`).
  - **Desacoplamiento Orden 1 ↔ Orden 2 (`rust/build.rs`):** `rust/build.rs` comprueba si existe `../web/index.html` (`cargo:rerun-if-changed=../web/index.html`). Mientras `web/index.html` no exista en Orden 1, embebe un HTML5/ES5 mínimo de respaldo definido dentro de `rust/` (con el mismo marcador literal `/*__VID2LOCAL_SESSION_JSON__*/null`) para que `rust-http-mp4-engine` compile y supere `cucumber-rs` de forma autónoma sin violar `artifacts_allowed`; al aterrizar `web/index.html` en Orden 2 y recompilar `liblanstream.so`, lo incorpora automáticamente (sujeto a confirmación de Trade-off #2).
  - **Propiedad SAF y pool cero-copia `pread64` (`rust/src/saf_io.rs`):** `nativeLoadMedia` envuelve `videoFd` (si `>= 0`) y `subFd` (si `>= 0 && subFd != videoFd`) en `OwnedFd` antes de cualquier chequeo/retorno temprano → `fstat64` validando `S_IFREG` y `st_size > 0` antes de convertir `off64_t` a `u64` (fallo → `ERR_SAF_FD_NOT_REGULAR` y cierre por `Drop`) → `Arc<std::fs::File>`. Pool acotado reutilizable de **`12` slots de `256 KB` (`262_144` bytes = `3 MB <= 4 MB` RAM)**. Cada `GET` de streaming retiene a lo sumo `1` slot cero-copia durante `FileExt::read_at` (`tokio::task::spawn_blocking`) + `write_all` al socket (acotado por el timeout duro de escritura `15 s`), devolviéndolo inmediatamente al terminar el chunk o ante `EPIPE`/`ECONNRESET` (`CLIENT_SEEK_ABORT`). Prohibido reabrir `/proc/self/fd/N` o rutas absolutas, y prohibido `lseek+read`, `mmap()` o `sendfile(2)`.
  - **Servidor HTTP/1.1 estricto RFC 9110 (`rust/src/http_server.rs`):** `tokio` + `hyper` (`http1_only(true)`) + `axum` (sin `tiny_http`, sin `NanoHTTPD`, sin el crate independiente `tokio-sync`; usar `tokio::sync`). Bind en `0.0.0.0:<puerto>` (`8080`, reintento `8081..=8090`, agotamiento → `ERR_HTTP_PORT_EXHAUSTED`), sin TLS/HTTPS. Timeouts duros: lectura de headers `10 s`, lectura de cuerpo `POST /api/telemetry` `10 s`, progreso de escritura `15 s` y TCP keepalive. Semántica RFC 9110:
    - `HEAD`: aplica la misma evaluación de `Range` e `If-Range` fuerte que `GET` (RFC 9110 §9.3.2 y §13.1.5), devolviendo headers exactos (incluido `Content-Length` real o de framing multipart) sin adquirir buffer `256 KB`, sin leer `mdat` y sin consumir permiso del semáforo de `8` streams.
    - `Range` ausente o sintácticamente inválido / unidad desconocida → `200 OK` completo.
    - `Range` sintácticamente válido satisfacible → `206 Partial Content` (`bytes=a-b`, `bytes=a-`, `bytes=-n`, o `multipart/byteranges`). Si llegan `> 16` sub-rangos, primero se fusionan (*coalesce*) adyacentes/solapados; si aún excede `16`, se ignora `Range` y se responde `200 OK` conforme a RFC 9110 §14.2.
    - `Range` sintácticamente válido insatisfacible → `416 Range Not Satisfiable` con `Content-Range: bytes */<virtual_len>`.
    - `ETag` fuerte `"<sid>-<virtual_len>-<mode>"` e `If-Range` (en `GET` y `HEAD`: exige coincidencia fuerte; `ETag` débil `W/"..."` o fecha HTTP sin `Last-Modified` caen a `200 OK`).
    - Compresión `gzip`/`deflate` deshabilitada en `/media/*`. `GET /` sirve HTML con `Cache-Control: no-store, no-cache, must-revalidate` y `Pragma: no-cache`, reemplazando el marcador `/*__VID2LOCAL_SESSION_JSON__*/null` por `SessionDto` escapado (`<` → `\u003c`, `>` → `\u003e`, `\u2028`, `\u2029`) + `GET /api/session` (si aplica Trade-off #1).
    - Semáforo `tokio::sync::Semaphore::new(8)` exclusivo para `GET` de streaming (`/media/<sid>/video.mp4` en Active; exceso → `503 Service Unavailable` + `Retry-After: 1` + `ERR_HTTP_MAX_CONNS`). `POST /api/telemetry` corta en `16 KB` reales sobre el stream (`Transfer-Encoding: chunked` incluido), respondiendo `200 OK` con `{ok: true, session: SessionDto}` para `CAPABILITY_PROBE` y `204 No Content` para eventos regulares. `Negotiated.error != null` devuelve `415 Unsupported Media Type` en `/media/<sid>/*`. `EPIPE`/`ECONNRESET` → `DEBUG: CLIENT_SEEK_ABORT` liberando el slot inmediatamente.
    - Actualiza `last_http_activity_epoch_ms` por cada chunk enviado en `/media/<sid>/*`.
  - **Inspector de códecs (`rust/src/mp4_inspector.rs`):** parsea `ftyp`, `moov` (techo `<= 32 MB` también en `direct_mp4` → `ERR_MEDIA_MP4_MOOV_TOO_LARGE`), `mvhd`/`mdhd`/`stts` (extracción de FPS nominal, detección VFR y bitrate medio `mdat`/`duration` para `WARN_MEDIA_HIGH_PROFILE_OR_FPS` y `MicroDVD`), y jerarquía `stsd`: sample entries `avc1`/`avc3` (sub-caja `avcC`: `profile_idc`, `chroma_format_idc`, `bit_depth`, `level_idc`), `mp4a` (`esds` `AudioObjectType` y `objectTypeIndication` `0x69`/`0x6B` MP3), `ac-3`, `ec-3`, `av01`, `hvc1`/`hev1`, `vp09`, `dtsc`/`dtsx`/`mlpa`. Aplica estrictamente la allowlist de `shared-architecture`, rechaza ausencia de pista de video, MP4 fragmentado (`moof`/`mvex`), múltiples `mdat` o cajas `saio`/`iloc` con `ERR_MEDIA_CONTAINER_UNSUPPORTED`, y difiere AC-3/E-AC-3 único y HEVC/VP9 a `CAPABILITY_PROBE` (`LoadedProvisional` → `Negotiated`).
  - **Direct Play vs Virtual Fast-Start MP4 (`rust/src/virtual_faststart.rs`):** si `moov` precede a `mdat` **y** la pista principal de audio ya es compatible, activa `direct_mp4` sobre `OwnedFd` con `virtual_len = st_size`. Si `mdat` precede a `moov` **o** hay pista principal incompatible (AC-3/E-AC-3/DTS) con pista secundaria AAC-LC/MP3 que debe priorizarse, lee `moov` (`<= 32 MB`) y usa `shiguredo_mp4` para reescribir `moov` al inicio (omitiendo/deshabilitando pistas de audio incompatibles en el `moov` reescrito cuando aplique) con punto fijo hasta convergencia real (`delta == 0`), acotado por `T + 1` iteraciones (`T` = pistas; no convergencia → `ERR_MEDIA_MP4_PARSE_FAILED`): promueve `stco` → `co64` cuando cualquier offset supere `u32::MAX` (`4_294_967_295`), recalcula cajas padre y verifica en cada iteración `moov <= 32 MB` (`ERR_MEDIA_MP4_MOOV_TOO_LARGE`). Soporta cabecera `mdat` de `64` bits (`size == 1` / `largesize`) y preserva o descarta `free`/`skip`/`uuid`/`udta` de forma explícita. `VirtualFileLayout` traduce offsets lógicos a segmento 0 RAM (`ftyp` + `moov` parcheado) y segmento 1 `OwnedFd` acotado estrictamente a `original_mdat_start..original_mdat_end`; `Content-Length`, `ETag`, `Content-Range` y `416` usan siempre `virtual_len`.
  - **Observabilidad y perfil release (`rust/src/telemetry_ring.rs`, `rust/Cargo.toml`):** `VecDeque` acotado a `500` eventos (`seq: u64`, `epoch_ms`, `level`, `code`, `detail`) rastreando `oldest_seq` y `dropped_count`, `last_http_activity_epoch_ms` atómico y `latest_probe` ligado a `session_id`; `android_logger::init_once` bajo `#[cfg(target_os = "android")]`. Perfil `[profile.release]` con `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `panic = "unwind"`, `strip = true` (reteniendo copia sin strip fuera de la APK para simbolizar con `gimli-rs/addr2line`).
  - **Criterios de aceptación verificables (`OUT-1`, `OUT-2`, `falsified_by`):**
    1. (`OUT-1`) Tests unitarios y `cucumber-rs` sobre `HEAD` (con `Range` e `If-Range` fuerte/débil sin leer `mdat`), `200` (sin `Range`, `Range` inválido o `> 16` sub-rangos no fusionables), `206` simple y `multipart/byteranges` (con coalescing), `416` (`bytes */<virtual_len>`), `410 Gone` tras unload/reemplazo, `415` en `/media/<sid>/*` cuando `Negotiated.error != null` y cruce `moov`→`mdat` sin filtrar bytes de `moov` original.
    2. (`OUT-1`, `falsified_by`) Test de promoción `stco` → `co64` en cascada multipista (`> 2` pistas cruzando `u32::MAX`), priorización de pista secundaria AAC-LC/MP3 sobre AC-3/DTS en `virtual_faststart_mp4`, cabecera `mdat` de `64` bits, rechazo de `moof`/`mvex` y múltiples `mdat`, `moov <= 32 MB` tras expansión y pool `pread64` cero-copia `<= 4 MB` RAM (`12 × 256 KB`).
    3. (`OUT-2`) 9ª conexión `GET` simultánea a `/media/<sid>/video.mp4` devuelve `503` + `Retry-After: 1` (`ERR_HTTP_MAX_CONNS`) mientras `GET /`, `GET /api/session` (si aplica Trade-off #1), `HEAD` y `POST /api/telemetry` siguen respondiendo; `POST /api/telemetry` chunked `> 16 KB` devuelve `413`; `CAPABILITY_PROBE` devuelve `200` con `SessionDto`.
    4. (`OUT-2`) Corte abrupto simulado (`EPIPE`/`ECONNRESET`) registra `DEBUG: CLIENT_SEEK_ABORT` sin escalar a error y libera el slot del pool de inmediato; `nativeStopServer()` invoca `nativeUnloadMedia()` y termina en `<= 2 s` aun con cliente colgado.
    5. (`OUT-2`) Entradas inválidas (`videoFd = -1` con `subFd >= 0`, `subFd == videoFd`, pipe no regular, `st_size = 0`, Hi10P, `122`/`244`, HE-AAC, Opus, ausencia de video, `moov > 32 MB`) devuelven `ERR_*` sin UB, fuga ni panic y preservan la sesión activa previa; `nativePollTelemetrySnapshot` informa `oldest_seq` y `dropped_count` al superar `500` eventos.
<!-- /sot:increment -->

<!-- sot:increment id="legacy-tv-web-client" -->
### `legacy-tv-web-client`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "TV legacy webOS/Tizen"
  outcomes:
    - {id: OUT-1, observable: "HTML5+ES5 unico en / con D-Pad"}
    - {id: OUT-2, observable: "CAPABILITY_PROBE y watchdog 3s"}
  non_goals:
    - {rule: "Sin ES6+ ni CDN", because: "Chromium 26-53"}
  falsified_by: ["Error JS o pantalla negra muda"]
  authority_boundaries:
    objective: "Cliente web TV ES5"
    artifacts_allowed: ["specs-workspace/**","web/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Active Increment` (Orden 2 | Depende de: `rust-http-mp4-engine`).
- **Alcance CFF aprobado:** documento único HTML5 + CSS2.1 + ES5 estricto (`"use strict";`, `var`, `function () {}`, sin `let`/`const`/`=>`/`Promise`/`fetch`/CSS Grid/`--var`/`gap`/`aspect-ratio`) servido en `/` desde el mismo origen sin CORS ni `crossorigin` para navegadores legacy (`LG webOS 1.0–4.x` Chromium 26–53, `NetCast`, `Tizen 2.x+` y `Vewd/Opera TV`); botón central preenfocado y gesto único OK (`13`) → `video.play()` + subtítulos + fullscreen sobre `#player-stage` probando prefijos estándar/`webkit`/`moz`/`ms`; navegación Pointer + 5-Way (`37–40`, `13`, `415`/`19`/`10252`/`32`, `412`/`417`, `413`, `461`/`27`/`8`, Amarilla `405`, Azul `406`/Info `457`); `CAPABILITY_PROBE` + eventos (`loadedmetadata`, `playing`, ráfagas `waiting`/`stalled`, `seeked`, `window.onerror` → `ERR_TV_JS_RUNTIME`, `video.onerror` con `MediaError.code` 1–4 y `err.message || ""`) vía `XMLHttpRequest` con timeout a `POST /api/telemetry`; watchdog de 3 s (`ERR_TV_BLACK_SCREEN_NO_VIDEO`); panel diagnóstico `ERR_*` de alto contraste en el TV.
- **Fronteras `AP-002` completas:** ver `shared-architecture` (prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repo).
- **Default técnico anclado (`OQ-4`):** perfil seguro de referencia H.264 8-bit ≤ L4.1 / 20 Mbps / 30p (advertencia `WARN_MEDIA_HIGH_PROFILE_OR_FPS` ante `L4.2`, `>20 Mbps` o `60p`) y mapeo base `461`/`27`/`8` para volver/cerrar diagnóstico; los límites exactos de 60p/bitrate en NetCast y teclas Return de otros fabricantes se ajustan tras prueba real vía telemetría (`[Requiere prueba en TV real]`).
- **Diseño técnico subordinado (Fase 3):**
  - **Artefacto objetivo `[por crear en /spec-apply]`:** `web/index.html` único y autocontenido (CSS2.1 + JS ES5 inline, cero frameworks, cero CDN, mismo origen `http://<IP>:<PUERTO>`, sin CORS ni `crossorigin` en `<video>`/`<track>`). Se integra automáticamente en `liblanstream.so` vía `rust/build.rs` (línea base provisional Trade-off #2).
  - **Restricciones ES5, CSS2.1 y 3 bloques `<script>` separados:**
    1. `<script>` #1: registra `window.onerror` (con guarda anti-bucle si falla `POST /api/telemetry`).
    2. `<script>` #2: contiene exactamente `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;` (ES5 válido antes de sustitución en servidor; `http_server.rs` reemplaza ese marcador literal por el `SessionDto` escapado).
    3. `<script>` #3 (principal): `"use strict";` usando únicamente `var` y `function () {}`. Prohibidos: `let`, `const`, `=>`, `Promise`, `async`/`await`, `fetch()`, template literals, desestructuración, `class`, `Array.prototype.includes`, `Object.assign`, CSS Grid, variables `--var`, `gap` y `aspect-ratio`. Validado con chequeo sintáctico ES5 estático automatizado cuando exista `web/index.html`.
  - **Layout y flujo de gesto único:** `#player-stage` fijo a pantalla completa (`#000000`, `overflow: hidden`); botones `display: inline-block` con `font-size >= 24px` y foco `3px solid #FFD600` (legible en `1280×720` y `1920×1080`). Botón central de inicio preenfocado; al pulsar OK (`13`) o hacer clic (`onclick`) con película lista, invoca `video.play()` de forma defensiva (`if (p && typeof p.then === "function") { p.then(null, onPlayErr); }`), donde `onPlayErr` ignora `AbortError` y para cualquier otro rechazo registra `ERR_TV_MEDIA_ERROR` y muestra panel diagnóstico. Luego prepara el hook de subtítulos y solicita fullscreen **sobre el contenedor DOM `#player-stage`** (no fullscreen nativo de `<video>`, preservando visibilidad de `#sub-overlay`) probando `requestFullscreen`, `webkitRequestFullscreen`, `mozRequestFullScreen` y `msRequestFullscreen` dentro de `try { ... } catch (e) {}`.
  - **Máquina de estados D-Pad y mapeo de control remoto (Pointer + 5-Way):** ejecuta `event.preventDefault()` para `8`, `461`, `32` y `37–40`. Estados modales: `initial`, `playing_hidden_bar`, `controls_visible`, `diag_open`.

| Tecla / Evento | Códigos `keyCode` | Acción |
| :--- | :--- | :--- |
| Flechas | `37`, `38`, `39`, `40` | En `controls_visible` o `diag_open`: mover foco. En `playing_hidden_bar`: `37`/`39` seek corto (±10 s), `38`/`40` muestran controles. |
| OK / Enter | `13` (y `onclick`) | En `Empty`: consulta `GET /api/session` (Opción 2/3) o recarga `/` (Opción 1) y reenvía `CAPABILITY_PROBE`. En `initial` con sesión lista: gesto único `play()` + fullscreen `#player-stage`. En `playing_hidden_bar`: mostrar/ocultar controles. En `controls_visible`/`diag_open`: activar control enfocado. |
| Play (dedicada) | `415` | Invocar `video.play()` defensivo si está pausado. |
| Pause (dedicada) | `19` | Invocar `video.pause()`. |
| Play/Pause (toggle) | `10252`, `32` | Alternar reproducción/pausa sobre `<video>`. |
| RW / FF | `412`, `417` | Retroceder / avanzar salto largo (±30 s). |
| Stop | `413` | Pausar, resetear posición y volver a `initial`. |
| Back / Return | `461`, `27`, `8` | Cerrar `diag_open` si está abierto, ocultar `controls_visible` o salir de fullscreen (ancla `OQ-4`). |
| Amarilla | `405` | En `Active Increment`: muestra aviso inocuo `"Subtítulos disponibles en Next Increment"`. En `Next Increment`: abre/cicla menú de subtítulos (`#sub-overlay` ↔ `<track>`, tamaño/desfase). |
| Azul / Info | `406`, `457` | Abrir/cerrar panel diagnóstico `ERR_*` y refrescar estado vía `GET /api/session` (si aplica Trade-off #1). |

  - **Bootstrap, telemetría, watchdog `3 s` y panel `ERR_*`:** lee `window.__VID2LOCAL__`. En `window.onload`, envía `CAPABILITY_PROBE` con las `10` claves `canPlay` (`h264_bp`, `h264_hp`, `aac`, `mp3`, `ac3`, `eac3`, `hevc`, `vp9_mp4`, `mkv`, `hls_native`) y `apis` vía `XMLHttpRequest` a `POST /api/telemetry`, envolviendo `xhr.timeout = 5000` (después de `xhr.open()`) en `try/catch` con respaldo `setTimeout(..., 5000)` + `xhr.abort()`. Procesa la respuesta `200 OK` `{ok: true, session: SessionDto}` inmediatamente: si `session.error != null`, muestra el panel diagnóstico `ERR_*` sin intentar reproducir; si `state === "Empty"`, muestra `"Sin película cargada en el teléfono — pulsá OK para reintentar"`. Reporta `loadedmetadata`, `playing`, `seeked`, `window.onerror` (`ERR_TV_JS_RUNTIME`), `video.onerror` (`ERR_TV_MEDIA_ERROR` con `MediaError.code` 1–4, `networkState`, `readyState`, `currentTime`, `err.message || ""`) y `ERR_NET_THROUGHPUT_STALL` (`>= 3` eventos `waiting`/`stalled` en ventana deslizante de `30 s` —reiniciada tras reproducción estable— o `>= 2500 ms` de espera continua, con debounce de `1000 ms`). El watchdog mantiene un único handle: al disparar `playing` cancela cualquier timer previo, guarda `t0 = video.currentTime` y arma `setTimeout(..., 3000)`; se cancela en `pause`, `ended`, `emptied`, `seeking` y `error`. Si vence con `!video.paused && video.currentTime > t0 && video.videoWidth === 0`, emite `ERR_TV_BLACK_SCREEN_NO_VIDEO` y abre el panel diagnóstico de alto contraste (`#000000`/`#FFFFFF`/`#FFD600`). *(Límite documentado: `videoWidth === 0` no detecta pantalla negra del decodificador HW con metadatos `videoWidth > 0`; opcionalmente registra métricas de frames decodificados si el navegador las expone.)*
  - **Criterios de aceptación verificables (`OUT-1`, `OUT-2`, `falsified_by`):**
    1. (`OUT-1`, `falsified_by`) Chequeo estático confirma `web/index.html` autocontenido, `0` referencias externas, `0` construcciones ES6+/CSS moderno prohibidas, **3 bloques `<script>` separados** (`window.onerror`, `var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;`, lógica principal) y parseo ES5 limpio incluso antes de la sustitución server-side.
    2. (`OUT-1`) `#player-stage`, foco `3px solid #FFD600`, fuente `>= 24px`, `preventDefault()` en `8`/`461`/`32`/`37–40`, estados modales D-Pad, `AbortError` filtrado, aviso inocuo de `405` en Active y distinción Play (`415`)/Pause (`19`)/Toggle (`10252`, `32`).
    3. (`OUT-2`) `window.onload` despacha `CAPABILITY_PROBE` con las `10` claves `canPlay` vía XHR protegido (`xhr.timeout` en `try/catch` + respaldo `setTimeout`/`abort()`) a `POST /api/telemetry`, consume la respuesta `200 OK` mostrando `error` al instante, y aplica ventana deslizante `30 s` / `>= 2500 ms` (debounce `1000 ms`) en `ERR_NET_THROUGHPUT_STALL`.
    4. (`OUT-2`, `falsified_by`) Watchdog `3 s` con handle único se reinicia en `playing` repetido, se cancela en `pause`/`ended`/`emptied`/`seeking`/`error`, y dispara `ERR_TV_BLACK_SCREEN_NO_VIDEO` + panel diagnóstico visible ante `videoWidth === 0` avanzando tiempo.
<!-- /sot:increment -->

<!-- sot:increment id="android-server-survival-saf" -->
### `android-server-survival-saf`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "A53 One UI"
  outcomes:
    - {id: OUT-1, observable: ":server connectedDevice y Locks"}
    - {id: OUT-2, observable: "SAF detachFd e IPC 500ms"}
  non_goals:
    - {rule: "Sin Play", because: "APK privada SAF"}
  falsified_by: ["One UI mata :server"]
  authority_boundaries:
    objective: "App :server SAF"
    artifacts_allowed: ["specs-workspace/**","android/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Active Increment` (Orden 3 | Depende de: `rust-http-mp4-engine`, `legacy-tv-web-client`).
- **Alcance CFF aprobado:** app Kotlin + Jetpack Compose Material 3 (`Scaffold` `edge-to-edge`); servicio `LanStreamService` en `android:process=":server"` (`exported="false"`, `foregroundServiceType="connectedDevice"`); permisos de red/FGS/notificaciones/WakeLock/batería; inicio solo desde Activity visible; `Service.onTimeout` defensivo cerrando sockets (`ERR_AND_FGS_TIMEOUT`); re-publicación si se desliza la notificación; `PARTIAL_WAKE_LOCK` renovable y `WIFI_MODE_FULL_LOW_LATENCY` liberados en `onDestroy()`; auditoría `PowerManager.isIgnoringBatteryOptimizations` (`ERR_AND_BATTERY_RESTRICTED`); `ConnectivityManager.NetworkCallback` `TRANSPORT_WIFI` (`LinkProperties.linkAddresses`, bind `0.0.0.0:8080` con reintento `8081–8090`, `ERR_NET_WIFI_DROPPED` en `onLost`); `networkSecurityConfig`; SAF `ACTION_OPEN_DOCUMENT` (`*/*`) + `takePersistableUriPermission` + `detachFd()`; polling IPC `250–500 ms` desde UI visible y compilación `cargo-ndk` (`arm64-v8a`, perfil release compacto).
- **Fronteras `AP-002` completas:** ver `shared-architecture` (incluye `.unchained/invariants.yaml` en `artifacts_allowed` al aterrizar `android/build.gradle.kts`; prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repo).
- **`revisit_trigger` (`DEC-05`):** actualizaciones de Android 17+ / One UI que restrinjan `connectedDevice` o evidencien terminación de `:server` con pantalla apagada.
- **Diseño técnico subordinado (Fase 3):**
  - **Módulos objetivo `[por crear en /spec-apply]`** (paquete Kotlin nominal `com.codekova.vid2local`): `android/build.gradle.kts`, `android/settings.gradle.kts`, `android/app/build.gradle.kts` (`minSdk = 33`, `compileSdk >= 35` cubriendo Android 13–16), `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/res/xml/network_security_config.xml`, `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl` (línea base provisional Trade-off #3), `android/app/src/main/java/com/codekova/vid2local/MainActivity.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamService.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamBridge.kt` (carga `liblanstream.so` únicamente en `:server`), `android/app/src/main/java/com/codekova/vid2local/WifiNetworkMonitor.kt`, `android/app/src/main/java/com/codekova/vid2local/BatteryOptimizationAuditor.kt` y `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` (generado vía `cargo-ndk` con alineación de página `16 KB` para Android 15/16).
  - **Manifiesto, permisos (`10` exactos) y `networkSecurityConfig`:** declara los `9` permisos base (`INTERNET`, `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`, `CHANGE_NETWORK_STATE`, `CHANGE_WIFI_STATE`, `WAKE_LOCK`, `POST_NOTIFICATIONS`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_CONNECTED_DEVICE`) más `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` (10.º permiso requerido en Android por `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`; válido para APK privada sideload fuera de Play Store). `LanStreamService` declarado con `android:process=":server"`, `android:exported="false"` y `android:foregroundServiceType="connectedDevice"`. **`networkSecurityConfig`:** configura `<base-config cleartextTrafficPermitted="false" />` para conexiones HTTP *salientes* de la app (la UI habla con `:server` vía Binder IPC, no HTTP); no admite CIDRs RFC 1918 en `<domain-config>` y **no** gobierna el socket HTTP servidor *entrante* abierto por `liblanstream.so`. Prohibidos `MANAGE_EXTERNAL_STORAGE`, receptores `BOOT_COMPLETED` y tipos FGS `dataSync`, `mediaProcessing` o `shortService`.
  - **Ciclo de vida `ForegroundService` y supervivencia One UI:** arranque exclusivo desde `android/app/src/main/java/com/codekova/vid2local/MainActivity.kt` visible por acción explícita. Solicitud en ejecución de `POST_NOTIFICATIONS` (`ERR_AND_NOTIFICATION_DENIED` si se deniega). Notificación `ongoing` con `deleteIntent` usando `PendingIntent.FLAG_IMMUTABLE` (API 31+) hacia un `BroadcastReceiver` registrado dinámicamente con `RECEIVER_NOT_EXPORTED` dentro de `:server` (re-publica si la sesión sigue activa). `Service.onTimeout(int, int)` protegido con `compileSdk >= 35` y guardia `Build.VERSION.SDK_INT >= 35`: registra `ERR_AND_FGS_TIMEOUT`, invoca `nativeStopServer()` (`<= 2 s`), libera locks y ejecuta `stopSelf()`.
  - **Gestión acotada de locks y auditoría de batería:** `PowerManager.PARTIAL_WAKE_LOCK` configurado con `setReferenceCounted(false)`, lease de `30 min` y loop periódico propio en `:server` cada `60 s`: se adquiere inmediatamente al ejecutar `nativeLoadMedia` y al regresar la UI a primer plano; renueva solo si `last_http_activity_epoch_ms` (actualizado por cada chunk enviado en `/media/<sid>/*`) tuvo actividad en los últimos `5 min`; libera automáticamente tras `15 min` sin tráfico HTTP; y siempre se libera en `onDestroy()`. *(Límite operativo documentado: como JNI prohíbe adjuntar hilos Rust a la JVM, si se libera tras `> 15 min` de pausa con pantalla apagada, la re-adquisición automática en el loop `60 s` presenta latencia `<= 60 s` y depende de la exención de batería One UI.)* `WifiManager.WIFI_MODE_FULL_LOW_LATENCY` (nunca `WIFI_MODE_FULL_HIGH_PERF`) adquirido al iniciar y liberado en `onDestroy()` (en Android 10–16 con pantalla apagada puede degradar a ahorro/DTIM según firmware One UI; monitorear con `ERR_NET_THROUGHPUT_STALL` en el Galaxy A53 real). Al iniciar, `PowerManager.isIgnoringBatteryOptimizations(packageName)` audita One UI: si retorna `false`, emite `ERR_AND_BATTERY_RESTRICTED` y ofrece acceso guiado a `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` (fallback `ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS`).
  - **Red LAN IPv4 (`android/app/src/main/java/com/codekova/vid2local/WifiNetworkMonitor.kt`, alojado en `:server`):** `ConnectivityManager.NetworkCallback` filtrado por `NetworkCapabilities.TRANSPORT_WIFI`. En `onAvailable`/`onLinkPropertiesChanged`, guarda el handle `Network` activo, extrae `Inet4Address` no-loopback y no-link-local (`!isLoopbackAddress && !isLinkLocalAddress`, evitando `169.254.x.x`) desde `LinkProperties.linkAddresses` y actualiza la URL `http://<ipv4>:<puerto>/` sin reiniciar el listener en `0.0.0.0:<puerto>`. En `onLost(network)`, solo emite `ERR_NET_WIFI_DROPPED` y limpia la URL si `network == activeNetwork` (evita falsos positivos en roaming Wi-Fi); `:server` mantiene el listener vivo esperando reconexión. *(Hotspot Wi-Fi queda fuera del alcance base de `TRANSPORT_WIFI`.)* Prohibido `WifiManager.getConnectionInfo().getIpAddress()`.
  - **Selector SAF, propiedad de FDs e IPC UI (`android/app/src/main/java/com/codekova/vid2local/MainActivity.kt`, `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`):** `Intent.ACTION_OPEN_DOCUMENT` (`CATEGORY_OPENABLE`, filtro `*/*`); intenta `takePersistableUriPermission(uri, FLAG_GRANT_READ_URI_PERMISSION)` (si el proveedor temporal lanza `SecurityException`, degrada a permiso de sesión emitiendo `WARN_SAF_NON_PERSISTABLE`; si falla leer una URI ya persistida, emite `ERR_SAF_PERMISSION_REVOKED`). Abre `openFileDescriptor(uri, "r")` (error → `ERR_SAF_OPEN_FAILED`), transfiere el `ParcelFileDescriptor` por AIDL (Trade-off #3) y **`MainActivity.kt` cierra inmediatamente su `ParcelFileDescriptor` original en bloque `finally`/`.use {}`** tras completar la transacción Binder. En `:server`, verifica que `liblanstream.so` esté inicializada *antes* de llamar `detachFd()` (cierra el PFD en todo retorno temprano); en `Active Increment` pasa `subFd = -1` y `subFileName = null` a `nativeLoadMedia(videoFd, fileName, -1, null)`. La UI Compose (`Scaffold` `edge-to-edge`) consulta `pollTelemetrySnapshot(sinceSeq)` cada `250–500 ms` solo en `STARTED`/`RESUMED`, deteniendo el polling en `onStop()`. Al arrancar `:server`, invoca `nativeInit(logLevel, cacheDir)`.
  - **Criterios de aceptación verificables (`OUT-1`, `OUT-2`, `falsified_by`):**
    1. (`OUT-1`) `android/app/src/main/AndroidManifest.xml` declara `LanStreamService` en `:server`, `exported="false"`, `connectedDevice`, `minSdk = 33`, `compileSdk >= 35`, exactamente los `10` permisos listados y `0` tipos/permisos prohibidos (`dataSync`, `mediaProcessing`, `shortService`, `MANAGE_EXTERNAL_STORAGE`, `BOOT_COMPLETED`).
    2. (`OUT-1`, `falsified_by`) Pruebas unitarias JVM verifican `setReferenceCounted(false)`, adquisición en `nativeLoadMedia`/reanudación UI, renovación/liberación/re-adquisición del `PARTIAL_WAKE_LOCK` (loop `60 s` por chunk), liberación de `WIFI_MODE_FULL_LOW_LATENCY` en `onDestroy()`, `PendingIntent.FLAG_IMMUTABLE` + `RECEIVER_NOT_EXPORTED`, `Service.onTimeout` (`ERR_AND_FGS_TIMEOUT`) con guardia API 35 y auditoría `isIgnoringBatteryOptimizations` (`ERR_AND_BATTERY_RESTRICTED`).
    3. (`OUT-2`) Pruebas unitarias JVM verifican filtrado de `isLinkLocalAddress` y coincidencia `network == activeNetwork` en `onLost` (`ERR_NET_WIFI_DROPPED`), cierre garantizado del `ParcelFileDescriptor` original en `MainActivity.kt` y en retornos tempranos de `:server`, errores SAF (`ERR_SAF_OPEN_FAILED`/`ERR_SAF_PERMISSION_REVOKED`/`WARN_SAF_NON_PERSISTABLE`) y polling `250–500 ms` pausado en `onStop()`.
    4. (`OUT-1`, `OUT-2`) Compilación `cargo-ndk` produce `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` release compacto con alineación `16 KB`, **verificando que embebe `web/index.html` real** (no el HTML mínimo de respaldo de Orden 1, bajo Trade-off #2 Opción 1), sin cargar el binario nativo en el proceso UI.
<!-- /sot:increment -->

<!-- sot:increment id="subtitles-dual-pipeline" -->
### `subtitles-dual-pipeline`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "Subtitulo externo"
  outcomes:
    - {id: OUT-1, observable: "UTF-8 sin BOM JSON y VTT"}
    - {id: OUT-2, observable: "Overlay ES5 y <track>"}
  non_goals:
    - {rule: "Sin OCR PGS", because: "Cero transcode"}
  falsified_by: ["Overlay oculto o 0 cues"]
  authority_boundaries:
    objective: "Subtitulos duales"
    artifacts_allowed: ["specs-workspace/**","rust/**","web/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Next Increment` (Orden 1 | Depende de: `legacy-tv-web-client`, `android-server-survival-saf`).
- **Alcance CFF aprobado:** detección heurística de charset con `chardetng` + `encoding_rs` y conversión a UTF-8 sin BOM (`SRT`/`ASS`/`SSA`/`WebVTT`/`MicroDVD` con FPS del video); entrega dual en mismo origen (`/media/<sid>/subs.json` para `#sub-overlay` con `ontimeupdate` + `setInterval(..., 100)`, búsqueda binaria `O(log N)` y ajuste de tamaño/desfase `±0.5 s`; `/media/<sid>/subs.vtt` con `text/vtt; charset=utf-8` y cabecera `WEBVTT\n\n` para `<track>` forzando `mode = 'showing'`); extracción de subtítulos de texto embebidos MP4 `tx3g` (y MKV una vez aterrizado `matroska-demuxer` en `mkv-virtual-hls-and-fallbacks`); aborto determinista de PGS/VobSub (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`), `ERR_SUB_ENCODING_FALLBACK`, `ERR_SUB_TOO_LARGE` y `ERR_SUB_PARSE_EMPTY`.
- **Fronteras `AP-002` completas:** ver `shared-architecture` (prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repo). **Propiedad del segundo selector SAF:** al promover este incremento a `now`, su `/spec-propose` ampliará explícitamente `artifacts_allowed` para incorporar `android/**` (botón opcional de segundo archivo SAF y envío de `subFd`/`subFileName` vía AIDL).
- **Default técnico anclado (`OQ-3`):** iniciar siempre con Overlay DOM ES5 (`#sub-overlay`) como modo principal —también en fullscreen del contenedor `#player-stage`— y permitir conmutación manual a `<track>` WebVTT con tecla Amarilla (`405`) o si el navegador fuerza fullscreen nativo de `<video>` (ocultando `#sub-overlay` para evitar duplicados); si el TV ignora `<track>`, revertir a Overlay y emitir `ERR_SUB_TRACK_IGNORED_BY_TV`. La visibilidad real en fullscreen se confirma en TV físico (`[Requiere prueba en TV real]`).
- **Diseño técnico acotado (Fase 3 — sin `.feature` especulativos):**
  - **Pipeline de normalización en Rust:** lee `subFd` (`OwnedFd`, techo `<= 10 MB`; exceso → `ERR_SUB_TOO_LARGE` manteniendo el video reproducible). Aplica **sniffing explícito de BOM antes de invocar `chardetng`**: UTF-8 y UTF-16 LE/BE vía `encoding_rs`, y **UTF-32 LE/BE decodificado manualmente en Rust** (dado que `encoding_rs` solo implementa el estándar WHATWG y carece de UTF-32); luego `chardetng` + `encoding_rs` hacia UTF-8 sin BOM (`ERR_SUB_ENCODING_FALLBACK` si hay fallback o reemplazos U+FFFD). Distingue `.sub` MicroDVD (texto) vs VobSub (bitmap) por **bytes mágicos**, nunca por extensión. Parsers: `SRT`, `ASS`/`SSA` (remueve `{...}`, `\N` → salto de línea), `WebVTT` y `MicroDVD` (precedencia FPS: cabecera `{1}{1}<fps>` > FPS nominal CBR del contenedor `mdhd`/`stts`; si es VFR o falta FPS, aplica `23.976` emitiendo `WARN_SUB_MICRODVD_FPS_FALLBACK`). Normaliza a `/media/<sid>/subs.json` (`{cues: [[start_ms, end_ms, text], ...]}` ordenados por `start_ms` —en cues solapados la búsqueda binaria retrocede hasta cubrir activos simultáneos—, `ERR_SUB_PARSE_EMPTY` si `0` cues) y `/media/<sid>/subs.vtt` (`text/vtt; charset=utf-8`, `WEBVTT\n\n`, admite `?offset_ms=<int>`).
  - **Subtítulos embebidos y precedencia:** dentro de la regla "1 película + 1 subtítulo", un subtítulo externo seleccionado por el usuario prevalece sobre cualquier pista embebida. Si hay múltiples pistas de texto embebidas sin subtítulo externo, se selecciona la primera compatible priorizando etiqueta de idioma `es`/`spa`. El techo `<= 10 MB` (`ERR_SUB_TOO_LARGE`) aplica también a pistas embebidas `tx3g`/`S_TEXT/*`. En este incremento se extraen pistas MP4 `tx3g` agrupando lecturas `pread64` en lotes; la extracción de pistas MKV (`S_TEXT/UTF8`, `S_TEXT/ASS`, `S_TEXT/SSA`) y detección de `S_HDMV/PGS`/`S_VOBSUB` se activan al aterrizar `matroska-demuxer` en `mkv-virtual-hls-and-fallbacks`. PGS/VobSub emiten `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED` y deshabilitan únicamente la pista de subtítulos sin OCR.
  - **Renderizado dual ES5 en TV:** `#sub-overlay` escapa texto estrictamente vía `textContent` / creación de nodos (sin `innerHTML` crudo ante etiquetas `<i>`/`<script>`), sincronizado con `ontimeupdate` + `setInterval(..., 100)`. Tecla Amarilla (`405`) abre/cicla menú ligero D-Pad (`Overlay` / `<track>` / `Tamaño S-M-L` / `Desfase ±0.5 s`; al usar `<track>`, tamaño depende del TV y el desfase recarga `/subs.vtt?offset_ms=`). Distinción explícita: fullscreen sobre `#player-stage` conserva `#sub-overlay` activo; solo la conmutación manual o un evento de fullscreen nativo exclusivo de `<video>` activa `<track>` forzando `textTracks[0].mode = 'showing'` y ocultando `#sub-overlay`. Disparador observable de `ERR_SUB_TRACK_IGNORED_BY_TV`: ausencia de `video.textTracks`, `textTracks.length === 0`, error al asignar `mode = 'showing'` o reversión manual cuando no se dibujan cues visibles.
  - **Criterio de promoción `next` → `now` (`DEC-03`):** finalización de los tres incrementos de `Active Increment` o cambio explícito de prioridad autorizado por `CodeKova` antes de `/spec-propose`. La validación empírica de `OQ-3` en Smart TV físico se ejecuta tras implementar el incremento (`revisit_trigger` de `DEC-06`).
<!-- /sot:increment -->

<!-- sot:increment id="mkv-virtual-hls-and-fallbacks" -->
### `mkv-virtual-hls-and-fallbacks`

```yaml
intent:
  status: human_authorized
  authorized_by: human
  problem_actor: "MKV H.264 + AAC"
  outcomes:
    - {id: OUT-1, observable: "HLS v3 TS 2-4s IDR <15MB"}
    - {id: OUT-2, observable: "Fallback MP4 o fMP4 ?t="}
  non_goals:
    - {rule: "No recodificar", because: "Frontera ERR_*"}
  falsified_by: ["MKV/HLS fallan en TV"]
  authority_boundaries:
    objective: "Remux MKV HLS v3"
    artifacts_allowed: ["specs-workspace/**","rust/**","web/**"]
    artifacts_forbidden: [".agents/rules/**"]
    release_actions: human_only
```

- **Horizonte:** `Next Increment` (Orden 2 | Depende de: `rust-http-mp4-engine`, `legacy-tv-web-client`, `android-server-survival-saf`, `subtitles-dual-pipeline`).
- **Alcance CFF aprobado:** parseo EBML (`SegmentInfo`, `Tracks`, `CodecPrivate`, `Cues`) con `matroska-demuxer` + empaquetador MPEG-TS propio (paquetes de 188 bytes, `PAT`/`PMT`/`PES`, AVCC → Annex-B con SPS/PPS antes del IDR, AAC crudo → ADTS 7 bytes) sintetizando en RAM playlist Virtual VOD HLS v3 (`#EXT-X-VERSION:3`, `#EXT-X-PLAYLIST-TYPE:VOD`, `#EXT-X-ENDLIST`, sin `EXT-X-MEDIA` ni `EXT-X-INDEPENDENT-SEGMENTS`, segmentos objetivo de `2–4 s` `<15 MB` con duración coincidente A/V); `ERR_MEDIA_MKV_NO_CUES` si falta `Cues`; fallback único sin transcodificación (**`ESCALATE COMP2-02`**: pendiente de decisión humana en pausa ociosa entre `cache_mp4` UFS 2.2 vs `fmp4_progressive` `?t=`); extracción de subtítulos de texto embebidos MKV reutilizando `matroska-demuxer` (rechazo PGS/VobSub con `ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`); validación empírica en TV real vía telemetría.
- **Fronteras `AP-002` completas:** ver `shared-architecture` (prohibidos `.agents/rules/**`, `.unchained/memory/adrs/**`, APKs firmados y rutas fuera del repo). *(La provisión de `cacheDir` desde Android y la limpieza de temporales al arrancar `:server` ya quedan preparadas en `nativeInit(logLevel, cacheDir)` de `android-server-survival-saf`.)*
- **Default técnico anclado (`OQ-1`):** cascada determinista (1) `virtual_hls_v3` si `canPlay.hls_native` no está vacío; (2) si el navegador rechaza `.m3u8` (`video.onerror` / `ERR_TV_MEDIA_ERROR` sobre `/master.m3u8`) o falta `Cues`, probar `direct_mkv` solo si `canPlay.mkv` es positivo; (3) fallback pragmático único elegido por decisión humana (`COMP2-02`, `cache_mp4` UFS 2.2 **o** `fmp4_progressive` `?t=`) (`[Requiere prueba en TV real]`).
- **Diseño técnico acotado (Fase 3 — sin contratos especulativos de `Future Possibilities`):**
  - **Demux EBML (`matroska-demuxer`):** extrae `SegmentInfo`, `Tracks`, `CodecPrivate` (`AVCDecoderConfigurationRecord`, `AudioSpecificConfig`), `ContentEncodings` (header stripping MKV) e índice `Cues`. Si falta `Cues`, omite ruta `virtual_hls_v3` emitiendo `ERR_MEDIA_MKV_NO_CUES` (todavía puede intentar `direct_mkv` si `canPlay.mkv` es no vacío, o el fallback único definido en `COMP2-02` tras confirmación del usuario). Ante EBML corrupto o no soportado, emite `ERR_MEDIA_MKV_PARSE_FAILED`. Habilita además la lectura streaming (`<= 10 MB`) de pistas `S_TEXT/UTF8`, `S_TEXT/ASS`, `S_TEXT/SSA` y detección de `S_HDMV/PGS`/`S_VOBSUB` (`ERR_SUB_IMAGE_FORMAT_UNSUPPORTED`) alimentando el pipeline de `subtitles-dual-pipeline`.
  - **Virtual VOD HLS v3 y muxer MPEG-TS propio (política única de concurrencia):** sirve `/media/<sid>/master.m3u8` (`#EXT-X-VERSION:3`, `#EXT-X-TARGETDURATION` igual al techo real máximo entre segmentos `Cues`, `#EXT-X-PLAYLIST-TYPE:VOD`, `#EXT-X-ENDLIST`; prohibidos `EXT-X-MEDIA` y `EXT-X-INDEPENDENT-SEGMENTS`) y segmentos `/media/<sid>/seg_<n>.ts` alineados a keyframes IDR (`2–4 s` como objetivo ideal; GOPs Blu-ray reales de `8–10 s` no pueden cortarse sin transcodificar). Política única de streaming TS: semáforo dedicado de **`2` remuxes concurrentes** (peticiones `3..=8` aceptadas por el semáforo HTTP encolan con timeout `10 s` antes de `503`/`ERR_HTTP_MAX_CONNS`); se emite en streaming por chunks y solo aborta con `ERR_MEDIA_MKV_SEGMENT_TOO_LARGE` si un único GOP requiere bufferizar `>= 15 MB` en RAM. Empaquetador MPEG-TS de `188` bytes (`PAT` `0x0000`, `PMT` `0x1000`, video `0x0100`, audio `0x0101`, `PCR`/PTS/DTS en `90 kHz`), manejando `lengthSizeMinusOne` (`1`/`2`/`4` bytes en AVCC), inserción de AUD (NALU 9), AVCC → Annex-B con SPS/PPS antes de cada IDR, **síntesis de DTS monotónico (`DTS <= PTS`) para H.264 con B-frames** (derivado de SPS/POC/lookahead) y selección de pista compatible prioritaria (`AAC-LC` ADTS `7` bytes `> MP3 > AC-3/E-AC-3` validado con `stream_type` PMT/PES explícito, o aborto determinista si el perfil HLS del TV no la admite según `OQ-2`).
  - **Guardas anti-sobrealcance de fallbacks (`OQ-1` / `ESCALATE COMP2-02`):** al iniciar `/spec-propose` de este incremento (**sin bloquear su promoción a `now` conforme a `DEC-03`**), se implementa **un único fallback primario** según el default que confirme el humano en `COMP2-02`: si es `cache_mp4` UFS 2.2 (barrido de huérfanos en `cacheDir` al arrancar `:server`, ejecución asíncrona cancelable con progreso y reserva `>= max(1.1 × size, size + 2 GB)` → `ERR_CACHE_NO_SPACE`), o si es `fmp4_progressive` (`/media/<sid>/stream.mp4?t=<sec>`, `Accept-Ranges: none`, exponiendo `baseTimeOffset` al cliente ES5 para mantener seek y subtítulos sincronizados).
  - **Límite de horizonte (`DEC-03`):** este bloque **no** especifica contratos ni escenarios para el Plan B C++/NDK `rsmpeg` + `libavformat` (LGPLv2.1) ni para contenedores MPEG-TS (`.ts`/`.m2ts`) sin `Cues`; ambos permanecen estrictamente en `Future Possibilities` de `specs-workspace/roadmap.md`.
  - **Criterio de promoción `next` → `now` (`DEC-03`):** finalización de los tres incrementos de `Active Increment` o cambio explícito de prioridad autorizado por `CodeKova` antes de `/spec-propose`. La validación empírica de `OQ-1` (estabilidad real de HLS v3 vs `direct_mkv` vs fallback) y `OQ-2` en Smart TV físico se ejecuta vía telemetría / prueba de reproducción (`revisit_trigger` de `DEC-06`) una vez implementado el incremento o mediante un spike acotado fuera de `CAPABILITY_PROBE`.
<!-- /sot:increment -->
