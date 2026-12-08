package com.qingzhou.remote

import org.junit.Assert.*
import org.junit.Test

class ProviderTargetTest {
    private val nodes = ProviderTarget.nodes(WebProvider.CROSSDESK)
    private val path = "https://nodes.qingzhou.invalid/providers/crossdesk/index.html#"

    @Test fun opensCrossDeskWithSelectedServersInAnIsolatedOrigin() {
        val session = nodes.selected(path + "server=wss%3A%2F%2Fone.test&server=wss%3A%2F%2Ftwo.test&mode=parallel")!!
        assertTrue(session.page.rawFragment.contains("mode=parallel"))
        assertEquals("crossdesk/index.html", session.asset(session.page.toString()))
        assertFalse(session.allowsNavigation(nodes.page.toString()))
        assertNull(session.asset("https://crossdesk.qingzhou.invalid/providers/crossdesk/%2e%2e/nodes/index.html"))
        assertNull(nodes.selected(path + "server=wss%3A%2F%2Fuser%3Apass%40one.test"))
        assertNull(nodes.selected(path + "server=wss%3A%2F%2Fone.test&password=x"))
    }

    @Test fun selectedOsmiumDeploymentKeepsLoginInsideItsOwnOrigin() {
        val nodes = ProviderTarget.nodes(WebProvider.OSMIUM)
        val session = nodes.selected("https://self.example:8443/osmium/")!!
        assertTrue(session.allowsNavigation("https://self.example:8443/login"))
        assertFalse(session.allowsNavigation("https://self.example/login"))
        assertFalse(session.allowsNavigation("https://self.example.evil:8443/login"))
        assertNull(session.selected("https://another.example/"))
        listOf("file:///secret", "content://host/path", "intent://host", "javascript:alert(1)",
            "https://a:b@other.example", "https://crossdesk.qingzhou.invalid/").forEach { assertNull(nodes.selected(it)) }
    }
}
