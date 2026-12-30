Feature: Supervivencia del servidor Android en proceso aislado y transferencia SAF
  Como usuario ejecutando Vid2Local en un Samsung Galaxy A53 5G con Android 13 a 16
  Quiero aislar el servidor nativo en el proceso ":server" con locks acotados, monitor Wi-Fi y SAF detachFd
  Para transmitir video en LAN de forma estable con la pantalla apagada y diagnósticos visibles en la UI

  Rule: Manifiesto, permisos exactos y política de red saliente

    @sc-android-server-survival-saf-01
    Scenario: Manifiesto declara exactamente 10 permisos requeridos y cero prohibidos
      Given el archivo "android/app/src/main/AndroidManifest.xml" del proyecto Vid2Local
      When se inspecciona la configuración declarada del manifiesto
      Then declara exactamente los 10 permisos requeridos incluyendo "REQUEST_IGNORE_BATTERY_OPTIMIZATIONS"
      And no declara "MANAGE_EXTERNAL_STORAGE" ni receptores "BOOT_COMPLETED"
      And "LanStreamService" declara proceso ":server" con "exported=false"
      And "LanStreamService" declara tipo "connectedDevice"
      And no declara tipos de ForegroundService "dataSync", "mediaProcessing" ni "shortService"
      And "minSdk" es 33 con "compileSdk" mínimo 35

    @sc-android-server-survival-saf-02
    Scenario: Configuración de seguridad de red bloquea HTTP saliente sin afectar el servidor LAN
      Given el archivo "android/app/src/main/res/xml/network_security_config.xml"
      When se inspecciona la política base de tráfico en texto plano
      Then establece "cleartextTrafficPermitted=false" en "base-config"
      And el proceso UI no carga la biblioteca nativa "liblanstream.so"

  Rule: Ciclo de vida ForegroundService y supervivencia en One UI

    @sc-android-server-survival-saf-03
    Scenario: Arranque exclusivo desde Activity visible y notificación persistente protegida
      Given el usuario inicia "LanStreamService" desde "MainActivity" visible
      When se crea la notificación "ongoing" del servicio
      Then utiliza "PendingIntent.FLAG_IMMUTABLE" en el "deleteIntent"
      And registra el receptor de re-publicación con "RECEIVER_NOT_EXPORTED"
      And si "POST_NOTIFICATIONS" fue denegado emite "ERR_AND_NOTIFICATION_DENIED"

    @sc-android-server-survival-saf-04
    Scenario: Manejo defensivo de Service.onTimeout en Android 15 o superior
      Given "LanStreamService" está activo con locks adquiridos en API 35+
      When el sistema invoca "Service.onTimeout"
      Then registra "ERR_AND_FGS_TIMEOUT" en la telemetría
      And invoca "nativeStopServer" para detener sockets con deadline máximo de 2 s
      And libera el lock de CPU "PARTIAL_WAKE_LOCK"
      And suelta el WifiLock "WIFI_MODE_FULL_LOW_LATENCY"
      And ejecuta "stopSelf"

    @sc-android-server-survival-saf-05
    Scenario: Gestión acotada de PARTIAL_WAKE_LOCK con lease de 30 min y loop de 60 s
      Given "WakeAndWifiLockManager" configura "PARTIAL_WAKE_LOCK" con "setReferenceCounted(false)"
      When se ejecuta "loadMedia" desde el servicio
      Then adquiere inmediatamente el "PARTIAL_WAKE_LOCK" con lease de 30 min
      And renueva el lock en el loop de 60 s si hubo actividad HTTP en los últimos 5 min
      And libera el lock automáticamente tras 15 min sin actividad HTTP
      And lo re-adquiere en el siguiente tick de 60 s si reaparece actividad HTTP reciente

    @sc-android-server-survival-saf-06
    Scenario: WifiLock de baja latencia y liberación total en onDestroy
      Given "LanStreamService" inicia con el servidor activo
      When el servicio entra en "onDestroy"
      Then utiliza "WIFI_MODE_FULL_LOW_LATENCY"
      And nunca utiliza "WIFI_MODE_FULL_HIGH_PERF"
      And libera "PARTIAL_WAKE_LOCK" de forma idempotente
      And libera el WifiLock de forma idempotente

    @sc-android-server-survival-saf-07
    Scenario: Auditoría de optimización de batería en One UI
      Given "PowerManager.isIgnoringBatteryOptimizations" retorna false al iniciar
      When "BatteryOptimizationAuditor" evalúa el estado energético de la app
      Then registra "ERR_AND_BATTERY_RESTRICTED" en telemetría
      And expone la acción guiada "ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS" con fallback de ajustes

  Rule: Descubrimiento de red LAN IPv4 con ConnectivityManager

    @sc-android-server-survival-saf-08
    Scenario: Filtrado de direcciones IPv4 loopback y link-local en TRANSPORT_WIFI
      Given "WifiNetworkMonitor" recibe "onLinkPropertiesChanged" en la red Wi-Fi activa
      When "LinkProperties" incluye "127.0.0.1", "169.254.10.2", "192.168.1.42"
      Then descarta las direcciones loopback
      And descarta las direcciones link-local
      And actualiza la URL activa a "http://192.168.1.42:8080/"
      And no reinicia el listener en "0.0.0.0:8080" ni usa "getConnectionInfo().getIpAddress()"

    @sc-android-server-survival-saf-09
    Scenario: Evento onLost solo emite ERR_NET_WIFI_DROPPED para la red activa
      Given "WifiNetworkMonitor" rastrea el handle de la red Wi-Fi activa
      When recibe "onLost" de un handle distinto por roaming
      Then ignora el evento conservando la URL activa
      And ante "onLost" del handle activo limpia la URL manteniendo el listener vivo
      And emite "ERR_NET_WIFI_DROPPED" en la telemetría

  Rule: Selector SAF, propiedad de ParcelFileDescriptor e IPC AIDL

    @sc-android-server-survival-saf-10
    Scenario: Contrato AIDL tipado y las 7 funciones JNI de NativeLanStream
      Given la interfaz "ILanStreamService.aidl" con el binding "NativeLanStream"
      When se revisa la superficie IPC hacia ":server"
      Then el transporte IPC usa AIDL tipado transfiriendo "ParcelFileDescriptor"
      And "NativeLanStream" expone exactamente las 7 funciones JNI alineadas a "rust/src/jni_bridge.rs"
      And "LanStreamBridge" inicializa "nativeInit" antes de aceptar llamadas a "detachFd"

    @sc-android-server-survival-saf-11
    Scenario: Cierre garantizado de ParcelFileDescriptor en MainActivity y en retornos tempranos de :server
      Given el usuario selecciona un archivo mediante "ACTION_OPEN_DOCUMENT" con filtro "*/*"
      When "SafDocumentHelper" transfiere el descriptor por AIDL hacia "LanStreamService"
      Then "MainActivity" cierra su "ParcelFileDescriptor" original en bloque seguro tras la transacción Binder
      And en ":server" si "liblanstream.so" no está inicializada se cierra el descriptor sin llamar "detachFd"
      And en "Active Increment" pasa "subFd = -1" hacia "nativeLoadMedia"
      And omite el nombre de subtítulo enviando "subFileName = null"

    @sc-android-server-survival-saf-12
    Scenario: Manejo determinista de errores y advertencias SAF
      Given una operación SAF sobre una URI seleccionada desde el selector del sistema
      When "takePersistableUriPermission" falla con "SecurityException"
      Then emite "WARN_SAF_NON_PERSISTABLE" degradando a permiso temporal de sesión
      And si leer una URI previamente persistida lanza "SecurityException" emite "ERR_SAF_PERMISSION_REVOKED"
      And si "openFileDescriptor" retorna null emite "ERR_SAF_OPEN_FAILED"

    @sc-android-server-survival-saf-13
    Scenario: Polling de telemetría IPC acotado a 250-500 ms y pausado en onStop
      Given "MainActivity" entra en estado visible "STARTED"
      When "TelemetryPoller" inicia el ciclo de consulta "pollTelemetrySnapshot"
      Then consulta en un intervalo entre 250 ms hasta 500 ms
      And avanza "sinceSeq" de forma monotónica en cada snapshot
      And detiene completamente el polling al ejecutarse "onStop"

  Rule: Compilación nativa cargo-ndk arm64-v8a con alineación 16 KB y HTML embebido real

    @sc-android-server-survival-saf-14
    Scenario: Biblioteca liblanstream.so arm64-v8a con alineación 16 KB y web/index.html real
      Given el script "android/scripts/build_native_arm64.sh" ejecutado con NDK junto a "cargo-ndk"
      When se inspecciona "android/app/src/main/jniLibs/arm64-v8a/liblanstream.so"
      Then el binario existe para ABI "arm64-v8a" en perfil release compacto
      And todos los segmentos "PT_LOAD" tienen alineación de página de al menos 16 KB
      And contiene el HTML real de "web/index.html" embebido en compilación
