package com.codekova.vid2local

/**
 * Direct JNI binding for `liblanstream.so` exported by `rust/src/jni_bridge.rs`.
 *
 * Must only be loaded and invoked from the `:server` process.
 */
object NativeLanStream {
    @Volatile
    private var libraryLoaded: Boolean = false

    fun loadLibrary() {
        if (!libraryLoaded) {
            synchronized(this) {
                if (!libraryLoaded) {
                    System.loadLibrary("lanstream")
                    libraryLoaded = true
                }
            }
        }
    }

    @JvmStatic
    external fun nativeInit(logLevel: Int): Int

    @JvmStatic
    external fun nativeStartServer(bindAddr: String?, portStart: Int, portEnd: Int): String

    @JvmStatic
    external fun nativeLoadMedia(
        videoFd: Int,
        fileName: String,
        subFd: Int,
        subFileName: String?
    ): String

    @JvmStatic
    external fun nativeUnloadMedia(): Int

    @JvmStatic
    external fun nativeStopServer(): Int

    @JvmStatic
    external fun nativePollTelemetrySnapshot(sinceSeq: Long): String

    @JvmStatic
    external fun nativeRecordAndroidEvent(code: String, level: String, detail: String): Int
}
