# Diseño Técnico: `android-server-survival-saf`

- **Risk Tier:** Tier 3
- **Paquete Kotlin:** `com.codekova.vid2local`
- **SDK:** `minSdk = 33` (Android 13), `compileSdk = 35` (o `36`), `targetSdk = 35`
- **Decisiones ancladas:** `DEC-01`, `DEC-02`, `DEC-05`, `DEC-06`, `DEC-07` (`1b = Opción 1`, `1c = Opción 1`)
- **SoT:** `specs-workspace/artifacts/vid2local-lan-v1/sot.md#L257-L294` y `L5-L152`

## 1. Topología de Dos Procesos y Frontera JNI Real

- **Proceso UI (default):** `MainActivity` (Kotlin + Jetpack Compose Material 3 `Scaffold` `edge-to-edge`), `SafDocumentHelper`, `TelemetryPoller`, `BatteryOptimizationAuditor` (solo consulta de estado y lanzamiento de Intents de configuración). **Nunca** carga `liblanstream.so`.
- **Proceso `:server` (`android:process=":server"`, `android:exported="false"`, `android:foregroundServiceType="connectedDevice"`):** aloja `LanStreamService`, `LanStreamBridge`, `NativeLanStream`, `WakeAndWifiLockManager` y `WifiNetworkMonitor`.

### Alineación exacta con `rust/src/jni_bridge.rs`

El código Rust ya mergeado en `main` exporta exactamente `7` símbolos JNI bajo la clase `com.codekova.vid2local.NativeLanStream`:

1. `nativeInit(logLevel: Int): Int`
2. `nativeStartServer(bindAddr: String?, portStart: Int, portEnd: Int): String`
3. `nativeLoadMedia(videoFd: Int, fileName: String, subFd: Int, subFileName: String?): String`
4. `nativeUnloadMedia(): Int`
5. `nativeStopServer(): Int`
6. `nativePollTelemetrySnapshot(sinceSeq: Long): String`
7. `nativeRecordAndroidEvent(code: String, level: String, detail: String): Int`

- **Toolchain Gradle fijado (compatible con Gradle 8.8 + Java 21):** AGP `8.5.2`, Kotlin `1.9.24`, Compose Compiler Extension `1.5.14`, Compose BOM `2024.06.00`, `jvmTarget = "17"`, JUnit `4.13.2` (sin `gradlew`; se invoca `gradle -p android` del entorno).

Para mantener `rust/src/**` intacto y habilitar pruebas unitarias JVM deterministas sin Robolectric ni errores `Method ... not mocked`:
- `NativeLanStream.kt` declara el objeto con los `7` métodos `external fun` exactos y una función `loadLibrary()` invocada exclusivamente desde `:server`.
- `LanStreamContracts.kt` define **ports Kotlin puros** (`NativeEnginePort`, `WakeLockPort`, `WifiLockPort`, `NetworkMonitorPort`, `BatteryStatusPort`, `SafResolverPort`, `ClockPort`) más constantes de red (`DEFAULT_BIND_ADDR = "0.0.0.0"`, `DEFAULT_PORT_START = 8080`, `DEFAULT_PORT_END = 8090`) y DTOs mínimos alineados al JSON real de `rust/src/jni_bridge.rs`:
  - `StartServerResult`: `{ ok, bound_port?, error_code?, message? }`
  - `LoadMediaResult`: `{ ok, session_id?, mode?, codec_summary?, warnings, error_code?, message? }`
  - `TelemetrySnapshotDto`: `{ oldest_seq, dropped_count, active_media_conns, last_http_activity_epoch_ms, session_state, latest_probe, events }`
  - `WifiNetworkState`: `{ networkId, ipv4, activeLanUrl }`
- `LanStreamBridge.kt` implementa `NativeEnginePort`, delega a `NativeLanStream`, asegura la inicialización (`nativeInit(logLevel)`) una única vez antes de operar, y garantiza no llamar `detachFd()` si el motor nativo no está inicializado.

## 2. Manifiesto, `10` Permisos Exactos y `networkSecurityConfig`

`android/app/src/main/AndroidManifest.xml` declara **exactamente 10 permisos**:
1. `android.permission.INTERNET`
2. `android.permission.ACCESS_NETWORK_STATE`
3. `android.permission.ACCESS_WIFI_STATE`
4. `android.permission.CHANGE_NETWORK_STATE`
5. `android.permission.CHANGE_WIFI_STATE`
6. `android.permission.WAKE_LOCK`
7. `android.permission.POST_NOTIFICATIONS`
8. `android.permission.FOREGROUND_SERVICE`
9. `android.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE`
10. `android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS`

**Prohibidos (0 apariciones):** `MANAGE_EXTERNAL_STORAGE`, `BOOT_COMPLETED`, `dataSync`, `mediaProcessing`, `shortService`.

`android/app/src/main/res/xml/network_security_config.xml`:
```xml
<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <base-config cleartextTrafficPermitted="false" />
</network-security-config>
```
Bloquea tráfico HTTP *saliente* de la app (la UI se comunica con `:server` por Binder AIDL) sin afectar el socket HTTP *entrante* abierto por `liblanstream.so` en `0.0.0.0:8080..8090`.

## 3. Contrato Binder IPC (`ILanStreamService.aidl` — `DEC-07`, `1c = Opción 1`)

Archivo: `android/app/src/main/aidl/com/codekova/vid2local/ILanStreamService.aidl`:
```aidl
package com.codekova.vid2local;

import android.os.ParcelFileDescriptor;

interface ILanStreamService {
    String startServer(int portStart, int portEnd);
    String loadMedia(in ParcelFileDescriptor videoPfd, String fileName);
    int unloadMedia();
    int stopServer();
    String pollTelemetrySnapshot(long sinceSeq);
    int recordAndroidEvent(String code, String level, String detail);
    String getActiveLanUrl();
    void onUiForeground();
}
```
Notas de propiedad de descriptor SAF:
- En `MainActivity.kt` / `SafDocumentHelper.kt`, tras `openFileDescriptor(uri, "r")`, el `ParcelFileDescriptor` original se usa dentro de `.use {}` / `finally` para garantizar su cierre inmediato una vez completada la transacción Binder.
- En `:server`, `LanStreamService.loadMedia(videoPfd, fileName)` recibe una copia duplicada por Binder. Verifica que `bridge.isInitialized()` sea verdadero **antes** de invocar `videoPfd.detachFd()`. En todo retorno temprano o excepción, cierra `videoPfd` sin fuga. En `Active Increment`, siempre pasa `subFd = -1` y `subFileName = null` a `nativeLoadMedia(detachedFd, fileName, -1, null)`.

## 4. Ciclo de Vida `LanStreamService` y Supervivencia One UI (`DEC-05`)

- **Arranque:** únicamente mediante acción explícita del usuario desde `MainActivity` visible (`startForegroundService`). Nunca desde `BOOT_COMPLETED`.
- **Notificación `ongoing`:**
  - Si `POST_NOTIFICATIONS` fue denegado en ejecución, emite `ERR_AND_NOTIFICATION_DENIED` vía `recordAndroidEvent`.
  - `deleteIntent` con `PendingIntent.FLAG_IMMUTABLE` apuntando a un `BroadcastReceiver` dinámico registrado dentro de `:server` con `Context.RECEIVER_NOT_EXPORTED` (re-publica la notificación mientras la sesión siga activa).
- **`Service.onTimeout(startId: Int, fgsType: Int)` (API 35+):**
  - Protegido con `compileSdk >= 35` y guardia runtime `Build.VERSION.SDK_INT >= 35`.
  - Registra `ERR_AND_FGS_TIMEOUT`, invoca `nativeStopServer()` (deadline duro `<= 2 s` garantizado en Rust), libera `PARTIAL_WAKE_LOCK` y `WIFI_MODE_FULL_LOW_LATENCY`, detiene el monitor Wi-Fi y llama `stopSelf()`.
- **`WakeAndWifiLockManager.kt`:**
  - `PARTIAL_WAKE_LOCK`: `setReferenceCounted(false)`, lease de `30 min` (`1_800_000 ms`). Loop periódico propio cada `60 s` en `:server`.
    - Se adquiere inmediatamente en `loadMedia` exitoso y en `onUiForeground()`.
    - Renueva si `now - lastHttpActivityEpochMs <= 5 min` (`300_000 ms`).
    - Libera si `now - lastHttpActivityEpochMs > 15 min` (`900_000 ms`).
    - Re-adquiere en el siguiente tick de `60 s` si vuelve a detectarse actividad HTTP reciente (`<= 5 min`).
    - Se libera siempre en `onDestroy()` / `onTimeout()`.
  - `WIFI_MODE_FULL_LOW_LATENCY` (nunca `WIFI_MODE_FULL_HIGH_PERF`): adquirido al iniciar el servicio y liberado en `onDestroy()` / `onTimeout()`.
- **Auditoría de batería (`BatteryOptimizationAuditor.kt`):**
  - Al iniciar, consulta `PowerManager.isIgnoringBatteryOptimizations(packageName)`.
  - Si retorna `false`, registra `ERR_AND_BATTERY_RESTRICTED` y expone `Intent` primario `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` (fallback `ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS`).

## 5. Monitor de Red LAN IPv4 (`WifiNetworkMonitor.kt`)

- Alojado en `:server`. Usa `ConnectivityManager.NetworkCallback` con `NetworkRequest` filtrado por `NetworkCapabilities.TRANSPORT_WIFI`.
- Prohibido `WifiManager.getConnectionInfo().getIpAddress()`.
- En `onAvailable(network)` / `onLinkPropertiesChanged(network, linkProperties)`:
  - Registra `activeNetwork = network`.
  - Extrae la primera dirección `Inet4Address` con `!isLoopbackAddress && !isLinkLocalAddress` (descarta `127.0.0.1` y `169.254.x.x`).
  - Construye la URL `http://<ipv4>:<boundPort>/` sin reiniciar el listener en `0.0.0.0:<boundPort>`.
- En `onLost(network)`:
  - Solo si `network == activeNetwork`: limpia `activeNetwork = null`, limpia la URL IPv4 y registra `ERR_NET_WIFI_DROPPED`. Si es otro handle (roaming Wi-Fi), ignora.
  - Mantiene el listener HTTP de Rust vivo esperando reconexión.

## 6. SAF y Polling UI (`SafDocumentHelper.kt`, `TelemetryPoller.kt`)

- Selector SAF: `Intent.ACTION_OPEN_DOCUMENT` con `CATEGORY_OPENABLE` y filtro `*/*`.
- Persistencia: intenta `contentResolver.takePersistableUriPermission(uri, FLAG_GRANT_READ_URI_PERMISSION)`.
  - Si el proveedor temporal lanza `SecurityException` al persistir → emite `WARN_SAF_NON_PERSISTABLE` y continúa con permiso temporal de sesión.
  - Si falla leer una URI previamente persistida por `SecurityException` → emite `ERR_SAF_PERMISSION_REVOKED`.
  - Si `openFileDescriptor(uri, "r")` retorna `null` o lanza excepción → emite `ERR_SAF_OPEN_FAILED`.
- Polling IPC: `TelemetryPoller.kt` ejecuta `pollTelemetrySnapshot(sinceSeq)` con intervalo configurable dentro de `250–500 ms` (default `400 ms`) exclusivamente entre `onStart()` y `onStop()`, cancelando el ciclo en `onStop()`.
- UI Compose (`MainActivity.kt`): `MaterialTheme` + `Scaffold` `edge-to-edge` (`enableEdgeToEdge()`) mostrando URL LAN copiable, botón seleccionar video, estado de `:server`, aviso de batería One UI (`ERR_AND_BATTERY_RESTRICTED`), estado `POST_NOTIFICATIONS` y consola de telemetría/errores `ERR_*`.

## 7. Build Nativo `cargo-ndk` (`arm64-v8a`, `16 KB` Page Alignment)

Script: `android/scripts/build_native_arm64.sh`:
1. Verifica disponibilidad de `NDK` (`ANDROID_NDK_HOME` / `/opt/android-sdk/ndk/*`), target Rust `aarch64-linux-android` y `cargo-ndk`. Si falta alguno en el entorno de build, lo instala (`rustup target add aarch64-linux-android`, `cargo install cargo-ndk` y/o `sdkmanager "ndk;<ver>"`).
2. Compila `cargo ndk -t arm64-v8a --platform 33 build --manifest-path rust/Cargo.toml --release` con `RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"`.
3. Conserva copia sin strip en `rust/target/aarch64-linux-android/release/liblanstream.so` para simbolización (`gimli-rs/addr2line`).
4. Copia y hace strip con `llvm-strip` del NDK hacia `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so`.
5. Verifica con `readelf -lW` (o `llvm-readelf`) que los segmentos `PT_LOAD` tengan alineación `>= 0x4000` (`16 KB`).
6. Verifica que los bytes de `android/app/src/main/jniLibs/arm64-v8a/liblanstream.so` contengan firmas únicas de `web/index.html` real (ej. `player-stage` y `CAPABILITY_PROBE`) y no únicamente el HTML mínimo de respaldo de `rust/build.rs`.

## 8. Estrategia de Tests Unitarios JVM y Verificación

- `ManifestContractTest.kt`: parsea `AndroidManifest.xml` y `network_security_config.xml` validando `10` permisos exactos, `0` prohibidos, `:server`, `exported="false"`, `connectedDevice` y `cleartextTrafficPermitted="false"`.
- `WakeAndWifiLockManagerTest.kt`: reloj inyectado y locks simulados validando `setReferenceCounted(false)`, adquisición en `loadMedia`/reanudación UI, renovación (`<= 5 min`), liberación (`> 15 min`), re-adquisición en loop `60 s`, `WIFI_MODE_FULL_LOW_LATENCY` y liberación en `onDestroy`.
- `LanStreamServiceLifecycleTest.kt`: `PendingIntent.FLAG_IMMUTABLE`, `RECEIVER_NOT_EXPORTED`, `Service.onTimeout` con guardia API 35 (`ERR_AND_FGS_TIMEOUT`, `stopServer <= 2 s`, liberación de locks, `stopSelf`), notificación denegada (`ERR_AND_NOTIFICATION_DENIED`), carga temprana sin inicializar y cierre de PFD en error.
- `BatteryOptimizationAuditorTest.kt`: `isIgnoringBatteryOptimizations() == false` → `ERR_AND_BATTERY_RESTRICTED`, Intent primario y fallback.
- `WifiNetworkMonitorTest.kt`: filtrado de loopback y `169.254.x.x` (`isLinkLocalAddress`), actualización de URL sin reiniciar listener, `onLost` de otro handle ignorado, `onLost` del `activeNetwork` → `ERR_NET_WIFI_DROPPED`.
- `SafDocumentHelperTest.kt`: `WARN_SAF_NON_PERSISTABLE`, `ERR_SAF_PERMISSION_REVOKED`, `ERR_SAF_OPEN_FAILED`, cierre garantizado del PFD original y paso de `subFd = -1`.
- `TelemetryPollerTest.kt`: intervalo `250–500 ms`, pausa estricta en `onStop()`, reanudación en `onStart()` y avance monotónico de `sinceSeq`.
- `LanStreamBridgeTest.kt`: `nativeInit` único, delegación de las `7` funciones JNI y chequeo estático de que `MainActivity.kt` / capa UI no llama `System.loadLibrary`.

## 9. Defecto Latente Registrado (Fuera de Alcance)

- `rust/src/saf_io.rs:336` presenta un fallo intermitente cuando `cargo test --lib` corre en paralelo (pasa con `--test-threads=1`). No se modifica `rust/` en este incremento.
