Feature: Cliente web legacy autocontenido para navegadores Smart TV
  Como espectador usando el navegador legacy de un Smart TV en la LAN
  Quiero abrir "/" con un único documento HTML5, CSS2.1 y ES5 controlable por D-Pad o Pointer
  Para reproducir video en un solo gesto con CAPABILITY_PROBE, watchdog de 3 s y panel ERR_*

  Rule: Autocontención HTML5, CSS2.1, ES5 estricto y 3 bloques script separados

    @sc-legacy-tv-web-client-01
    Scenario: Documento único autocontenido sin dependencias externas ni atributos CORS
      Given el documento "web/index.html" compilado por Vid2Local
      When se inspeccionan los recursos y atributos del documento HTML
      Then no contiene referencias a scripts, hojas de estilo ni fuentes externas ni CDN
      And los elementos de video y track omiten el atributo "crossorigin"
      And el contenedor "#player-stage" usa fondo "#000000" con "overflow: hidden"
      And los botones de control usan "display: inline-block", tipografía mínima de 24px y foco "3px solid #FFD600"

    @sc-legacy-tv-web-client-02
    Scenario: Cumplimiento estricto de CSS2.1 y JavaScript ES5 en 3 bloques script
      Given el documento "web/index.html" antes de la sustitución server-side
      When se ejecuta el análisis estático ES5 y CSS2.1 sobre el archivo
      Then no contiene CSS Grid, variables CSS, "gap" ni "aspect-ratio"
      And contiene exactamente 3 bloques script separados en el orden especificado
      And el bloque script 1 registra "window.onerror" con guarda anti-bucle
      And el bloque script 2 declara exactamente "var __VID2LOCAL__ = /*__VID2LOCAL_SESSION_JSON__*/null;"
      And el bloque script 3 inicia con "use strict" sin sintaxis ES6+ prohibida y parsea como ES5

    @sc-legacy-tv-web-client-03
    Scenario: Embebido en liblanstream e inyección escapada del SessionDto en la raíz
      Given el binario Rust compilado con "web/index.html" presente en el repositorio
      When el navegador solicita la ruta raíz con una sesión cuyo detalle contiene caracteres HTML especiales
      Then el HTML embebido coincide byte a byte con "web/index.html"
      And el marcador se reemplaza por un SessionDto con "<", ">", U+2028 y U+2029 escapados
      And se conservan los 3 bloques script y las cabeceras "no-store" y "Pragma: no-cache"

  Rule: Gesto único, pantalla completa en #player-stage y navegación D-Pad o Pointer

    @sc-legacy-tv-web-client-04
    Scenario: Pantalla inicial en estado Empty recarga al pulsar OK
      Given el cliente web inicia con "window.__VID2LOCAL__" en estado "Empty"
      When el usuario presiona la tecla OK con código 13
      Then la interfaz muestra "Sin película cargada en el teléfono — pulsá OK para reintentar"
      And invoca la recarga de la página para obtener la sesión actualizada del servidor

    @sc-legacy-tv-web-client-05
    Scenario: Gesto único OK con película lista inicia reproducción y fullscreen sobre #player-stage
      Given el cliente web inicia en estado "initial" con una sesión lista para reproducir
      When el usuario confirma con OK código 13 o onclick sobre el botón central preenfocado
      Then invoca "video.play()" de forma defensiva compatible con ES5 y Promise
      And solicita pantalla completa sobre "#player-stage" probando prefijos estándar, webkit, moz y ms
      And pasa al estado modal "playing_hidden_bar"

    @sc-legacy-tv-web-client-06
    Scenario: Prevención de scroll y navegación por defecto en teclas críticas del control remoto
      Given el cliente web está cargado en el navegador del Smart TV
      When se reciben eventos keydown con códigos 8, 461, 32, 37, 38, 39 y 40
      Then el manejador invoca "preventDefault()" para cada una de esas teclas

    @sc-legacy-tv-web-client-07
    Scenario Outline: Mapeo dedicado de reproducción, pausa, saltos y parada
      Given el cliente web está en estado "<estado_inicial>" con una película activa
      When el usuario pulsa la tecla de control remoto con código <codigo>
      Then el reproductor ejecuta la acción observable "<accion>"

      Examples:
        | estado_inicial     | codigo | accion                                          |
        | playing_hidden_bar | 415    | iniciar reproducción si estaba pausado          |
        | playing_hidden_bar | 19     | pausar la reproducción                          |
        | playing_hidden_bar | 10252  | alternar reproducción y pausa                   |
        | playing_hidden_bar | 32     | alternar reproducción y pausa                   |
        | playing_hidden_bar | 37     | retroceder 10 segundos                          |
        | playing_hidden_bar | 39     | avanzar 10 segundos                             |
        | playing_hidden_bar | 412    | retroceder 30 segundos                          |
        | playing_hidden_bar | 417    | avanzar 30 segundos                             |
        | playing_hidden_bar | 413    | pausar, volver al segundo 0 y pasar a "initial" |
        | playing_hidden_bar | 38     | mostrar controles y pasar a "controls_visible"  |
        | playing_hidden_bar | 40     | mostrar controles y pasar a "controls_visible"  |

    @sc-legacy-tv-web-client-08
    Scenario: Tecla Back cierra panel diagnóstico, oculta controles o sale de pantalla completa
      Given el cliente web tiene el panel diagnóstico abierto sobre controles activos
      When el usuario presiona la tecla Back con código 461, Escape 27 o Backspace 8
      Then la primera pulsación cierra el panel diagnóstico
      And una pulsación sobre "controls_visible" oculta la barra hacia "playing_hidden_bar"
      And una pulsación en pantalla completa invoca la salida de pantalla completa

    @sc-legacy-tv-web-client-09
    Scenario: Tecla Amarilla muestra aviso inocuo en Active Increment sin abrir error
      Given el cliente web reproduce una sesión en Active Increment
      When el usuario pulsa la tecla Amarilla con código 405
      Then muestra el aviso inocuo "Subtítulos disponibles en Next Increment"
      And mantiene cerrado el panel diagnóstico de errores

    @sc-legacy-tv-web-client-10
    Scenario: Teclas Azul e Info alternan el panel diagnóstico con el SessionDto vigente
      Given el cliente web recibió una actualización de sesión desde "CAPABILITY_PROBE"
      When el usuario pulsa la tecla Azul 406 o Info 457
      Then abre el panel diagnóstico con estado, modo, advertencias y session_id vigentes
      And una segunda pulsación cierra el panel diagnóstico

    @sc-legacy-tv-web-client-11
    Scenario: Rechazo AbortError en video.play() se ignora sin abrir error
      Given el cliente web inicia la reproducción mediante "video.play()"
      When la promesa devuelta se rechaza con nombre "AbortError"
      Then no registra "ERR_TV_MEDIA_ERROR" ni abre el panel diagnóstico

    @sc-legacy-tv-web-client-12
    Scenario: Rechazo distinto de AbortError en video.play() dispara ERR_TV_MEDIA_ERROR
      Given el cliente web inicia la reproducción mediante "video.play()"
      When la promesa devuelta se rechaza con un error distinto de "AbortError"
      Then envía telemetría "ERR_TV_MEDIA_ERROR" y abre el panel diagnóstico

  Rule: Telemetría CAPABILITY_PROBE, errores MediaError y resiliencia de red

    @sc-legacy-tv-web-client-13
    Scenario: window.onload envía CAPABILITY_PROBE con 10 claves canPlay y aplica respuesta 200 OK
      Given el cliente web carga con una sesión en estado "LoadedProvisional"
      When se dispara "window.onload" en el navegador del Smart TV
      Then envía un POST XHR a "/api/telemetry" con "CAPABILITY_PROBE", "ua", "viewport", "apis" y 10 claves "canPlay"
      And protege "xhr.timeout = 5000" en try/catch con respaldo "setTimeout" y "xhr.abort()"
      And al recibir 200 OK con un "SessionDto" con error abre el panel diagnóstico sin reproducir

    @sc-legacy-tv-web-client-14
    Scenario: window.onerror reporta ERR_TV_JS_RUNTIME con guarda anti-bucle
      Given el cliente web ejecutó el bloque script 1 en el navegador
      When ocurre una excepción de tiempo de ejecución capturada por "window.onerror"
      Then envía un evento "ERR_TV_JS_RUNTIME" a "/api/telemetry" y muestra el panel diagnóstico
      And si el envío XHR vuelve a fallar no entra en un bucle infinito de reportes

    @sc-legacy-tv-web-client-15
    Scenario Outline: video.onerror envía ERR_TV_MEDIA_ERROR con metadatos del elemento video
      Given el reproductor HTML5 está vinculado a una sesión activa
      When el elemento de video dispara "onerror" con MediaError code <codigo_media>
      Then envía "ERR_TV_MEDIA_ERROR" con error_code <codigo_media>, network_state, ready_state, current_time y message
      And abre el panel diagnóstico visible con código "ERR_TV_MEDIA_ERROR"

      Examples:
        | codigo_media |
        | 1            |
        | 2            |
        | 3            |
        | 4            |

    @sc-legacy-tv-web-client-16
    Scenario: Watchdog de 3 segundos dispara ERR_TV_BLACK_SCREEN_NO_VIDEO si no hay imagen
      Given el reproductor disparó "playing" en "currentTime" igual a 1.0 con "videoWidth" igual a 0
      When transcurren 3000 milisegundos con el video sin pausar y el tiempo avanzando a 2.5
      Then envía telemetría "ERR_TV_BLACK_SCREEN_NO_VIDEO"
      And abre el panel diagnóstico de alto contraste con "ERR_TV_BLACK_SCREEN_NO_VIDEO"

    @sc-legacy-tv-web-client-17
    Scenario Outline: Watchdog de 3 segundos se cancela o reinicia ante cambios de estado
      Given el reproductor armó el watchdog tras disparar "playing" con "videoWidth" igual a 0
      When ocurre el evento "<evento>" antes de cumplirse 3000 milisegundos
      Then el timer previo del watchdog queda cancelado
      And no se emite "ERR_TV_BLACK_SCREEN_NO_VIDEO" si no vence un nuevo ciclo válido

      Examples:
        | evento   |
        | pause    |
        | ended    |
        | emptied  |
        | seeking  |
        | error    |
        | playing  |

    @sc-legacy-tv-web-client-18
    Scenario: Detector ERR_NET_THROUGHPUT_STALL dispara por ráfaga en 30 s respetando debounce de 1000 ms
      Given el reproductor está activo y aún no emitió alerta de stall
      When ocurren 3 eventos "waiting" o "stalled" dentro de una ventana deslizante de 30 segundos
      Then emite "ERR_NET_THROUGHPUT_STALL" a "/api/telemetry" y muestra alerta de red
      And si un cuarto evento ocurre dentro de los 1000 milisegundos siguientes no duplica la emisión

    @sc-legacy-tv-web-client-19
    Scenario: Detector ERR_NET_THROUGHPUT_STALL dispara tras 2500 ms de espera continua
      Given el reproductor está sin pausar y entra en evento "waiting"
      When permanece esperando durante 2500 milisegundos continuos
      Then emite "ERR_NET_THROUGHPUT_STALL" a "/api/telemetry" y muestra alerta de red
      And tras reproducción estable posterior se reinicia la ventana deslizante de 30 segundos
