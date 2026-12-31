package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SafDocumentHelperTest {

    private class TrackableCloseable : AutoCloseable {
        var closed: Boolean = false
        var closeCount: Int = 0

        override fun close() {
            closed = true
            closeCount += 1
        }
    }

    private class FakeSafResolver(
        private val persistError: SecurityException? = null,
        private val openError: Exception? = null,
        private val fdToReturn: AutoCloseable? = null,
        private val displayName: String? = "pelicula.mp4"
    ) : SafResolverPort {
        override fun takePersistableReadPermission(uriString: String) {
            persistError?.let { throw it }
        }

        override fun openReadOnlyFd(uriString: String): AutoCloseable? {
            openError?.let { throw it }
            return fdToReturn
        }

        override fun queryDisplayName(uriString: String): String? = displayName
    }

    @Test
    fun persistReadPermission_nonPersistableProvider_emitsWarningAndContinues() {
        val warnings = mutableListOf<DiagnosticWarningDto>()
        val helper = SafDocumentHelper(
            resolver = FakeSafResolver(persistError = SecurityException("non-persistable")),
            onWarning = { warnings += it }
        )

        val result = helper.persistReadPermission("content://provider/temp/42")

        assertFalse(result.isPersisted)
        assertEquals("pelicula.mp4", result.displayName)
        assertEquals(1, result.warnings.size)
        assertEquals(LanStreamConstants.WARN_SAF_NON_PERSISTABLE, result.warnings.first().code)
        assertEquals(1, warnings.size)
        assertEquals(LanStreamConstants.WARN_SAF_NON_PERSISTABLE, warnings.first().code)
    }

    @Test
    fun persistReadPermission_success_marksPersistedWithoutWarnings() {
        val helper = SafDocumentHelper(resolver = FakeSafResolver())

        val result = helper.persistReadPermission("content://provider/doc/7")

        assertTrue(result.isPersisted)
        assertEquals("pelicula.mp4", result.displayName)
        assertTrue(result.warnings.isEmpty())
    }

    @Test
    fun withOpenedReadOnlyFd_previouslyPersistedSecurityException_emitsPermissionRevoked() {
        val helper = SafDocumentHelper(
            resolver = FakeSafResolver(openError = SecurityException("permission revoked"))
        )

        val result = helper.withOpenedReadOnlyFd(
            uriString = "content://provider/doc/7",
            previouslyPersisted = true
        ) { "should-not-run" }

        assertTrue(result is SafOpenResult.Error)
        val error = result as SafOpenResult.Error
        assertEquals(LanStreamConstants.ERR_SAF_PERMISSION_REVOKED, error.errorCode)
    }

    @Test
    fun withOpenedReadOnlyFd_nullDescriptor_emitsOpenFailed() {
        val helper = SafDocumentHelper(
            resolver = FakeSafResolver(fdToReturn = null)
        )

        val result = helper.withOpenedReadOnlyFd(
            uriString = "content://provider/doc/9",
            previouslyPersisted = false
        ) { "should-not-run" }

        assertTrue(result is SafOpenResult.Error)
        assertEquals(LanStreamConstants.ERR_SAF_OPEN_FAILED, (result as SafOpenResult.Error).errorCode)
    }

    @Test
    fun withOpenedReadOnlyFd_genericException_emitsOpenFailed() {
        val helper = SafDocumentHelper(
            resolver = FakeSafResolver(openError = IllegalStateException("provider crashed"))
        )

        val result = helper.withOpenedReadOnlyFd(
            uriString = "content://provider/doc/9",
            previouslyPersisted = false
        ) { "should-not-run" }

        assertTrue(result is SafOpenResult.Error)
        assertEquals(LanStreamConstants.ERR_SAF_OPEN_FAILED, (result as SafOpenResult.Error).errorCode)
    }

    @Test
    fun withOpenedReadOnlyFd_alwaysClosesOriginalDescriptorOnSuccess() {
        val fd = TrackableCloseable()
        val helper = SafDocumentHelper(resolver = FakeSafResolver(fdToReturn = fd))

        val result = helper.withOpenedReadOnlyFd(
            uriString = "content://provider/doc/1",
            previouslyPersisted = true
        ) {
            assertFalse(fd.closed)
            "binder-ok"
        }

        assertTrue(result is SafOpenResult.Success)
        assertEquals("binder-ok", (result as SafOpenResult.Success).value)
        assertTrue(fd.closed)
        assertEquals(1, fd.closeCount)
    }

    @Test
    fun withOpenedReadOnlyFd_alwaysClosesOriginalDescriptorWhenBlockThrows() {
        val fd = TrackableCloseable()
        val helper = SafDocumentHelper(resolver = FakeSafResolver(fdToReturn = fd))

        val result = helper.withOpenedReadOnlyFd(
            uriString = "content://provider/doc/1",
            previouslyPersisted = true
        ) {
            throw RuntimeException("binder failed")
        }

        assertTrue(result is SafOpenResult.Error)
        assertEquals(LanStreamConstants.ERR_SAF_OPEN_FAILED, (result as SafOpenResult.Error).errorCode)
        assertTrue(fd.closed)
        assertEquals(1, fd.closeCount)
    }

    @Test
    fun withOpenedOptionalReadOnlyFd_nullOrBlankUri_passesNullWithoutOpening() {
        val helper = SafDocumentHelper(
            resolver = FakeSafResolver(openError = IllegalStateException("must not open"))
        )

        val resultNull = helper.withOpenedOptionalReadOnlyFd(null, false) { fd, name ->
            assertEquals(null, fd)
            assertEquals(null, name)
            "no-sub"
        }
        val resultBlank = helper.withOpenedOptionalReadOnlyFd("   ", false) { fd, name ->
            assertEquals(null, fd)
            assertEquals(null, name)
            "no-sub-blank"
        }

        assertTrue(resultNull is SafOpenResult.Success)
        assertEquals("no-sub", (resultNull as SafOpenResult.Success).value)
        assertTrue(resultBlank is SafOpenResult.Success)
        assertEquals("no-sub-blank", (resultBlank as SafOpenResult.Success).value)
    }

    @Test
    fun openMediaAndSubtitleFds_bothPresent_closesBothDescriptorsOnSuccess() {
        val videoFd = TrackableCloseable()
        val subFd = TrackableCloseable()
        val resolver = object : SafResolverPort {
            override fun takePersistableReadPermission(uriString: String) {}
            override fun openReadOnlyFd(uriString: String): AutoCloseable? = when {
                uriString.contains("video") -> videoFd
                uriString.contains("sub") -> subFd
                else -> null
            }
            override fun queryDisplayName(uriString: String): String? = when {
                uriString.contains("video") -> "movie.mp4"
                uriString.contains("sub") -> "movie.es.srt"
                else -> null
            }
        }
        val helper = SafDocumentHelper(resolver = resolver)

        val result = helper.openMediaAndSubtitleFds(
            videoUriString = "content://provider/video/1",
            videoPreviouslyPersisted = true,
            subUriString = "content://provider/sub/1",
            subPreviouslyPersisted = true
        ) { vFd, vName, sFd, sName ->
            assertFalse(videoFd.closed)
            assertFalse(subFd.closed)
            assertEquals("movie.mp4", vName)
            assertEquals("movie.es.srt", sName)
            assertTrue(vFd === videoFd)
            assertTrue(sFd === subFd)
            "dual-ok"
        }

        assertTrue(result is SafOpenResult.Success)
        assertEquals("dual-ok", (result as SafOpenResult.Success).value)
        assertTrue(videoFd.closed)
        assertEquals(1, videoFd.closeCount)
        assertTrue(subFd.closed)
        assertEquals(1, subFd.closeCount)
    }

    @Test
    fun openMediaAndSubtitleFds_subPermissionRevoked_closesVideoAndPreservesErrorCode() {
        val videoFd = TrackableCloseable()
        val resolver = object : SafResolverPort {
            override fun takePersistableReadPermission(uriString: String) {}
            override fun openReadOnlyFd(uriString: String): AutoCloseable? {
                if (uriString.contains("sub")) {
                    throw SecurityException("sub permission revoked")
                }
                return videoFd
            }
            override fun queryDisplayName(uriString: String): String? = "movie.mp4"
        }
        val helper = SafDocumentHelper(resolver = resolver)

        val result = helper.openMediaAndSubtitleFds(
            videoUriString = "content://provider/video/1",
            videoPreviouslyPersisted = true,
            subUriString = "content://provider/sub/1",
            subPreviouslyPersisted = true
        ) { _, _, _, _ -> "should-not-run" }

        assertTrue(result is SafOpenResult.Error)
        assertEquals(LanStreamConstants.ERR_SAF_PERMISSION_REVOKED, (result as SafOpenResult.Error).errorCode)
        assertTrue(videoFd.closed)
        assertEquals(1, videoFd.closeCount)
    }

    @Test
    fun openMediaAndSubtitleFds_blockThrows_closesBothDescriptors() {
        val videoFd = TrackableCloseable()
        val subFd = TrackableCloseable()
        val resolver = object : SafResolverPort {
            override fun takePersistableReadPermission(uriString: String) {}
            override fun openReadOnlyFd(uriString: String): AutoCloseable? = when {
                uriString.contains("video") -> videoFd
                else -> subFd
            }
            override fun queryDisplayName(uriString: String): String? = "file"
        }
        val helper = SafDocumentHelper(resolver = resolver)

        val result = helper.openMediaAndSubtitleFds(
            videoUriString = "content://provider/video/1",
            videoPreviouslyPersisted = true,
            subUriString = "content://provider/sub/1",
            subPreviouslyPersisted = false
        ) { _, _, _, _ -> throw RuntimeException("aidl failed") }

        assertTrue(result is SafOpenResult.Error)
        assertEquals(LanStreamConstants.ERR_SAF_OPEN_FAILED, (result as SafOpenResult.Error).errorCode)
        assertTrue(videoFd.closed)
        assertEquals(1, videoFd.closeCount)
        assertTrue(subFd.closed)
        assertEquals(1, subFd.closeCount)
    }
}
