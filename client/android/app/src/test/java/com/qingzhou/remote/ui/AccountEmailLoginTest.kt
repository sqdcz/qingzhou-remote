package com.qingzhou.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class AccountEmailLoginTest {
    @Test fun directLoginUsesTheOfficialHttpsOrigin() {
        assertEquals("https://xn--eprp19h.xn--0iv.gay/", officialAccountOrigin.toASCIIString())
    }

    @Test fun directLoginRequiresBothGrants() {
        assertTrue(hasEmailLoginScope("devices:read profiles:sync"))
        assertTrue(hasEmailLoginScope("profiles:sync devices:read"))
        assertFalse(hasEmailLoginScope("devices:read"))
        assertFalse(hasEmailLoginScope("profiles:sync"))
        assertFalse(hasEmailLoginScope("devices:read profiles:sync-extra"))
    }

    @Test fun challengeExpiresAtTheServerProvidedLifetime() {
        val challenge = EmailLoginChallenge.fromResponse("opaque", expiresIn = 3, now = 1_000)
        assertEquals("opaque", challenge.value)
        assertEquals(1L, challenge.remainingMs(3_999))
        assertFalse(challenge.isExpired(3_999))
        assertTrue(challenge.isExpired(4_000))
        assertEquals(0L, challenge.remainingMs(4_001))
    }

    @Test fun rejectsEmptyOrAlreadyExpiredChallenges() {
        assertThrows(IllegalArgumentException::class.java) { EmailLoginChallenge.fromResponse(" ", 30, 1_000) }
        assertThrows(IllegalArgumentException::class.java) { EmailLoginChallenge.fromResponse("opaque", 0, 1_000) }
    }
}
