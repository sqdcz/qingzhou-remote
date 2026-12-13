package com.qingzhou.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class ConnectionInputTest {
    @Test fun moonlightRequiresAnUnrestrictedRouteAndExplicitGrant() {
        for (policy in listOf("automatic", "ordered", "locked_signal")) assertEquals(true, directAllowed(policy))
        for (policy in listOf("forced_relay", "", "unknown")) assertEquals(false, directAllowed(policy))
        assertEquals(false, canOpenChannel(false, mapOf("sunshine_stream" to true)))
        assertEquals(false, canOpenChannel(true, null))
        assertEquals(false, canOpenChannel(true, mapOf("input" to true)))
        assertEquals(false, canOpenChannel(true, mapOf("sunshine_stream" to false)))
        assertEquals(true, canOpenChannel(true, mapOf("sunshine_stream" to true)))
    }

    @Test fun onlyAnApprovedMatchingHostCanUseDirectCandidates() {
        assertEquals(BRIDGE, approvedTarget("host-a", "") { error("unbound") })
        assertEquals(BRIDGE, approvedTarget("host-a", "HOST-A") { "" })
        assertEquals("lan", approvedTarget("host-a", "HOST-A") { "lan" })
        for (actual in listOf("host-b", "")) {
            var queried = false
            val result = runCatching { approvedTarget(actual, "host-a") { queried = true; "lan" } }
            assertEquals(true, result.isFailure)
            assertEquals(false, queried)
        }
    }

    @Test fun directTargetsNeedAnExplicitPortButNoNode() {
        for (target in listOf("192.168.1.20:21118", "desktop.local:21118", "desktop.123:21118", "[fd00::20]:21118", "[fe80::20%3]:21118")) {
            assertEquals(ConnectionMethod.LanAddress, ConnectionMethod.forTarget(target))
            assertNull(target, connectionFormError(ConnectionMethod.LanAddress, target, hasNode = false))
        }
        for (target in listOf("", "192.168.1.20", "192.168.1.020:21118", "desktop.local:0", "desktop.local:65536", "[fd00::20]", "[fe80::20%wlan0]:21118", "https://desktop.local:21118")) {
            assertNotNull(target, connectionFormError(ConnectionMethod.LanAddress, target, hasNode = false))
        }
    }

    @Test fun deviceIdPathStillRequiresANode() {
        val id = "123456789"
        assertEquals(ConnectionMethod.DeviceId, ConnectionMethod.forTarget(id))
        assertNotNull(connectionFormError(ConnectionMethod.DeviceId, id, hasNode = false))
        assertNull(connectionFormError(ConnectionMethod.DeviceId, id, hasNode = true))
        assertNotNull(connectionFormError(ConnectionMethod.DeviceId, "192.168.1.20:21118", hasNode = true))
    }

    @Test fun specialKeysAndCommittedTextUseTheExistingKeyboardCallbacks() {
        val keys = mutableListOf<Pair<Int, Boolean>>()
        val text = mutableListOf<String>()
        val keyboard = RemoteKeyboard({ code, down -> keys.add(code to down) }, { text.add(it) })

        keyboard.commit("中文输入")
        keyboard.tap(37)
        keyboard.modifiers = setOf(17)
        keyboard.tap(9)

        assertEquals(listOf("中文输入"), text)
        assertEquals(listOf(37 to true, 37 to false, 17 to true, 9 to true, 9 to false, 17 to false), keys)
    }
}
