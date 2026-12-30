Status: resolved
Change: android-server-survival-saf
Risk Tier: 3
Round: 1
reviewers_run:
  - comprehension (isolation_mode: fresh_subagent)
  - decision_fidelity (isolation_mode: fresh_subagent)
  - codebase_details (isolation_mode: fresh_subagent)
  - design_critic (isolation_mode: fresh_subagent)
reviewers_not_run: []
unresolved_blockers: 0
unresolved_majors: 0
unresolved_escalates: 0

# Revisión Goldfish Tier 3 — `android-server-survival-saf`

## Resumen por revisor

| Revisor | Veredicto inicial | B / M / E / N | Resolución |
| :--- | :--- | :--- | :--- |
| `gf-comp` (`comprehension`) | `ISSUES` | 0 / 3 / 0 / 4 | Resuelto en `design.md` y `tasks.md` |
| `gf-dec` (`decision_fidelity`) | `PASS` | 0 / 0 / 0 / 2 | Verificado 100% alineado a `sot.md` y `DEC-01..DEC-08` |
| `gf-code` (`codebase_details`) | `PASS` | 0 / 0 / 0 / 1 | `rust/target/...` unificado en `tasks.md` |
| `gf-crit` (`design_critic`) | `ISSUES` | 0 / 3 / 0 / 1 | Resuelto en `design.md` y `tasks.md` |

## Hallazgos resueltos (`MAJOR`)

1. **Contención Gradle y compilación cruzada en Wave 1 (`gf-crit`):** En Wave 1 los appliers solo escriben y verifican estáticamente sus archivos disjuntos; `gradle -p android :app:testDebugUnitTest` corre serializado en el gate post-Wave 1 para evitar bloqueos sobre `android/app/build/`.
2. **Versiones AGP/Kotlin/Compose fijadas para Gradle 8.8 + Java 21 (`gf-crit`):** Fijado explícitamente en `design.md` y `tasks.md` (T0): AGP `8.5.2`, Kotlin `1.9.24`, Compose Compiler Extension `1.5.14`, Compose BOM `2024.06.00`, `jvmTarget = "17"`, JUnit `4.13.2`.
3. **Testabilidad JVM sin Robolectric (`gf-crit`, `gf-comp`):** T0 define ports Kotlin puros (`NativeEnginePort`, `WakeLockPort`, `WifiLockPort`, `NetworkMonitorPort`, `BatteryStatusPort`, `SafResolverPort`, `ClockPort`) y `testOptions.unitTests.isReturnDefaultValues = true` en `android/app/build.gradle.kts`.
4. **Esquemas JSON y alimentación local de `last_http_activity_epoch_ms` (`gf-comp`):** Documentados `StartServerResult`, `LoadMediaResult`, `TelemetrySnapshotDto` (`last_http_activity_epoch_ms`), `0.0.0.0:8080..8090` y consulta local de `:server` desde el loop de `60 s`.
5. **Emisor único de `ERR_AND_NOTIFICATION_DENIED` y `ERR_AND_BATTERY_RESTRICTED` (`gf-comp`):** `MainActivity` emite `ERR_AND_NOTIFICATION_DENIED` y `BatteryOptimizationAuditor` emite `ERR_AND_BATTERY_RESTRICTED` vía AIDL `recordAndroidEvent` tras enlazar el Binder.

## NITs atendidos / registrados

- Ruta sin strip unificada a `rust/target/aarch64-linux-android/release/liblanstream.so` (`gf-code`, `gf-comp`).
- Dependencia innecesaria de `T4` sobre `T0` eliminada (`gf-crit`).
- Versión sugerida de NDK documentada (`ndk;27.2.12479018` con fallback a versión disponible vía `sdkmanager`) (`gf-comp`).
- Defecto latente fuera de alcance confirmado: `rust/src/saf_io.rs:336` en corrida paralela de `cargo test --lib` (`--test-threads=1` pasa).
