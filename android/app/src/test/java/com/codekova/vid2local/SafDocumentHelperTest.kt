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
}
