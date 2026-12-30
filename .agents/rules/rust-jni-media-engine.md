# Rust JNI Media Engine Rule — Vid2Local

Aplica a la biblioteca nativa `liblanstream.so` y al harness BDD en Rust.

1. **JNI directo y seguro:**
   - Usar el crate `jni` directo (**sin** UniFFI ni JNA/`libjnidispatch.so`), con `<10` funciones de control y **cero bytes de video** cruzando JNI.
   - Envolver cada punto de entrada JNI con `std::panic::catch_unwind`. No adjuntar hilos de Rust a la JVM.
   - Inicializar `android_logger` con `init_once` exactamente una vez durante la inicialización JNI (condicional a `cfg(target_os = "android")`).
2. **Propiedad SAF y lectura `pread64`:**
   - Encapsular el `raw_fd: jint` inmediatamente en `OwnedFd::from_raw_fd` → `Arc<File>` y validar `fstat64` (`S_IFREG`) con longitud de 64 bits (`u64`). Emitir `ERR_SAF_FD_NOT_REGULAR` si falla.
   - **Prohibido** reabrir `/proc/self/fd/N` o rutas absolutas, y prohibido usar `lseek+read`, `mmap()` o `sendfile(2)`.
   - Ejecutar `pread64` (`FileExt::read_at`) en `tokio::task::spawn_blocking` con pool reutilizable de chunks de `256 KB` (`<= 4 MB` RAM).
3. **HTTP/1.1 estricto (RFC 9110) y blindaje de red:**
   - Configurar `hyper` en `http1_only(true)` (con `axum`, sin `tiny_http` y sin el crate independiente `tokio-sync`). Enlazar `0.0.0.0:<PUERTO>` (8080 por defecto con reintento 8081–8090). Sin TLS/HTTPS en LAN.
   - Implementar `HEAD`, `206 Partial Content` (rangos simples y `multipart/byteranges` si llegan múltiples rangos), `416 Range Not Satisfiable` con `Content-Range: bytes */<total>`, `ETag` fuerte e `If-Range`.
   - Desactivar compresión (`gzip`/`deflate`) en `/media/*`. Servir `/` con `Cache-Control: no-store, no-cache, must-revalidate` y `Pragma: no-cache`, versionando cada sesión (`/media/<session_id>/...`).
   - Tratar `EPIPE`/`ECONNRESET` en socket como `DEBUG: CLIENT_SEEK_ABORT` liberando el buffer de inmediato. Limitar a máximo `8` conexiones multimedia simultáneas (`503 Service Unavailable` + `Retry-After: 1` → `ERR_HTTP_MAX_CONNS`).
4. **Frontera sin transcodificación y cascada determinista:**
   - Orden: (1) Direct Play MP4 Fast-Start; (2) Virtual Fast-Start MP4 (`shiguredo_mp4`, reescritura `stco`/`co64` en RAM con promoción automática a `co64` >4 GB); (3) Virtual VOD HLS v3 (`matroska-demuxer` + muxer MPEG-TS propio de 188 bytes, segmentos `2–4 s` alineados a IDR `<15 MB`, sin `EXT-X-MEDIA` ni `EXT-X-INDEPENDENT-SEGMENTS`).
   - Abortar deterministamente con `ERR_MEDIA_*` / `ERR_SUB_*` ante H.264 10-bit (Hi10P), AV1 legacy, HEVC/VP9 no soportado por `canPlayType`, AAC Main (`AudioObjectType = 1`), DTS/TrueHD sin pista alternativa, AVI/WMV o subtítulos PGS/VobSub.
5. **Subtítulos y observabilidad:** Detectar charset con `chardetng` + `encoding_rs` → UTF-8 sin BOM → servir `/media/<sid>/subs.json` y `/media/<sid>/subs.vtt` (`text/vtt; charset=utf-8`, cabecera `WEBVTT\n\n`). Mantener ring buffer acotado de 500 eventos consultable vía snapshot JSON.
6. **Tests BDD:** Ejecutar `cucumber-rs` (`**/tests/bdd.rs`) leyendo directamente de `specs-workspace/specs/`. Mantener `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true` en perfil release (conservando copia sin strip fuera de la APK para simbolizar con `gimli-rs/addr2line`).
