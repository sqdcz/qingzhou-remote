package com.qingzhou.remote.ui

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamPairingConfirmationTest {
    @Test fun preservesLeadingZeroAndExactIdentity() {
        val id = "0123456789abcdef".repeat(2)
        val confirmation = ConfirmedPairing.fromNative("$id:0017:${"8f".repeat(32)}")
        assertEquals(id, confirmation.request)
        assertEquals("0017", confirmation.pin)
        assertArrayEquals(ByteArray(32) { 0x8f.toByte() }, confirmation.certificate)
    }

    @Test fun rejectsMissingOrMalformedFields() {
        val id = "a".repeat(32)
        val cert = "b".repeat(64)
        for (value in listOf("$id:123:$cert", "$id:1234:${cert}x", "not-a-token:1234:$cert", "$id:1234:$cert:extra")) {
            assertTrue(runCatching { ConfirmedPairing.fromNative(value) }.isFailure)
        }
    }
}
