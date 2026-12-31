Feature: Pipeline dual de subtítulos con normalización UTF-8 y renderizado ES5
  Como usuario reproduciendo una película en un Smart TV legacy con subtítulos externos o embebidos
  Quiero normalizar subtítulos en Rust a UTF-8 sin BOM y entregarlos en modo dual Overlay ES5 y fallback <track> WebVTT
  Para visualizar subtítulos legibles, sincronizados y seguros sin transcodificación ni OCR

  Rule: Normalización de subtítulos externos con BOM, UTF-32 manual y detección por bytes mágicos
    Background:
      Given el motor de subtítulos está inicializado con techo de 10 MB

    @sc-subtitles-dual-pipeline-01
    Scenario Outline: Subtítulo SRT o WebVTT con BOM o UTF-32 se normaliza a UTF-8 sin BOM
      When se normaliza un subtítulo válido en codificación "<codificacion>"
      Then la salida JSON y WebVTT no contiene BOM UTF-8
      And el primer cue conserva el texto esperado en UTF-8

      Examples:
        | codificacion |
        | UTF-8-BOM    |
        | UTF-16LE-BOM |
        | UTF-16BE-BOM |
        | UTF-32LE-BOM |
        | UTF-32BE-BOM |

    @sc-subtitles-dual-pipeline-02
    Scenario: Codificación legacy sin BOM emite ERR_SUB_ENCODING_FALLBACK y continúa
      When se normaliza un subtítulo Windows-1252 sin BOM con caracteres acentuados
      Then el subtítulo produce cues válidos en UTF-8 sin BOM
      And se registra la advertencia "ERR_SUB_ENCODING_FALLBACK"

    @sc-subtitles-dual-pipeline-03
    Scenario: Archivo ASS o SSA remueve etiquetas de estilo y convierte saltos de línea
      When se normaliza un subtítulo ASS con etiquetas de estilo y salto literal "\N"
      Then el texto del cue no contiene llaves de estilo
      And el cue conserva el salto de línea normalizado

    @sc-subtitles-dual-pipeline-04
    Scenario Outline: Subtítulo MicroDVD resuelve FPS según precedencia cabecera, CBR o fallback
      When se normaliza un subtítulo MicroDVD "<caso>"
      Then las marcas temporales usan el FPS "<fps_esperado>"
      And la emisión de "WARN_SUB_MICRODVD_FPS_FALLBACK" es "<espera_warn>"

      Examples:
        | caso                        | fps_esperado | espera_warn |
        | con cabecera 25 fps         | 25.000       | no          |
        | sin cabecera con video CBR  | 29.970       | no          |
        | sin cabecera y video VFR    | 23.976       | si          |

    @sc-subtitles-dual-pipeline-05
    Scenario Outline: Detección por bytes mágicos distingue MicroDVD texto de VobSub o PGS bitmap
      When se evalúa un archivo de subtítulo con contenido "<firma>"
      Then el resultado para la pista de subtítulos es "<resultado>"

      Examples:
        | firma                    | resultado                         |
        | MicroDVD texto {1}{1}25  | cues válidos                      |
        | VobSub bitmap .sub       | ERR_SUB_IMAGE_FORMAT_UNSUPPORTED  |
        | PGS bitmap               | ERR_SUB_IMAGE_FORMAT_UNSUPPORTED  |

    @sc-subtitles-dual-pipeline-06
    Scenario Outline: Límites y parseo vacío deshabilitan subtítulos manteniendo el video reproducible
      When se carga un video MP4 válido junto a un subtítulo "<defecto>"
      Then la sesión de video permanece activa y reproducible
      And se registra el diagnóstico "<codigo>"
      And subs_json_url y subs_vtt_url quedan en null

      Examples:
        | defecto           | codigo                |
        | mayor a 10 MB     | ERR_SUB_TOO_LARGE     |
        | sin cues válidos  | ERR_SUB_PARSE_EMPTY   |

  Rule: Precedencia de subtítulos externos sobre pistas embebidas MP4 tx3g y entrega HTTP sin bloqueo
    Background:
      Given el servidor HTTP/1.1 está activo para sesiones multimedia

    @sc-subtitles-dual-pipeline-07
    Scenario: Subtítulo externo prevalece sobre pista embebida MP4 tx3g sin emitir WARN_SUB_IGNORED_IN_ACTIVE
      When se carga un MP4 con pista tx3g y un subtítulo externo SRT válido
      Then la sesión expone el contenido del subtítulo externo en "/media/<sid>/subs.json"
      And no se emite la advertencia "WARN_SUB_IGNORED_IN_ACTIVE"

    @sc-subtitles-dual-pipeline-08
    Scenario: Sin subtítulo externo se prioriza pista embebida MP4 tx3g en español sobre otra pista compatible
      When se carga un MP4 con pista tx3g "eng" y pista tx3g "spa" sin subtítulo externo
      Then la sesión selecciona automáticamente la pista "spa"
      And expone "/media/<sid>/subs.json" y "/media/<sid>/subs.vtt"

    @sc-subtitles-dual-pipeline-09
    Scenario: Endpoints subs.json y subs.vtt responden en UTF-8 sin BOM y aplican offset_ms
      Given una sesión activa con subtítulos válidos cargados
      When se solicita GET "/media/<sid>/subs.json" y GET "/media/<sid>/subs.vtt?offset_ms=500"
      Then subs.json responde HTTP 200 con Content-Type "application/json; charset=utf-8"
      And subs.vtt responde HTTP 200 iniciando con "WEBVTT\n\n" y marcas desplazadas 500 ms

    @sc-subtitles-dual-pipeline-10
    Scenario: Sesión inexistente o expirada responde 410 Gone en rutas de subtítulos
      When se solicita GET "/media/sid-obsoleto/subs.json"
      Then la respuesta es HTTP 410 Gone

  Rule: Renderizado dual ES5 seguro, menú tecla Amarilla 405 y fallback <track>
    Background:
      Given el cliente web ES5 está cargado en el navegador del Smart TV con subtítulos activos

    @sc-subtitles-dual-pipeline-11
    Scenario: Overlay DOM ES5 renderiza texto vía textContent sin ejecutar HTML inyectado
      When el subtítulo contiene etiquetas "<i>Hola</i><script>alert(1)</script>"
      Then el Overlay DOM ES5 muestra el texto escapado sin crear nodos script

    @sc-subtitles-dual-pipeline-12
    Scenario: Búsqueda binaria O(log N) muestra cues solapados y mantiene sincronía en fullscreen de #player-stage
      When el tiempo de reproducción coincide con dos cues solapados en fullscreen sobre "#player-stage"
      Then el Overlay DOM ES5 permanece visible con ambos cues activos

    @sc-subtitles-dual-pipeline-13
    Scenario: Tecla Amarilla 405 alterna menú D-Pad para modo, tamaño S-M-L y desfase ±0.5 s
      When el usuario presiona la tecla Amarilla 405 y ajusta desfase y tamaño
      Then el menú D-Pad actualiza tamaño y desfase en Overlay o recarga subs.vtt con offset_ms

    @sc-subtitles-dual-pipeline-14
    Scenario: Fallback a <track> oculta #sub-overlay y revierte emitiendo ERR_SUB_TRACK_IGNORED_BY_TV si falla
      When el usuario conmuta a modo "<track>" en un navegador sin soporte funcional de textTracks
      Then el cliente revierte a "#sub-overlay" para evitar pérdida de subtítulos
      And envía "ERR_SUB_TRACK_IGNORED_BY_TV" por POST "/api/telemetry"

  Rule: Selector SAF opcional de subtítulos en Android sin fugas de descriptores
    @sc-subtitles-dual-pipeline-15
    Scenario: Servicio Android transfiere subFd opcional vía AIDL y cierra PFD ante fallo previo a detachFd
      When la UI Android selecciona un video y un subtítulo opcional mediante SAF
      Then ILanStreamService transfiere ambos descriptores hacia liblanstream
      And ante un motor no inicializado ambos ParcelFileDescriptor se cierran sin fuga
