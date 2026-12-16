package com.qingzhou.remote.ui

import org.junit.Assert.*
import org.junit.Test

class PlaybackMeterTest {
    @Test fun ratesAndResets() {
        val meter = PlaybackMeter()
        assertNull(meter.sample(0, -1, 20, null, "本应用"))
        assertEquals("测速中…\n通道 0 B", meter.sample(10, 100, 1000, 0, "通道"))
        assertEquals("↓ 1.0 MB/s  ↑ 1 KB/s\n通道 2.0 MB · 25 ms",
            meter.sample(2010, 2148, 2098152, 25, "通道"))
        assertEquals("测速中…\n通道 0 B", meter.sample(3010, 0, 0, null, "通道"))
    }
}
