Feature: Motor nativo Rust HTTP/1.1 y MP4 sin transcodificación
  Como servidor LAN embebido en el Proceso :server de Vid2Local
  Quiero servir archivos MP4 por HTTP/1.1 RFC 9110 sobre un Descriptor SAF con lectura pread64
  Para que navegadores legacy de Smart TV reproduzcan 1080p sin transcodificar con errores ERR_* deterministas

  Rule: Respuestas HTTP/1.1 RFC 9110, bootstrap sin CORS y frontera moov-mdat

    Background:
      Given el motor liblanstream está inicializado con buffer circular de 500 eventos
      And el pool pread64 dispone de 12 slots de 256 KB
      And el servidor HTTP/1.1 escucha en un puerto libre del rango configurado

    @sc-rust-http-mp4-engine-01
    Scenario: Raíz HTML con sesión inyectada sin caché ni endpoint /api/session
      Given el motor está en estado "Empty" sin película cargada
      When el Smart TV envía una solicitud GET a "/"
      Then la respuesta es 200 OK con tipo "text/html; charset=utf-8"
      And incluye cabecera "Cache-Control: no-store, no-cache, must-revalidate"
      And incluye cabecera "Pragma: no-cache"
      And el marcador "/*__VID2LOCAL_SESSION_JSON__*/null" contiene un SessionDto "Empty" escapado
      And una solicitud GET a "/api/session" responde 404 Not Found

    @sc-rust-http-mp4-engine-02
    Scenario: HEAD con Range e If-Range fuerte responde 206 sin leer mdat
      Given una sesión activa en modo "direct_mp4" con un MP4 Fast-Start válido
      When el cliente envía HEAD con Range "bytes=0-1023" usando If-Range con el ETag fuerte
      Then la respuesta es 206 Partial Content con cabecera "Content-Length: 1024"
      And la cabecera Content-Range cubre "bytes 0-1023" sin leer bytes de mdat
      And el semáforo multimedia mantiene sus 8 permisos libres
      And el pool pread64 mantiene sus 12 slots libres

    @sc-rust-http-mp4-engine-03
    Scenario: HEAD con Range e If-Range débil responde 200 completo sin ocupar recursos
      Given una sesión activa en modo "direct_mp4" con un MP4 Fast-Start válido
      When el cliente envía HEAD con Range "bytes=0-1023" usando un If-Range débil
      Then la respuesta es 200 OK con Content-Length igual a virtual_len
      And el semáforo multimedia mantiene sus 8 permisos libres
      And el pool pread64 mantiene sus 12 slots libres

    @sc-rust-http-mp4-engine-04
    Scenario: GET con Range inválido entrega 200 completo sin filtrar moov original
      Given una sesión activa en modo "virtual_faststart_mp4" con moov posterior a mdat
      When el cliente envía GET con un encabezado Range inválido
      Then la respuesta es 200 OK entregando virtual_len bytes sin filtrar moov original
      And la respuesta sobre "/media/*" no aplica compresión

    @sc-rust-http-mp4-engine-05
    Scenario: GET con más de 16 sub-rangos no fusionables responde 200 completo
      Given una sesión activa en modo "virtual_faststart_mp4" con moov posterior a mdat
      When el cliente envía GET con más de 16 sub-rangos no fusionables
      Then la respuesta es 200 OK entregando virtual_len bytes sin filtrar moov original
      And la respuesta sobre "/media/*" no aplica compresión

    @sc-rust-http-mp4-engine-06
    Scenario: GET con Range simple responde 206 sin compresión
      Given una sesión activa en modo "virtual_faststart_mp4" con moov posterior a mdat
      When el cliente envía GET con Range simple "bytes=0-2047"
      Then la respuesta es 206 Partial Content con longitud exacta "2048"
      And la respuesta sobre "/media/*" no aplica compresión

    @sc-rust-http-mp4-engine-07
    Scenario: GET con sub-rangos que colapsan en múltiples rangos disjuntos responde multipart/byteranges
      Given una sesión activa en modo "virtual_faststart_mp4" con moov posterior a mdat
      When el cliente envía más de 16 sub-rangos que tras fusionar adyacentes dejan de 2 a 16 rangos disjuntos
      Then la respuesta es 206 Partial Content con tipo "multipart/byteranges"
      And la respuesta sobre "/media/*" no aplica compresión

    @sc-rust-http-mp4-engine-08
    Scenario: Range insatisfacible devuelve 416 con bytes */virtual_len
      Given una sesión activa con longitud virtual conocida
      When el cliente solicita GET con Range fuera de virtual_len
      Then la respuesta es 416 Range Not Satisfiable con "Content-Range: bytes */<virtual_len>"

    @sc-rust-http-mp4-engine-09
    Scenario: Descarga de sesión activa invalida el session_id previo con 410 Gone
      Given una sesión activa con longitud virtual conocida
      When se ejecuta nativeUnloadMedia sobre la sesión activa
      Then la solicitud al "<sid>" anterior responde 410 Gone

    @sc-rust-http-mp4-engine-10
    Scenario: Reemplazo por una nueva sesión invalida el session_id previo con 410 Gone
      Given una sesión activa con longitud virtual conocida
      When una nueva sesión reemplaza a una sesión previa activa
      Then la solicitud al "<sid>" anterior responde 410 Gone

  Rule: Virtual Fast-Start MP4, promoción co64 y priorización multipista

    Background:
      Given el motor liblanstream está inicializado con buffer circular de 500 eventos
      And el pool pread64 dispone de 12 slots de 256 KB

    @sc-rust-http-mp4-engine-11
    Scenario: Promoción en cascada de stco a co64 mayor a 4 GB con mdat de 64 bits
      Given un MP4 no Fast-Start con más de 2 pistas cuyo mdat usa cabecera de 64 bits
      And el desplazamiento proyectado supera u32::MAX
      When el motor construye el layout de Virtual Fast-Start MP4 en RAM
      Then promueve las tablas stco a co64 convergiendo en hasta T más 1 iteraciones (T igual al número de pistas)
      And el átomo moov expandido permanece dentro de 32 MB
      And la RAM asignada al pool pread64 no supera 4 MB

    @sc-rust-http-mp4-engine-12
    Scenario: Priorización de pista secundaria AAC-LC o MP3 sobre pista principal incompatible
      Given un MP4 Fast-Start cuya pista de audio principal es AC-3
      And el mismo archivo incluye una pista secundaria AAC-LC compatible
      When el motor carga el archivo para reproducción LAN
      Then selecciona el modo "virtual_faststart_mp4" omitiendo la pista incompatible
      And informa la pista secundaria AAC-LC en el resumen de códecs

    @sc-rust-http-mp4-engine-13
    Scenario Outline: Rechazo determinista de contenedores MP4 no soportados
      Given un archivo MP4 inválido de tipo "<caso>"
      When se intenta cargar el Descriptor SAF en el motor
      Then la carga falla con código "ERR_MEDIA_CONTAINER_UNSUPPORTED" sin panic

      Examples:
        | caso             |
        | fragmentado moof |
        | múltiples mdat   |
        | sin pista video  |

  Rule: Concurrencia máxima, telemetría acotada y negociación CAPABILITY_PROBE

    Background:
      Given el motor liblanstream está inicializado con buffer circular de 500 eventos
      And el servidor HTTP/1.1 escucha en un puerto libre del rango configurado

    @sc-rust-http-mp4-engine-14
    Scenario: Novena descarga GET recibe 503 sin bloquear raíz, HEAD ni telemetría
      Given una sesión activa con 8 descargas GET abiertas en "/media/<sid>/video.mp4"
      When llega una novena solicitud GET a "/media/<sid>/video.mp4"
      Then responde 503 Service Unavailable con cabecera "Retry-After: 1"
      And registra el código diagnóstico "ERR_HTTP_MAX_CONNS"
      And una solicitud GET a "/" responde 200 OK
      And una solicitud HEAD a "/media/<sid>/video.mp4" responde sin bloquearse
      And una solicitud POST a "/api/telemetry" con evento regular responde 204 No Content

    @sc-rust-http-mp4-engine-15
    Scenario: Rechazo de telemetría chunked mayor a 16 KB
      Given el motor está en estado "Empty" sin película cargada
      When el cliente envía POST chunked a "/api/telemetry" con cuerpo mayor a 16 KB
      Then la respuesta es 413 Payload Too Large sin agotar memoria

    @sc-rust-http-mp4-engine-16
    Scenario: CAPABILITY_PROBE con AC-3 único bloquea media con 415
      Given una sesión cargada en "LoadedProvisional" con audio AC-3 único
      And las advertencias incluyen "WARN_PENDING_CAPABILITY_PROBE"
      When el primer navegador envía CAPABILITY_PROBE con ac3 ""
      Then responde 200 OK con SessionDto en estado "Negotiated"
      And el SessionDto informa error "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED"
      And un GET posterior a "/media/<sid>/video.mp4" responde 415 Unsupported Media Type

    @sc-rust-http-mp4-engine-17
    Scenario: Segundo navegador distinto no sobrescribe el veredicto Negotiated fijado
      Given una sesión en estado "Negotiated" fijada por el primer navegador con "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED"
      When un segundo navegador distinto envía CAPABILITY_PROBE con ac3 "probably"
      Then el veredicto de la sesión permanece fijado con "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED"

  Rule: Resiliencia ante cortes de socket, cierre acotado y agotamiento de puertos

    Background:
      Given el motor liblanstream está inicializado con buffer circular de 500 eventos
      And el servidor HTTP/1.1 escucha en un puerto libre del rango configurado

    @sc-rust-http-mp4-engine-18
    Scenario: Corte abrupto libera el slot de inmediato y registra CLIENT_SEEK_ABORT
      Given una descarga GET activa reteniendo un slot de 256 KB
      When el cliente provoca un corte abrupto EPIPE sobre el socket
      Then el motor registra nivel DEBUG con código "CLIENT_SEEK_ABORT"
      And libera inmediatamente el slot de 256 KB del pool pread64
      And libera inmediatamente el permiso del semáforo multimedia

    @sc-rust-http-mp4-engine-19
    Scenario: nativeStopServer descarga la sesión y finaliza en hasta 2 segundos
      Given el servidor atiende una sesión cargada con un cliente colgado sin leer
      When se invoca nativeStopServer
      Then el estado de la sesión cambia a "Empty"
      And el cierre del listener finaliza en un plazo máximo de 2 segundos
      And el código de retorno de nativeStopServer es válido

    @sc-rust-http-mp4-engine-20
    Scenario: nativeStartServer informa ERR_HTTP_PORT_EXHAUSTED si el rango está ocupado
      Given todos los puertos de un rango de prueba están ocupados en "0.0.0.0"
      When se invoca nativeStartServer sobre ese rango ocupado
      Then retorna JSON con error "ERR_HTTP_PORT_EXHAUSTED"

  Rule: Validación SAF, frontera sin transcodificación y ring buffer de 500 eventos

    Background:
      Given el motor liblanstream está inicializado con buffer circular de 500 eventos
      And una sesión válida permanece activa en el motor

    @sc-rust-http-mp4-engine-21
    Scenario Outline: Descriptores SAF inválidos fallan sin fuga ni double-close
      When se invoca nativeLoadMedia con descriptor inválido "<caso>"
      Then la carga falla con código "ERR_SAF_FD_NOT_REGULAR"
      And la sesión activa previa permanece intacta

      Examples:
        | caso                     |
        | videoFd -1 con subFd >=0 |
        | subFd igual a videoFd    |
        | pipe no regular          |
        | archivo de cero bytes    |

    @sc-rust-http-mp4-engine-22
    Scenario: subFd válido se adopta y cierra sin advertencia WARN_SUB_IGNORED_IN_ACTIVE
      When se invoca nativeLoadMedia con videoFd válido junto a un subFd distinto válido
      Then la carga reemplaza con éxito la sesión activa
      And el subFd adoptado queda cerrado
      And no registra la advertencia "WARN_SUB_IGNORED_IN_ACTIVE"

    @sc-rust-http-mp4-engine-23
    Scenario Outline: Códecs prohibidos o moov excesivo abortan preservando la sesión previa
      When se intenta cargar un MP4 con defecto "<defecto>"
      Then la carga falla con código "<codigo>" sin panic
      And la sesión activa previa permanece intacta

      Examples:
        | defecto        | codigo                            |
        | H.264 Hi10P    | ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED |
        | perfil 4:2:2   | ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED |
        | perfil 4:4:4   | ERR_MEDIA_VIDEO_CODEC_UNSUPPORTED |
        | audio HE-AAC   | ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED |
        | audio Opus     | ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED |
        | moov > 32 MB   | ERR_MEDIA_MP4_MOOV_TOO_LARGE      |

    @sc-rust-http-mp4-engine-24
    Scenario: Ring buffer de 500 eventos reporta oldest_seq y dropped_count
      When se registran 525 eventos de motor junto a capa Android
      And se consulta nativePollTelemetrySnapshot con sinceSeq 0
      Then el snapshot contiene exactamente los 500 eventos más recientes
      And informa oldest_seq igual a 26
      And informa dropped_count igual a 25
