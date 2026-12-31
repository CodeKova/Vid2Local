Feature: Remuxing MKV a Virtual VOD HLS v3 y cascada de fallbacks sin transcodificación
  Como usuario reproduciendo un archivo MKV H.264 en un Smart TV legacy
  Quiero demultiplexar MKV a Virtual VOD HLS v3 MPEG-TS y ofrecer fallbacks direct_mkv y fmp4_progressive
  Para reproducir y hacer seek en TVs antiguos sin transcodificar ni consumir almacenamiento temporal en disco

  Rule: Demux EBML MKV, extracción de subtítulos embebidos y errores deterministas
    Background:
      Given el motor nativo de Vid2Local está inicializado con soporte MKV

    @sc-mkv-virtual-hls-and-fallbacks-01
    Scenario: MKV válido con Cues y CodecPrivate AVCC se carga en modo LoadedProvisional
      When se carga un archivo MKV válido con H.264 8-bit 4:2:0, AAC-LC y tabla Cues
      Then la carga tiene éxito con estado "LoadedProvisional"
      And la sesión expone rutas para "master.m3u8", "video.mkv" y "stream.mp4"

    @sc-mkv-virtual-hls-and-fallbacks-02
    Scenario: MKV sin índice Cues emite ERR_MEDIA_MKV_NO_CUES en warnings sin bloquear fallbacks
      When se carga un archivo MKV válido que carece de índice Cues
      Then la sesión permanece cargada con advertencia "ERR_MEDIA_MKV_NO_CUES" sin poblar error fatal
      And la ruta HLS v3 queda deshabilitada manteniendo disponible el fallback

    @sc-mkv-virtual-hls-and-fallbacks-03
    Scenario: MKV con EBML corrupto o lengthSizeMinusOne inválido aborta con ERR_MEDIA_MKV_PARSE_FAILED
      When se carga un archivo MKV con cabecera EBML truncada o lengthSizeMinusOne igual a 2
      Then la carga falla con código "ERR_MEDIA_MKV_PARSE_FAILED"
      And cualquier sesión previa activa permanece intacta

    @sc-mkv-virtual-hls-and-fallbacks-04
    Scenario: MKV con ContentEncodings header stripping reconstruye NALUs y audio correctamente
      When se carga un archivo MKV que usa header stripping en su pista de video
      Then el demuxer antepone los bytes removidos antes de entregar los slices al muxer MPEG-TS

    @sc-mkv-virtual-hls-and-fallbacks-05
    Scenario Outline: Subtítulos embebidos MKV de texto se extraen y los bitmap se rechazan sin abortar el video
      When se carga un archivo MKV válido con pista de subtítulo embebido "<codec_id>"
      Then la sesión de video permanece activa y reproducible
      And el resultado de subtítulos es "<resultado>"

      Examples:
        | codec_id    | resultado                        |
        | S_TEXT/UTF8 | cues válidos en subs.json        |
        | S_TEXT/ASS  | cues válidos en subs.json        |
        | S_TEXT/SSA  | cues válidos en subs.json        |
        | S_HDMV/PGS  | ERR_SUB_IMAGE_FORMAT_UNSUPPORTED |
        | S_VOBSUB    | ERR_SUB_IMAGE_FORMAT_UNSUPPORTED |

  Rule: Empaquetado MPEG-TS de 188 bytes y Virtual VOD HLS v3 con política de concurrencia
    Background:
      Given el servidor HTTP está iniciado con una sesión MKV válida con Cues

    @sc-mkv-virtual-hls-and-fallbacks-06
    Scenario: Playlist master.m3u8 cumple Virtual VOD HLS v3 sin etiquetas prohibidas
      When el cliente solicita "GET /media/<sid>/master.m3u8"
      Then la respuesta es "200 OK" con Content-Type "application/vnd.apple.mpegurl"
      And incluye "#EXT-X-VERSION:3", "#EXT-X-PLAYLIST-TYPE:VOD", "#EXT-X-TARGETDURATION" y "#EXT-X-ENDLIST"
      And el manifiesto omite "EXT-X-MEDIA" y "EXT-X-INDEPENDENT-SEGMENTS"

    @sc-mkv-virtual-hls-and-fallbacks-07
    Scenario: Segmento seg_0.ts inicia con PAT y PMT e incluye AUD, SPS/PPS, PCR y ADTS
      When el cliente solicita "GET /media/<sid>/seg_0.ts"
      Then la respuesta es "200 OK" con Content-Type "video/mp2t" y longitud múltiplo de 188 bytes
      And contiene PAT 0x0000, PMT 0x1000, video 0x0100 Annex-B con SPS/PPS previo al IDR y audio 0x0101 ADTS

    @sc-mkv-virtual-hls-and-fallbacks-08
    Scenario: Flujo H.264 con B-frames sintetiza DTS monotónico cumpliendo 0 <= DTS <= PTS
      When se remultiplexa un segmento MKV H.264 con cuadros B fuera de orden de presentación
      Then todos los timestamps DTS emitidos en PES son monotónicos no decrecientes
      And cada paquete cumple la invariante 0 menor o igual a DTS menor o igual a PTS

    @sc-mkv-virtual-hls-and-fallbacks-09
    Scenario: MKV multipista con AC-3 y AAC-LC prioriza AAC-LC en PID 0x0101
      When se carga un MKV multipista con pistas de audio AC-3 y AAC-LC
      Then el muxer MPEG-TS selecciona la pista AAC-LC para el PID 0x0101

    @sc-mkv-virtual-hls-and-fallbacks-10
    Scenario: MKV con AC-3 único rechazado por CAPABILITY_PROBE responde 415
      When se carga un MKV cuya única pista es AC-3 y el TV declara canPlay.ac3 vacío
      Then la sesión responde 415 con código "ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED"

    @sc-mkv-virtual-hls-and-fallbacks-11
    Scenario: Semáforo de 2 remuxes concurrentes responde 503 ERR_HTTP_MAX_CONNS sin bloquear media_sem
      When hay 2 remuxes HLS en curso y una tercera petición supera el timeout de cola de 10 s
      Then la tercera petición recibe "503 Service Unavailable" con header "Retry-After: 1"
      And se registra el diagnóstico "ERR_HTTP_MAX_CONNS"

    @sc-mkv-virtual-hls-and-fallbacks-12
    Scenario: Segmento cuyo GOP exige >= 15 MB en RAM responde 413 ERR_MEDIA_MKV_SEGMENT_TOO_LARGE
      When se solicita un segmento TS cuyo GOP supera el límite de 15 MB en RAM
      Then la respuesta es "413 Payload Too Large" con código JSON "ERR_MEDIA_MKV_SEGMENT_TOO_LARGE"

  Rule: Rutas Direct Play MKV, fallback único fmp4_progressive y cascada ES5
    Background:
      Given el servidor HTTP está iniciado con una sesión MKV válida

    @sc-mkv-virtual-hls-and-fallbacks-13
    Scenario: Ruta video.mkv soporta Range RFC 9110 con Content-Type video/x-matroska
      When el cliente solicita "GET /media/<sid>/video.mkv" con header "Range: bytes=0-1023"
      Then la respuesta es "206 Partial Content" con Content-Type "video/x-matroska" y "Accept-Ranges: bytes"

    @sc-mkv-virtual-hls-and-fallbacks-14
    Scenario: Fallback fmp4_progressive sirve stream.mp4?t= con X-Vid2Local-Base-Offset-Ms
      When el cliente solicita "GET /media/<sid>/stream.mp4?t=30"
      Then la respuesta es "200 OK" con Content-Type "video/mp4" y "Accept-Ranges: none"
      And incluye header "X-Vid2Local-Base-Offset-Ms" sin crear cache_mp4 en disco

    @sc-mkv-virtual-hls-and-fallbacks-15
    Scenario: MKV sin Cues ignora t > 0 en stream.mp4 e inicia lineal desde t = 0
      When se solicita "GET /media/<sid>/stream.mp4?t=30" sobre una sesión MKV sin Cues
      Then la respuesta inicia linealmente desde t = 0 con header "X-Vid2Local-Base-Offset-Ms: 0"

    @sc-mkv-virtual-hls-and-fallbacks-16
    Scenario: Cliente ES5 ejecuta la cascada con HEAD previo y suma baseTimeOffsetMs
      When el navegador TV reporta rechazo de ".m3u8" y luego falla "direct_mkv"
      Then el cliente ES5 conmuta a "fmp4_progressive" haciendo HEAD previo para leer el offset snappeado
      And el cálculo de tiempo de subtítulos y barra de seek suma "baseTimeOffsetMs"
