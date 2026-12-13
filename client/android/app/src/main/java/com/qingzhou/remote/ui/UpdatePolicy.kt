package com.qingzhou.remote.ui

import java.io.InputStream
import java.io.OutputStream
import java.net.URI
import java.security.MessageDigest

internal object UpdatePolicy {
    const val MANIFEST = "https://xn--eprp19h.xn--0iv.gay/client-update.json"
    private val manifest = URI(MANIFEST)
    private const val NUMBER = "(0|[1-9][0-9]{0,8})"
    private val versionPattern = Regex("$NUMBER[.]$NUMBER[.]$NUMBER(?:-beta[.]$NUMBER)?")

    private fun parts(value: String): List<Int> {
        val match = requireNotNull(versionPattern.matchEntire(value))
        return match.groupValues.drop(1).map { it.toIntOrNull() ?: Int.MAX_VALUE }
    }

    fun newer(candidate: String, current: String): Boolean {
        val next = parts(candidate)
        val installed = parts(current)
        for (i in next.indices) {
            if (next[i] != installed[i]) return next[i] > installed[i]
        }
        return false
    }

    fun officialUrl(value: String): URI {
        val uri = manifest.resolve(value)
        require(uri.scheme == "https" && uri.host == manifest.host && uri.port in listOf(-1, 443))
        require(uri.rawUserInfo == null && uri.rawFragment == null && !uri.isOpaque)
        return uri
    }

    fun validateMetadata(size: Long, hash: String) {
        require(size in 1L..512L * 1024 * 1024 && hash.matches(Regex("[a-f0-9]{64}")))
    }

    val discard = object : OutputStream() {
        override fun write(value: Int) = Unit
        override fun write(buffer: ByteArray, offset: Int, length: Int) = Unit
    }

    fun copyVerified(input: InputStream, output: OutputStream, size: Long, hash: String,
                     progress: (Long) -> Unit) {
        validateMetadata(size, hash)
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val count = input.read(buffer)
            if (count < 0) break
            total += count
            require(total <= size)
            digest.update(buffer, 0, count)
            output.write(buffer, 0, count)
            progress(total)
        }
        require(total == size && digest.digest().joinToString("") { "%02x".format(it) } == hash)
    }
}
