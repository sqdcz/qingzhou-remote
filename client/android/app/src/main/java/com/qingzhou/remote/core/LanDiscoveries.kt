package com.qingzhou.remote.core

/** Tracks recent discovery events using the same timeout as the desktop client. */
internal class LanDiscoveries {
    private data class Seen(val device: Event.LanDevice, val expiresAt: Long)
    private val entries = linkedMapOf<String, Seen>()

    fun observe(device: Event.LanDevice, now: Long) {
        entries.values.removeAll { it.device.id != device.id && it.device.addr == device.addr }
        entries[device.id] = Seen(device, now + 8_000L)
    }

    fun current(now: Long): List<Event.LanDevice> {
        entries.values.removeAll { it.expiresAt <= now }
        return entries.values.map { it.device }
    }

    fun nextExpiry(): Long? = entries.values.minOfOrNull { it.expiresAt }

    fun clear() = entries.clear()
}
