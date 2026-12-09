package com.qingzhou.remote.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class LanDiscoveriesTest {
    @Test fun repeatedAdvertisementsRenewOnlyTheSeenDevice() {
        val first = Event.LanDevice("123456789", "书房", "Windows", "192.168.1.20:21118")
        val second = Event.LanDevice("987654321", "客厅", "Windows", "192.168.1.21:21118")
        val devices = LanDiscoveries()
        devices.observe(first, now = 0)
        devices.observe(second, now = 1)
        devices.observe(first, now = 2_000)

        assertEquals(listOf(first, second), devices.current(now = 8_000))
        assertEquals(8_001L, devices.nextExpiry())
        assertEquals(listOf(first), devices.current(now = 8_001))
        assertEquals(emptyList<Event.LanDevice>(), devices.current(now = 10_000))
        assertNull(devices.nextExpiry())
    }

    @Test fun anUpdatedAddressReplacesThePreviousDeviceEntry() {
        val first = Event.LanDevice("123456789", "电脑", "Windows", "192.168.1.20:21118")
        val updated = first.copy(addr = "192.168.1.21:21118")
        val devices = LanDiscoveries()
        devices.observe(first, now = 0)
        devices.observe(updated, now = 2_000)
        assertEquals(listOf(updated), devices.current(now = 3_000))
        devices.clear()
        assertNull(devices.nextExpiry())
    }
}
