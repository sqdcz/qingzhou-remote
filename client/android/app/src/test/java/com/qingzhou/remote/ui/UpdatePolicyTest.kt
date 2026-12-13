package com.qingzhou.remote.ui

import org.junit.Test

class UpdatePolicyTest {
    @Test fun validatesUpdates() {
        with(UpdatePolicy) {
            check(newer("1.0.1-beta.24", "1.0.1-beta.9"))
            check(!newer("1.0.1-beta.24", "1.0.1-beta.24"))
            check(newer("1.0.1", "1.0.1-beta.24"))
            check(!newer("1.0.1-beta.24", "1.0.1"))
            check(!newer("1.0.1-beta.24", "1.0.2-beta.1"))
            check(runCatching { newer("1.0.1-beta.024", "1.0.1") }.isFailure)
            check(officialUrl("previews/v1/app.apk").toString() == MANIFEST.substringBeforeLast("/") + "/previews/v1/app.apk")
            for (url in listOf("http://xn--eprp19h.xn--0iv.gay/x", "//evil.example/a", "https://xn--eprp19h.xn--0iv.gay:8080/x", "https://xn--eprp19h.xn--0iv.gay@evil.example/a", "file:///a")) {
                check(runCatching { officialUrl(url) }.isFailure)
            }
            val hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            fun copy(data: String) = copyVerified(data.byteInputStream(), java.io.ByteArrayOutputStream(), 3, hash) {}
            copy("abc")
            for (s in listOf("abcd", "ab", "abd")) check(runCatching { copy(s) }.isFailure)
            check(runCatching { validateMetadata(3, hash.uppercase()) }.isFailure)
            check(runCatching { validateMetadata(-1, hash) }.isFailure)
        }
    }
}
