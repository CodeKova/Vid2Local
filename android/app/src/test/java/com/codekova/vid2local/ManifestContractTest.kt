package com.codekova.vid2local

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class ManifestContractTest {

    private val expectedPermissions = setOf(
        "android.permission.INTERNET",
        "android.permission.ACCESS_NETWORK_STATE",
        "android.permission.ACCESS_WIFI_STATE",
        "android.permission.CHANGE_NETWORK_STATE",
        "android.permission.CHANGE_WIFI_STATE",
        "android.permission.WAKE_LOCK",
        "android.permission.POST_NOTIFICATIONS",
        "android.permission.FOREGROUND_SERVICE",
        "android.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE",
        "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS"
    )

    private val forbiddenTokens = listOf(
        "MANAGE_EXTERNAL_STORAGE",
        "BOOT_COMPLETED",
        "dataSync",
        "mediaProcessing",
        "shortService"
    )

    private fun locateFile(vararg relativeCandidates: String): File {
        for (candidate in relativeCandidates) {
            val file = File(candidate)
            if (file.exists()) {
                return file
            }
        }
        error("No se encontró ninguno de los archivos esperados: ${relativeCandidates.joinToString()}")
    }

    @Test
    fun androidManifestDeclaresExactlyTenPermissionsAndZeroForbiddenTokens() {
        val manifestFile = locateFile(
            "src/main/AndroidManifest.xml",
            "app/src/main/AndroidManifest.xml",
            "android/app/src/main/AndroidManifest.xml"
        )
        val rawXml = manifestFile.readText()

        for (forbidden in forbiddenTokens) {
            assertFalse(
                "Token prohibido '$forbidden' encontrado en AndroidManifest.xml",
                rawXml.contains(forbidden)
            )
        }

        val doc = DocumentBuilderFactory.newInstance().apply {
            isNamespaceAware = true
        }.newDocumentBuilder().parse(manifestFile)

        val permissionNodes = doc.getElementsByTagName("uses-permission")
        assertEquals("Debe declarar exactamente 10 permisos", 10, permissionNodes.length)

        val declaredPermissions = mutableSetOf<String>()
        for (i in 0 until permissionNodes.length) {
            val element = permissionNodes.item(i) as Element
            val name = element.getAttributeNS("http://schemas.android.com/apk/res/android", "name")
            declaredPermissions += name
        }
        assertEquals(expectedPermissions, declaredPermissions)
    }

    @Test
    fun lanStreamServiceRunsInServerProcessNotExportedConnectedDevice() {
        val manifestFile = locateFile(
            "src/main/AndroidManifest.xml",
            "app/src/main/AndroidManifest.xml",
            "android/app/src/main/AndroidManifest.xml"
        )
        val androidNs = "http://schemas.android.com/apk/res/android"
        val doc = DocumentBuilderFactory.newInstance().apply {
            isNamespaceAware = true
        }.newDocumentBuilder().parse(manifestFile)

        val services = doc.getElementsByTagName("service")
        var found = false
        for (i in 0 until services.length) {
            val element = services.item(i) as Element
            val name = element.getAttributeNS(androidNs, "name")
            if (name == ".LanStreamService" || name == "com.codekova.vid2local.LanStreamService") {
                found = true
                assertEquals(":server", element.getAttributeNS(androidNs, "process"))
                assertEquals("false", element.getAttributeNS(androidNs, "exported"))
                assertEquals("connectedDevice", element.getAttributeNS(androidNs, "foregroundServiceType"))
            }
        }
        assertTrue("Debe declarar LanStreamService en AndroidManifest.xml", found)
    }

    @Test
    fun networkSecurityConfigDisablesCleartextTraffic() {
        val configFile = locateFile(
            "src/main/res/xml/network_security_config.xml",
            "app/src/main/res/xml/network_security_config.xml",
            "android/app/src/main/res/xml/network_security_config.xml"
        )
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(configFile)
        val baseConfigs = doc.getElementsByTagName("base-config")
        assertEquals(1, baseConfigs.length)
        val element = baseConfigs.item(0) as Element
        assertEquals("false", element.getAttribute("cleartextTrafficPermitted"))
    }
}
