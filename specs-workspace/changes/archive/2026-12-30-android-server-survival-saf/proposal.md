# Propuesta: `android-server-survival-saf`

- **Risk Tier:** Tier 3 (proceso aislado `:server`, ForegroundService `connectedDevice` API 33–36, locks One UI, SAF `detachFd()`, Binder AIDL y build nativo `cargo-ndk` `16 KB`)
- **Horizonte:** `Active Increment` (`now` — Orden 3, depende de `rust-http-mp4-engine`, `legacy-tv-web-client`)
- **Rama:** `feat/android-server-survival-saf`
- **SoT (solo lectura):** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L257-L294` (`shared-architecture` `L5-L152`)
- **Intent Digest:** `0492bd7d126986511651dc809b274fe9d4eab6794fc54c86cc2ed567ed3583d5`
- **Decisiones:** `DEC-01`, `DEC-02`, `DEC-05`, `DEC-06`, `DEC-07` (`1b/1c = Opción 1`)

## Why

`rust-http-mp4-engine` y `legacy-tv-web-client` ya están mergeados en `main` con `web/index.html` embebido en `liblanstream.so` vía `rust/build.rs`, pero todavía no existe el proyecto Android (`android/`). Para ejecutar el servidor LAN 1080p sin transcodificación en un Samsung Galaxy A53 5G (Android 13–16 / One UI), se necesita la app Kotlin + Jetpack Compose que aísle `liblanstream.so` en `:server`, sobreviva con pantalla apagada, transfiera archivos mediante SAF `detachFd()` y compile `liblanstream.so` (`arm64-v8a`, alineación `16 KB`).

## What Changes

- Crear el proyecto Gradle `android/` (`minSdk = 33`, `compileSdk >= 35`, paquete `com.codekova.vid2local`) con `AndroidManifest.xml` (`10` permisos exactos, `LanStreamService` en `:server`, `exported="false"`, `connectedDevice`) y `network_security_config.xml` (`cleartextTrafficPermitted="false"` para HTTP saliente).
- Definir el contrato IPC AIDL tipado `ILanStreamService.aidl` (`DEC-07`, `1c = Opción 1`) y el binding JNI `NativeLanStream.kt` + fachada `LanStreamBridge.kt` alineado a las `7` funciones reales de `rust/src/jni_bridge.rs`, cargando `liblanstream.so` únicamente en `:server`.
- Implementar `LanStreamService.kt` + `WakeAndWifiLockManager.kt` (inicio solo desde Activity visible, `POST_NOTIFICATIONS`, notificación `ongoing` con `PendingIntent.FLAG_IMMUTABLE` y `RECEIVER_NOT_EXPORTED`, `Service.onTimeout` API 35 → `ERR_AND_FGS_TIMEOUT`, `PARTIAL_WAKE_LOCK` `setReferenceCounted(false)` con lease `30 min`/loop `60 s`, `WIFI_MODE_FULL_LOW_LATENCY`).
- Implementar `WifiNetworkMonitor.kt` (`TRANSPORT_WIFI`, filtrado `isLinkLocalAddress`, `onLost` coincidiendo con `activeNetwork` → `ERR_NET_WIFI_DROPPED`) y `BatteryOptimizationAuditor.kt` (`ERR_AND_BATTERY_RESTRICTED`).
- Implementar `MainActivity.kt` (Compose Material 3 `Scaffold` `edge-to-edge`), `SafDocumentHelper.kt` (`ACTION_OPEN_DOCUMENT` `*/*`, `takePersistableUriPermission`, cierre garantizado de PFD y `subFd = -1`) y `TelemetryPoller.kt` (`250–500 ms` pausado en `onStop()`).
- Agregar script `android/scripts/build_native_arm64.sh` y generar `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` vía `cargo-ndk` con alineación de página `16 KB` verificando que embebe `web/index.html` real.
- Incorporar pruebas unitarias JVM verificando manifiesto, locks, `onTimeout`, batería, red Wi-Fi, SAF/PFD y polling IPC.

## Non-goals

- Sin `MANAGE_EXTERNAL_STORAGE`, receptores `BOOT_COMPLETED`, tipos FGS `dataSync`/`mediaProcessing`/`shortService` ni Play Store, `because` la APK es privada sideload con SAF y `connectedDevice` (`DEC-02`, `DEC-05`).
- Sin `WIFI_MODE_FULL_HIGH_PERF` ni `WifiManager.getConnectionInfo().getIpAddress()`, `because` son APIs obsoletas (`DEC-05`).
- Sin subtítulos (`subFd` fijo en `-1`) ni MKV/HLS v3, `because` pertenecen a `Next Increment` (`DEC-03`).
- Sin modificar `rust/src/**`, `web/**`, `specs-workspace/artifacts/**` ni `.agents/rules/**`, `because` están fuera de alcance de este incremento.

## Falsified by

- Manifiesto con permisos/tipos prohibidos o ausentes, o carga de `liblanstream.so` en el proceso UI.
- One UI mata `:server` por ausencia de `connectedDevice`, fuga/no renovación de locks, o falta de guardia `Service.onTimeout`.
- Fuga de `ParcelFileDescriptor` en `MainActivity` o retornos tempranos de `:server`, o polling activo tras `onStop()`.
- `liblanstream.so` `arm64-v8a` sin alineación `16 KB` o embebiendo el HTML de respaldo en lugar de `web/index.html`.

## Open Questions

- Ninguna pregunta `intent_or_outcome` abierta ni preguntas sin ancla. Las decisiones técnicas (`DEC-01`, `DEC-05`, `DEC-07` `1b/1c = Opción 1`) están cerradas y ancladas en `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L257-L294` y `decision-log.yaml`.
