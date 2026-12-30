# Android / Kotlin Stack Rule — Vid2Local

Aplica a la capa Kotlin / Jetpack Compose y ciclo de vida Android (API 33–36, Samsung Galaxy A53 5G / One UI).

1. **Separación de procesos obligatoria:** Declarar `LanStreamService` en proceso aislado (`android:process=":server"`, `android:exported="false"`, `android:foregroundServiceType="connectedDevice"`). El proceso UI no aloja el servidor HTTP ni el motor multimedia.
2. **Foreground Service válido (Android 13–16):**
   - Declarar `FOREGROUND_SERVICE` y `FOREGROUND_SERVICE_CONNECTED_DEVICE` junto con `CHANGE_WIFI_STATE` / `CHANGE_NETWORK_STATE`.
   - **Prohibido** usar `dataSync`, `mediaProcessing` o `shortService`.
   - Arrancar el servicio únicamente desde una Activity visible por acción directa del usuario (nunca desde `BOOT_COMPLETED` ni segundo plano).
   - Solicitar `POST_NOTIFICATIONS` en tiempo de ejecución; ignorar el descarte por deslizamiento de la notificación y re-publicarla si la sesión sigue activa.
   - Implementar `Service.onTimeout(int, int)` defensivamente cerrando sockets y emitiendo `ERR_AND_FGS_TIMEOUT`.
3. **Locks y supervivencia One UI:**
   - Adquirir `PowerManager.PARTIAL_WAKE_LOCK` (temporizador de seguridad renovable con tráfico HTTP y liberación por inactividad) y `WifiManager.WIFI_MODE_FULL_LOW_LATENCY` (nunca `WIFI_MODE_FULL_HIGH_PERF`). Liberar ambos en `onDestroy()`.
   - Auditar `PowerManager.isIgnoringBatteryOptimizations(packageName)` al iniciar y mostrar acción guiada hacia `ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` / "Sin restricciones" si retorna `false` (`ERR_AND_BATTERY_RESTRICTED`).
4. **Red LAN y SAF:**
   - Descubrir IPv4 local con `ConnectivityManager.NetworkCallback` (`TRANSPORT_WIFI` + `LinkProperties.linkAddresses`), actualizando en `onLinkPropertiesChanged` y emitiendo `ERR_NET_WIFI_DROPPED` en `onLost`. **Prohibido** usar `WifiManager.getConnectionInfo().getIpAddress()`.
   - Habilitar tráfico cleartext en LAN mediante `android:networkSecurityConfig`.
   - Seleccionar archivos con `Intent.ACTION_OPEN_DOCUMENT` (`CATEGORY_OPENABLE`, filtro `*/*`), persistir con `takePersistableUriPermission` y transferir el descriptor en solo lectura con `ParcelFileDescriptor.detachFd()` hacia JNI.
5. **UI e IPC no bloqueante:** Usar Material 3 `Scaffold` (`edge-to-edge` obligatorio desde API 35). Consultar el snapshot JSON de telemetría/logs en Rust cada `250–500 ms` desde Kotlin solo mientras la UI está visible.
