# Tasks: `android-server-survival-saf`

## Parallel Execution Plan

| Wave | Lane | Tasks | Exclusive files | Depends on |
| :--- | :--- | :--- | :--- | :--- |
| Wave 0 | `w0-scaffold` | T0 | `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/gradle.properties`, `android/app/build.gradle.kts`, `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/res/xml/network_security_config.xml`, `android/app/src/main/res/values/strings.xml`, `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`, `android/app/src/main/java/com/codekova/vid2local/NativeLanStream.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamContracts.kt` | — |
| Wave 1 | `w1-bridge-net` | T1 | `android/app/src/main/java/com/codekova/vid2local/LanStreamBridge.kt`, `android/app/src/main/java/com/codekova/vid2local/WifiNetworkMonitor.kt`, `android/app/src/main/java/com/codekova/vid2local/BatteryOptimizationAuditor.kt`, `android/app/src/test/java/com/codekova/vid2local/LanStreamBridgeTest.kt`, `android/app/src/test/java/com/codekova/vid2local/WifiNetworkMonitorTest.kt`, `android/app/src/test/java/com/codekova/vid2local/BatteryOptimizationAuditorTest.kt` | w0-scaffold |
| Wave 1 | `w1-service` | T2 | `android/app/src/main/java/com/codekova/vid2local/LanStreamService.kt`, `android/app/src/main/java/com/codekova/vid2local/WakeAndWifiLockManager.kt`, `android/app/src/test/java/com/codekova/vid2local/LanStreamServiceLifecycleTest.kt`, `android/app/src/test/java/com/codekova/vid2local/WakeAndWifiLockManagerTest.kt` | w0-scaffold |
| Wave 1 | `w1-ui-saf` | T3 | `android/app/src/main/java/com/codekova/vid2local/MainActivity.kt`, `android/app/src/main/java/com/codekova/vid2local/SafDocumentHelper.kt`, `android/app/src/main/java/com/codekova/vid2local/TelemetryPoller.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamUiState.kt`, `android/app/src/test/java/com/codekova/vid2local/SafDocumentHelperTest.kt`, `android/app/src/test/java/com/codekova/vid2local/TelemetryPollerTest.kt`, `android/app/src/test/java/com/codekova/vid2local/ManifestContractTest.kt` | w0-scaffold |
| Wave 1 | `w1-ndk-build` | T4 | `android/scripts/build_native_arm64.sh`, `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` | w0-scaffold |

Parallelism: 4 lanes — Wave 0 centraliza los archivos compartidos de Gradle, manifiesto, AIDL, binding JNI exacto y contratos Kotlin (`LanStreamContracts.kt`). Wave 1 paraleliza en 4 lanes disjuntos (sin solapamiento de archivos): puente/red/batería (`w1-bridge-net`), ciclo de vida `:server`/locks (`w1-service`), UI Compose/SAF/polling/manifiesto (`w1-ui-saf`) y compilación nativa `cargo-ndk` `arm64-v8a` con alineación `16 KB` (`w1-ndk-build`).

> **Nota `STEP_GLOBS_NOTES` (`locked_paths_during_apply`):** este plan no toca `rust/src/**`, `rust/tests/bdd.rs`, `rust/tests/bdd/**`, `web/**`, `specs-workspace/artifacts/**` ni `.unchained/invariants.yaml`. Los tests unitarios de Android viven en `android/app/src/test/java/com/codekova/vid2local/`.

## Implementation Tasks

- [x] T0: Crear el scaffold Gradle `android/` fijando AGP `8.5.2`, Kotlin `1.9.24`, Compose Compiler Extension `1.5.14`, Compose BOM `2024.06.00`, `jvmTarget = "17"`, `minSdk = 33`, `compileSdk = 35`, `targetSdk = 35`, AIDL habilitado y JUnit `4.13.2` (`testOptions.unitTests.isReturnDefaultValues = true`), `AndroidManifest.xml` con exactamente `10` permisos requeridos y `0` prohibidos (`LanStreamService` en `:server`, `exported="false"`, `foregroundServiceType="connectedDevice"`), `network_security_config.xml` (`cleartextTrafficPermitted="false"` en `base-config`), `strings.xml`, `ILanStreamService.aidl` (`DEC-07`, `1c = Opción 1`), `NativeLanStream.kt` con las `7` funciones `external fun` exactas alineadas a `rust/src/jni_bridge.rs` y `LanStreamContracts.kt` con **ports Kotlin puros** (`NativeEnginePort`, `WakeLockPort`, `WifiLockPort`, `NetworkMonitorPort`, `BatteryStatusPort`, `SafResolverPort`, `ClockPort`), constantes (`0.0.0.0:8080..8090`) y DTOs JSON (`StartServerResult`, `LoadMediaResult`, `TelemetrySnapshotDto` con `last_http_activity_epoch_ms`, `WifiNetworkState`).
  - Lane: `w0-scaffold`
  - Files: `android/settings.gradle.kts`, `android/build.gradle.kts`, `android/gradle.properties`, `android/app/build.gradle.kts`, `android/app/src/main/AndroidManifest.xml`, `android/app/src/main/res/xml/network_security_config.xml`, `android/app/src/main/res/values/strings.xml`, `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`, `android/app/src/main/java/com/codekova/vid2local/NativeLanStream.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamContracts.kt`
  - Depends on: —
  - Verify: `gradle -p android :app:compileDebugAidl`

- [x] T1: Implementar `LanStreamBridge.kt` (implementa `NativeEnginePort`, `nativeInit` único antes de aceptar `detachFd`, delegación de las `7` funciones JNI y helper de lectura local de `last_http_activity_epoch_ms`), `WifiNetworkMonitor.kt` (`ConnectivityManager.NetworkCallback` `TRANSPORT_WIFI`, filtrado `!isLoopbackAddress && !isLinkLocalAddress`, actualización de URL sin reiniciar listener, `onLost` coincidiendo con `activeNetwork` → `ERR_NET_WIFI_DROPPED`), `BatteryOptimizationAuditor.kt` (emisor único de `ERR_AND_BATTERY_RESTRICTED` vía AIDL `recordAndroidEvent`, Intent primario `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` + fallback `ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS`) y sus tests unitarios JVM puros (`LanStreamBridgeTest.kt`, `WifiNetworkMonitorTest.kt`, `BatteryOptimizationAuditorTest.kt`).
  - Lane: `w1-bridge-net`
  - Files: `android/app/src/main/java/com/codekova/vid2local/LanStreamBridge.kt`, `android/app/src/main/java/com/codekova/vid2local/WifiNetworkMonitor.kt`, `android/app/src/main/java/com/codekova/vid2local/BatteryOptimizationAuditor.kt`, `android/app/src/test/java/com/codekova/vid2local/LanStreamBridgeTest.kt`, `android/app/src/test/java/com/codekova/vid2local/WifiNetworkMonitorTest.kt`, `android/app/src/test/java/com/codekova/vid2local/BatteryOptimizationAuditorTest.kt`
  - Depends on: T0
  - Verify: Verificación estática del lane en paralelo; la ejecución autoritativa de `gradle -p android :app:testDebugUnitTest` corre en el gate serializado post-Wave 1 (para evitar contención de locks en `android/app/build/` y compilación cruzada).

- [x] T2: Implementar `WakeAndWifiLockManager.kt` (`PARTIAL_WAKE_LOCK` `setReferenceCounted(false)`, lease `30 min`, loop `60 s` en `:server` alimentado por `pollLastHttpActivityEpochMs()`, renovación si actividad `<= 5 min`, liberación tras `15 min` inactivo, re-adquisición al reanudar actividad o UI, `WIFI_MODE_FULL_LOW_LATENCY` y liberación en `onDestroy`), `LanStreamService.kt` (en `:server`, `ILanStreamService.Stub`, notificación `ongoing` con `PendingIntent.FLAG_IMMUTABLE` + `BroadcastReceiver` registrado con `RECEIVER_NOT_EXPORTED`, `Service.onTimeout` protegido por `Build.VERSION.SDK_INT >= 35` emitiendo `ERR_AND_FGS_TIMEOUT` + `stopServer` + liberación + `stopSelf`, chequeo `isInitialized()` antes de `detachFd()` y cierre de PFD en retornos tempranos, `subFd = -1`, `subFileName = null`) y sus tests unitarios JVM puros (`WakeAndWifiLockManagerTest.kt`, `LanStreamServiceLifecycleTest.kt`).
  - Lane: `w1-service`
  - Files: `android/app/src/main/java/com/codekova/vid2local/LanStreamService.kt`, `android/app/src/main/java/com/codekova/vid2local/WakeAndWifiLockManager.kt`, `android/app/src/test/java/com/codekova/vid2local/LanStreamServiceLifecycleTest.kt`, `android/app/src/test/java/com/codekova/vid2local/WakeAndWifiLockManagerTest.kt`
  - Depends on: T0
  - Verify: Verificación estática del lane en paralelo; la ejecución autoritativa de `gradle -p android :app:testDebugUnitTest` corre en el gate serializado post-Wave 1.

- [x] T3: Implementar `LanStreamUiState.kt`, `SafDocumentHelper.kt` (`ACTION_OPEN_DOCUMENT` `*/*`, `takePersistableUriPermission` con `WARN_SAF_NON_PERSISTABLE`, `ERR_SAF_PERMISSION_REVOKED`, `ERR_SAF_OPEN_FAILED` para `null` o excepción, cierre garantizado de PFD en `.use {}`/`finally`), `TelemetryPoller.kt` (`250–500 ms` pausado en `onStop()`, `sinceSeq` monotónico), `MainActivity.kt` (Compose M3 `Scaffold` `edge-to-edge`, bind AIDL a `:server`, sin `System.loadLibrary`, emisor único de `ERR_AND_NOTIFICATION_DENIED` vía `recordAndroidEvent`, aviso batería One UI) y sus tests unitarios JVM puros (`SafDocumentHelperTest.kt`, `TelemetryPollerTest.kt`, `ManifestContractTest.kt`).
  - Lane: `w1-ui-saf`
  - Files: `android/app/src/main/java/com/codekova/vid2local/MainActivity.kt`, `android/app/src/main/java/com/codekova/vid2local/SafDocumentHelper.kt`, `android/app/src/main/java/com/codekova/vid2local/TelemetryPoller.kt`, `android/app/src/main/java/com/codekova/vid2local/LanStreamUiState.kt`, `android/app/src/test/java/com/codekova/vid2local/SafDocumentHelperTest.kt`, `android/app/src/test/java/com/codekova/vid2local/TelemetryPollerTest.kt`, `android/app/src/test/java/com/codekova/vid2local/ManifestContractTest.kt`
  - Depends on: T0
  - Verify: Verificación estática del lane en paralelo; la ejecución autoritativa de `gradle -p android :app:testDebugUnitTest` corre en el gate serializado post-Wave 1.

- [x] T4: Crear `android/scripts/build_native_arm64.sh` para verificar/instalar NDK (`sdkmanager "ndk;27.2.12479018"` o versión disponible), target `aarch64-linux-android` y `cargo-ndk`, compilar `rust/` en `--release` con `RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"`, conservar copia sin strip en `rust/target/aarch64-linux-android/release/liblanstream.so`, generar copia stripped en `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so`, verificar alineación `PT_LOAD >= 0x4000` (`16 KB`) y confirmar que embebe `web/index.html` real (no el fallback mínimo de `rust/build.rs`).
  - Lane: `w1-ndk-build`
  - Files: `android/scripts/build_native_arm64.sh`, `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so`
  - Depends on: —
  - Verify: `bash android/scripts/build_native_arm64.sh`

## Must-Be-True

- **`OUT-1` (Manifiesto, 10 permisos exactos, 0 prohibidos y `networkSecurityConfig`):** `@sc-android-server-survival-saf-01..02` en verde. Verify: T0, T3 (`ManifestContractTest`).
- **`OUT-1` / `falsified_by` (FGS `connectedDevice`, notificación protegida, `Service.onTimeout`, locks y batería One UI):** `@sc-android-server-survival-saf-03..07` en verde. Verify: T1, T2.
- **`OUT-2` (`WifiNetworkMonitor` IPv4 y `onLost` selectivo):** `@sc-android-server-survival-saf-08..09` en verde. Verify: T1.
- **`OUT-2` (AIDL tipado, 7 firmas JNI reales, SAF `detachFd`/cierre PFD, errores SAF y polling `250–500 ms` pausado en `onStop()`):** `@sc-android-server-survival-saf-10..13` en verde. Verify: T0, T1, T2, T3.
- **`OUT-1`, `OUT-2` (`cargo-ndk` `arm64-v8a`, `16 KB` page alignment y `web/index.html` real embebido):** `@sc-android-server-survival-saf-14` en verde. Verify: T4.

## Documentation Impact Classification (Diátaxis + Tier A/B/C)

- **`docs/` / `CHANGELOG.md`:** `AGENTS.md` difiere `/spec-docs` hasta después de aterrizar el primer incremento consolidado; no se crean ni editan en este cambio.
- **`.unchained/invariants.yaml` (Gobernanza):** Se mantiene intacto durante esta propuesta; registrar `./gradlew`/`gradle` una vez que `android/build.gradle.kts` esté mergeado.
- **`SOURCE_OF_TRUTH_NOTES`:** Ninguna (`sot.md` alineado 100%; `NativeLanStream` coincide con `rust/src/jni_bridge.rs` y `LanStreamBridge` actúa como fachada).
