package com.qingzhou.remote.ui

import java.net.HttpURLConnection
import java.net.URI
import java.security.MessageDigest
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class UpdateTransferTest {
    @get:Rule
    val files = TemporaryFolder()

    private val bytes = ByteArray(4 * 1024 * 1024 + 17) { (it % 251).toByte() }
    private val hash = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    @Test
    fun fourRangesRunConcurrentlyAndCoverTheWholeFile() = runBlocking {
        val progress = mutableListOf<Int>()
        val file = files.newFile()
        val workers = CountDownLatch(4)
        serve(beforePart = {
            workers.countDown()
            check(workers.await(10, TimeUnit.SECONDS))
        }) { transfer, requests ->
            transfer.download(file, bytes.size.toLong(), hash, progress::add)
            assertEquals(5, requests.size)
            assertEquals(1, requests.count { it == "bytes=0-0" })
            assertTrue(requests.none { it == "full" })
        }
        assertArrayEquals(bytes, file.readBytes())
        assertTrue(progress.zipWithNext().all { (first, next) -> first <= next })
        assertEquals(100, progress.last())
    }

    @Test
    fun ignoresRangeSupportWhenTheServerReturnsAWholeFile() = runBlocking {
        val file = files.newFile()
        serve(ignoreRange = true) { transfer, requests ->
            transfer.download(file, bytes.size.toLong(), hash) {}
            assertEquals(listOf("bytes=0-0", "full"), requests.toList())
        }
        assertArrayEquals(bytes, file.readBytes())
    }

    @Test
    fun fallsBackWhenAValidatorOrContentRangeChanges() = runBlocking {
        for (header in listOf("ETag", "Content-Range")) {
            val file = files.newFile()
            serve(badHeader = header) { transfer, requests ->
                transfer.download(file, bytes.size.toLong(), hash) {}
                assertEquals("full", requests.last())
                assertEquals(1, requests.count { it == "full" })
            }
            assertArrayEquals(bytes, file.readBytes())
        }
    }

    @Test
    fun hashesTheAssembledFileAndRetriesACorruptedRange() = runBlocking {
        val file = files.newFile()
        serve(corruptRanges = true) { transfer, requests ->
            transfer.download(file, bytes.size.toLong(), hash) {}
            assertEquals(6, requests.size)
            assertEquals("full", requests.last())
        }
        assertArrayEquals(bytes, file.readBytes())
    }

    @Test
    fun rejectsCorruptedFallbackAndCachedFiles() = runBlocking {
        val file = files.newFile()
        serve(ignoreRange = true, corruptFull = true) { transfer, _ ->
            rejectsInvalidFile { transfer.download(file, bytes.size.toLong(), hash) {} }
        }
        rejectsInvalidFile { UpdateTransfer.verify(file, bytes.size.toLong(), hash) }
        file.writeBytes(bytes)
        UpdateTransfer.verify(file, bytes.size.toLong(), hash)
    }

    @Test
    fun cancellingRangesSkipsFullDownload() = runBlocking {
        val file = files.newFile()
        serve { transfer, requests ->
            val job = launch(start = CoroutineStart.LAZY) {
                transfer.download(file, bytes.size.toLong(), hash) { coroutineContext[Job]?.cancel() }
            }
            job.start()
            job.join()
            assertTrue(job.isCancelled)
            assertTrue(requests.any { it != "bytes=0-0" })
            assertTrue(requests.none { it == "full" })
        }
    }

    private suspend fun rejectsInvalidFile(block: suspend () -> Unit) {
        try {
            block()
            fail("Expected invalid APK bytes to be rejected")
        } catch (_: IllegalArgumentException) {
        }
    }

    private suspend fun serve(
        ignoreRange: Boolean = false,
        badHeader: String? = null,
        corruptRanges: Boolean = false,
        corruptFull: Boolean = false,
        beforePart: () -> Unit = {},
        test: suspend (UpdateTransfer, ConcurrentLinkedQueue<String>) -> Unit,
    ) {
        val requests = ConcurrentLinkedQueue<String>()
        val url = URI("https://updates.example.test/update.apk").toURL()
        val etag = "release".quoted()
        val transfer = UpdateTransfer {
            object : HttpURLConnection(url) {
                private val response by lazy {
                    val range = getRequestProperty("Range")
                    requests.add(range ?: "full")
                    when {
                        range == null || ignoreRange -> {
                            val body = if (corruptFull) corrupted(bytes) else bytes
                            Response(HTTP_OK, body)
                        }
                        range == "bytes=0-0" -> Response(
                            HTTP_PARTIAL, byteArrayOf(bytes[0]), etag, "bytes 0-0/${bytes.size}",
                        )
                        else -> {
                            assertEquals(etag, getRequestProperty("If-Range"))
                            beforePart()
                            val (first, last) = range.removePrefix("bytes=").split("-").map(String::toInt)
                            val total = if (badHeader == "Content-Range") bytes.size + 1 else bytes.size
                            val body = bytes.copyOfRange(first, last + 1)
                            Response(
                                HTTP_PARTIAL,
                                if (corruptRanges) corrupted(body) else body,
                                if (badHeader == "ETag") "different".quoted() else etag,
                                "bytes $first-$last/$total",
                            )
                        }
                    }
                }

                override fun connect() = Unit
                override fun disconnect() = Unit
                override fun usingProxy() = false
                override fun getResponseCode() = response.code
                override fun getInputStream() = response.body.inputStream()
                override fun getHeaderField(name: String): String? = when (name) {
                    "ETag" -> response.etag
                    "Content-Range" -> response.range
                    "Content-Length" -> response.body.size.toString()
                    else -> null
                }
            }
        }
        test(transfer, requests)
    }

    private data class Response(
        val code: Int,
        val body: ByteArray,
        val etag: String? = null,
        val range: String? = null,
    )

    private fun String.quoted() = '"' + this + '"'

    private fun corrupted(bytes: ByteArray): ByteArray = bytes.copyOf().apply { this[0] = 127 }
}
