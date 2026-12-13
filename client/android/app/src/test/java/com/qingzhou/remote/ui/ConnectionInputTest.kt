package com.qingzhou.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import kotlinx.coroutines.runBlocking
import java.io.IOException

class ConnectionInputTest {
    @Test fun gatewayWaitsOnlyForTransientReadFailures() = runBlocking {
        val waits = mutableListOf<Long>()
        var calls = 0
        val actual = awaitStreamHost({
            when (++calls) {
                1 -> throw IOException()
                2 -> throw IllegalArgumentException("Sunshine 返回 HTTP 503")
            }
            "host-a"
        }, { waits.add(it) })
        assertEquals("host-a", actual)
        assertEquals(listOf(300L, 600L), waits)
        val invalid = IllegalArgumentException("invalid identity")
        val error = runCatching { awaitStreamHost({ throw invalid }, { error("unexpected retry") }) }
        assertEquals(invalid, error.exceptionOrNull())
    }

    @Test fun offlineGatewayStopsWithServiceHint() = runBlocking {
        var calls = 0
        val failure = runCatching { awaitStreamHost({ calls++; throw IOException() }, {}) }
        assertEquals(7, calls)
        assertEquals(true, failure.exceptionOrNull()?.message?.contains("电脑端串流服务") == true)
        assertEquals("无法读取串流主机信息", "无法读取 Sunshine 主机信息".streamMessage())
    }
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
        assertEquals(BRIDGE, approvedTarget("host-b", "host-a") { error("wrong host") })
        assertEquals(true, runCatching { approvedTarget("", "host-a") { "lan" } }.isFailure)
    }

    @Test fun sameGatewayMustNotReuseAnotherHost() {
        val first = StreamTarget(BRIDGE, "host-a")
        val second = StreamTarget(BRIDGE, "host-b")
        assertEquals(false, first == second)
        first.verify("HOST-A")
        for (actual in listOf(null, "", "host-b")) {
            assertEquals(true, runCatching { first.verify(actual) }.isFailure)
        }
        for (invalid in listOf("", " ", "host/a", "a".repeat(129))) {
            assertEquals(true, runCatching { StreamTarget(BRIDGE, invalid) }.isFailure)
        }
    }

    @Test fun selectedRouteKeepsItsOwnAddressAndPort() {
        fun endpoint(address: String) = StreamTarget(address, "host-a").endpoint()
        assertEquals("127.0.0.1", endpoint(BRIDGE).host)
        assertEquals(47989, endpoint(BRIDGE).port)
        assertEquals(48989, endpoint("[fd00::1]:48989").port)
        assertEquals("[fd00::1]", endpoint("fd00::1").host)
        assertEquals(-1, endpoint("desktop.local").port)
        for (invalid in listOf("host:0", "host:65536", "user@host", "host/path", "host?x", "host#other")) {
            assertEquals(true, runCatching { endpoint(invalid) }.isFailure)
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
