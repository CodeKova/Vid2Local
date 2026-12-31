package com.codekova.vid2local

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns

data class SafPickResult(
    val uriString: String,
    val displayName: String,
    val isPersisted: Boolean,
    val warnings: List<DiagnosticWarningDto> = emptyList()
)

sealed class SafOpenResult<out T> {
    data class Success<T>(
        val value: T,
        val displayName: String,
        val warnings: List<DiagnosticWarningDto> = emptyList()
    ) : SafOpenResult<T>()

    data class Error(
        val errorCode: String,
        val message: String,
        val warnings: List<DiagnosticWarningDto> = emptyList()
    ) : SafOpenResult<Nothing>()
}

/**
 * Implementación Android de [SafResolverPort] basada en `ContentResolver`.
 */
class AndroidSafResolver(
    context: Context
) : SafResolverPort {
    private val appContext = context.applicationContext
    private val contentResolver = appContext.contentResolver

    override fun takePersistableReadPermission(uriString: String) {
        val uri = Uri.parse(uriString)
        contentResolver.takePersistableUriPermission(
            uri,
            Intent.FLAG_GRANT_READ_URI_PERMISSION
        )
    }

    override fun openReadOnlyFd(uriString: String): AutoCloseable? {
        val uri = Uri.parse(uriString)
        return contentResolver.openFileDescriptor(uri, "r")
    }

    override fun queryDisplayName(uriString: String): String? {
        val uri = Uri.parse(uriString)
        val projection = arrayOf(OpenableColumns.DISPLAY_NAME)
        return contentResolver.query(uri, projection, null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) {
                val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (index >= 0 && !cursor.isNull(index)) {
                    cursor.getString(index)
                } else {
                    null
                }
            } else {
                null
            }
        }
    }
}

/**
 * Helper puro JVM para selección, persistencia y apertura segura de documentos SAF.
 * Garantiza el cierre inmediato del descriptor original tras completar el bloque / transacción Binder.
 */
class SafDocumentHelper(
    private val resolver: SafResolverPort,
    private val onWarning: ((DiagnosticWarningDto) -> Unit)? = null
) {

    fun persistReadPermission(uriString: String): SafPickResult {
        val warnings = mutableListOf<DiagnosticWarningDto>()
        var persisted = true

        try {
            resolver.takePersistableReadPermission(uriString)
        } catch (ex: SecurityException) {
            persisted = false
            val warning = DiagnosticWarningDto(
                code = LanStreamConstants.WARN_SAF_NON_PERSISTABLE,
                detail = ex.message ?: "El proveedor SAF no permitió persistir el permiso de lectura."
            )
            warnings += warning
            onWarning?.invoke(warning)
        }

        val displayName = resolveDisplayName(uriString)
        return SafPickResult(
            uriString = uriString,
            displayName = displayName,
            isPersisted = persisted,
            warnings = warnings
        )
    }

    fun <T> withOpenedReadOnlyFd(
        uriString: String,
        previouslyPersisted: Boolean,
        block: (AutoCloseable) -> T
    ): SafOpenResult<T> {
        val descriptor: AutoCloseable = try {
            resolver.openReadOnlyFd(uriString)
                ?: return SafOpenResult.Error(
                    errorCode = LanStreamConstants.ERR_SAF_OPEN_FAILED,
                    message = "openFileDescriptor retornó null para la URI seleccionada."
                )
        } catch (ex: SecurityException) {
            val code = if (previouslyPersisted) {
                LanStreamConstants.ERR_SAF_PERMISSION_REVOKED
            } else {
                LanStreamConstants.ERR_SAF_OPEN_FAILED
            }
            return SafOpenResult.Error(
                errorCode = code,
                message = ex.message ?: "Permiso SAF revocado o inaccesible."
            )
        } catch (ex: Exception) {
            return SafOpenResult.Error(
                errorCode = LanStreamConstants.ERR_SAF_OPEN_FAILED,
                message = ex.message ?: "No se pudo abrir el descriptor SAF."
            )
        }

        val displayName = resolveDisplayName(uriString)
        return try {
            descriptor.use { openFd ->
                val result = block(openFd)
                SafOpenResult.Success(
                    value = result,
                    displayName = displayName
                )
            }
        } catch (ex: Exception) {
            SafOpenResult.Error(
                errorCode = LanStreamConstants.ERR_SAF_OPEN_FAILED,
                message = ex.message ?: "Error al procesar el descriptor SAF."
            )
        }
    }

    fun <T> openAndSendParcelFd(
        uriString: String,
        previouslyPersisted: Boolean,
        send: (ParcelFileDescriptor, String) -> T
    ): SafOpenResult<T> {
        val displayName = resolveDisplayName(uriString)
        return withOpenedReadOnlyFd(uriString, previouslyPersisted) { fd ->
            val pfd = fd as? ParcelFileDescriptor
                ?: throw IllegalStateException("El descriptor SAF no es un ParcelFileDescriptor.")
            send(pfd, displayName)
        }
    }

    fun <T> withOpenedOptionalReadOnlyFd(
        uriString: String?,
        previouslyPersisted: Boolean,
        block: (AutoCloseable?, String?) -> T
    ): SafOpenResult<T> {
        if (uriString.isNullOrBlank()) {
            return try {
                val result = block(null, null)
                SafOpenResult.Success(value = result, displayName = "")
            } catch (ex: Exception) {
                SafOpenResult.Error(
                    errorCode = LanStreamConstants.ERR_SAF_OPEN_FAILED,
                    message = ex.message ?: "Error al procesar la operación SAF sin subtítulo."
                )
            }
        }
        val displayName = resolveDisplayName(uriString)
        return withOpenedReadOnlyFd(uriString, previouslyPersisted) { fd ->
            block(fd, displayName)
        }
    }

    fun <T> openMediaAndSubtitleFds(
        videoUriString: String,
        videoPreviouslyPersisted: Boolean,
        subUriString: String? = null,
        subPreviouslyPersisted: Boolean = false,
        block: (AutoCloseable, String, AutoCloseable?, String?) -> T
    ): SafOpenResult<T> {
        val videoDisplayName = resolveDisplayName(videoUriString)
        var nestedError: SafOpenResult.Error? = null
        val outerResult = withOpenedReadOnlyFd(videoUriString, videoPreviouslyPersisted) { videoFd ->
            val subResult = withOpenedOptionalReadOnlyFd(
                uriString = subUriString,
                previouslyPersisted = subPreviouslyPersisted
            ) { subFd, subDisplayName ->
                block(videoFd, videoDisplayName, subFd, subDisplayName)
            }
            when (subResult) {
                is SafOpenResult.Success -> subResult.value
                is SafOpenResult.Error -> {
                    nestedError = subResult
                    null
                }
            }
        }
        nestedError?.let { return it }
        @Suppress("UNCHECKED_CAST")
        return when (outerResult) {
            is SafOpenResult.Success -> SafOpenResult.Success(
                value = outerResult.value as T,
                displayName = outerResult.displayName,
                warnings = outerResult.warnings
            )
            is SafOpenResult.Error -> outerResult
        }
    }

    fun <T> openAndSendParcelFds(
        videoUriString: String,
        videoPreviouslyPersisted: Boolean,
        subUriString: String? = null,
        subPreviouslyPersisted: Boolean = false,
        send: (ParcelFileDescriptor, String, ParcelFileDescriptor?, String?) -> T
    ): SafOpenResult<T> {
        return openMediaAndSubtitleFds(
            videoUriString = videoUriString,
            videoPreviouslyPersisted = videoPreviouslyPersisted,
            subUriString = subUriString,
            subPreviouslyPersisted = subPreviouslyPersisted
        ) { videoFd, videoName, subFd, subName ->
            val videoPfd = videoFd as? ParcelFileDescriptor
                ?: throw IllegalStateException("El descriptor SAF de video no es un ParcelFileDescriptor.")
            val subPfd = if (subFd != null) {
                subFd as? ParcelFileDescriptor
                    ?: throw IllegalStateException("El descriptor SAF de subtítulo no es un ParcelFileDescriptor.")
            } else {
                null
            }
            send(videoPfd, videoName, subPfd, subName)
        }
    }

    private fun resolveDisplayName(uriString: String): String {
        val queried = try {
            resolver.queryDisplayName(uriString)
        } catch (_: Exception) {
            null
        }
        if (!queried.isNullOrBlank()) {
            return queried
        }
        val segment = uriString.substringAfterLast('/').substringBefore('?')
        return if (segment.isNotBlank()) segment else "video.bin"
    }

    companion object {
        fun createOpenDocumentIntent(): Intent {
            return Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
                addFlags(
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
                )
            }
        }
    }
}
