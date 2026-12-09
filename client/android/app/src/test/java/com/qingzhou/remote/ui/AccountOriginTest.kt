package com.qingzhou.remote.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class AccountOriginTest {
    @Test fun acceptsGatewayAndLoopbackOrigins() {
        assertEquals("https://gateway.example/", accountOrigin(" https://gateway.example ").toString())
        assertEquals("http://127.0.0.1:8000/", accountOrigin("http://127.0.0.1:8000").toString())
    }

    @Test fun rejectsInsecureRemoteAndAmbiguousOrigins() {
        listOf("http://gateway.example", "https://user@gateway.example", "https://gateway.example/path",
            "https://gateway.example?origin=other", "https://gateway.example:70000").forEach {
            assertThrows(IllegalArgumentException::class.java) { accountOrigin(it) }
        }
    }

    @Test fun activatesOnlyOnTheSelectedGateway() {
        val gateway = accountOrigin("https://gateway.example:8443")
        assertEquals("https://gateway.example:8443/account/activate", verificationPage(gateway, "/account/activate").toString())
        listOf("//other.example/activate", "http://gateway.example:8443", "https://gateway.example:444",
            "https://user@gateway.example:8443", "javascript:alert(1)").forEach {
            assertThrows(IllegalArgumentException::class.java) { verificationPage(gateway, it) }
        }
    }
}
