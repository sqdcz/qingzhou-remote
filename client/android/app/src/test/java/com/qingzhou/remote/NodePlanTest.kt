package com.qingzhou.remote

import org.junit.Assert.assertEquals
import org.junit.Test

class NodePlanTest {
    @Test fun officialPlanRegistersOnTheOfficialSignalEndpoint() {
        val plan = Prefs.officialPlan()
        assertEquals(listOf(Prefs.OFFICIAL_SERVER), plan.selected)
        assertEquals("xn--eprp19h.xn--0iv.gay:21116", plan.registration())
        assertEquals("automatic", plan.mode)
    }

    @Test fun unselectedOfficialNodeLeavesRegistrationEmpty() {
        val plan = NodePlan(listOf(ServerNode(Prefs.OFFICIAL_SERVER, false)), false)
        assertEquals("", plan.registration())
    }

    @Test fun lockedSignalRegistersOnlyWithThatNode() {
        val first = ServerNode("a.example:21116", true)
        val second = ServerNode("b.example:21116", true)
        val plan = NodePlan(listOf(first, second), true, lockedSignal = second.address)
        assertEquals("locked_signal", plan.mode)
        assertEquals(second.address, plan.registration())
    }

    @Test fun forcedRelayKeepsSeparateSignalAndRelayEndpoints() {
        val signal = ServerNode("signal.example:21116", true)
        val relay = "relay.example:21117"
        val plan = NodePlan(listOf(signal), true, relays = listOf(relay), forcedRelay = relay)
        assertEquals("forced_relay", plan.mode)
        assertEquals(signal.address, plan.registration())
    }
}
