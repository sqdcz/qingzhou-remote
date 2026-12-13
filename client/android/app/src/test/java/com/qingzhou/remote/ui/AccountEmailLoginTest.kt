package com.qingzhou.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class AccountEmailLoginTest {
    private val gateway = accountOrigin("https://self-hosted.example:8443")

    @Test fun officialGatewayUsesHttps() {
        assertEquals("https://xn--eprp19h.xn--0iv.gay/", accountOrigin(OFFICIAL_ACCOUNT_URL).toASCIIString())
    }

    @Test fun officialLoginRequiresTheOfficialHttpsOrigin() {
        assertTrue(isOfficialAccountOrigin(OFFICIAL_ACCOUNT_URL))
        assertTrue(isOfficialAccountOrigin("https://XN--EPRP19H.XN--0IV.GAY:443/"))
        assertFalse(isOfficialAccountOrigin("$OFFICIAL_ACCOUNT_URL:8443"))
        assertFalse(isOfficialAccountOrigin("$OFFICIAL_ACCOUNT_URL.evil.example"))
        assertFalse(isOfficialAccountOrigin("$OFFICIAL_ACCOUNT_URL@other.example"))
        assertFalse(isOfficialAccountOrigin("http://xn--eprp19h.xn--0iv.gay"))
        assertFalse(isOfficialAccountOrigin("https://self-hosted.example"))
        assertFalse(isOfficialAccountOrigin("http://127.0.0.1:8080"))
        assertFalse(isOfficialAccountOrigin(""))
    }

    @Test fun directLoginRequiresBothGrants() {
        assertTrue(hasEmailLoginScope("devices:read profiles:sync"))
        assertTrue(hasEmailLoginScope("profiles:sync devices:read"))
        assertFalse(hasEmailLoginScope("devices:read"))
        assertFalse(hasEmailLoginScope("profiles:sync"))
        assertFalse(hasEmailLoginScope("devices:read profiles:sync-extra"))
    }

    @Test fun registrationAcceptsOnlyDeviceIdAndLowercasePublicKey() {
        val key = "0a".repeat(32)
        assertEquals("012345678" to key, registrationFields("012345678:$key"))
        for (value in listOf("", "01234567:$key", "012345678:${key.uppercase()}",
                "012345678:$key:$key", "012345678:${key.drop(1)}")) {
            assertEquals(null, registrationFields(value))
        }
    }

    @Test fun challengeRemembersGatewayAndExpiresAtServerProvidedLifetime() {
        val challenge = EmailLoginChallenge.fromResponse(gateway, "opaque", expiresIn = 3, now = 1_000)
        assertEquals(gateway, challenge.origin)
        assertEquals("opaque", challenge.value)
        assertEquals(1L, challenge.remainingMs(3_999))
        assertFalse(challenge.isExpired(3_999))
        assertTrue(challenge.isExpired(4_000))
        assertEquals(0L, challenge.remainingMs(4_001))
    }

    @Test fun rejectsEmptyOrAlreadyExpiredChallenges() {
        assertThrows(IllegalArgumentException::class.java) { EmailLoginChallenge.fromResponse(gateway, " ", 30, 1_000) }
        assertThrows(IllegalArgumentException::class.java) { EmailLoginChallenge.fromResponse(gateway, "opaque", 0, 1_000) }
    }
}
