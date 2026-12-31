# Intent Brief — Vid2Local (`vid2local-lan-v1`)

Vid2Local permite a un usuario con Galaxy A53 (Android 13–16 / One UI) reproducir una película 1080p en segundo plano por LAN hacia navegadores Smart TV legacy (webOS/NetCast, Tizen, Vewd) sin transcodificar y con diagnóstico `ERR_*`.

Resultados observables: reproducción estable con pantalla apagada vía Direct Play o Virtual Fast-Start MP4 y cliente ES5; `CAPABILITY_PROBE`, watchdog 3 s y aborto `ERR_*`; evolución acotada a subtítulos duales y HLS v3 virtual para MKV.

Límites: cero transcodificación, solo HTTP/1.1 LAN sin HTTPS, una película y un subtítulo, sin DLNA/Chromecast/AirPlay ni Play Store (`human_only`). Premortem: brecha TV real, batería One UI, códecs incompatibles o Wi-Fi 2.4 GHz.
