package com.qingzhou.remote.ui

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.io.IOException
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.URI
import java.security.MessageDigest
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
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
        val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val executor = Executors.newFixedThreadPool(5)
        server.executor = executor
        server.createContext("/update.apk") { exchange ->
            try {
                val range = exchange.requestHeaders.getFirst("Range")
                requests.add(range ?: "full")
                val etag = "\"release\""
                when {
                    range == null || ignoreRange -> {
                        val body = if (corruptFull) corrupted(bytes) else bytes
                        exchange.send(200, body)
                    }
                    range == "bytes=0-0" -> {
                        exchange.responseHeaders.set("ETag", etag)
                        exchange.responseHeaders.set("Content-Range", "bytes 0-0/${bytes.size}")
                        exchange.send(206, byteArrayOf(bytes[0]))
                    }
                    exchange.requestHeaders.getFirst("If-Range") != etag -> exchange.send(412, byteArrayOf(0))
                    else -> {
                        beforePart()
                        val (first, last) = range.removePrefix("bytes=").split("-").map(String::toInt)
                        exchange.responseHeaders.set("ETag", if (badHeader == "ETag") "\"different\"" else etag)
                        val total = if (badHeader == "Content-Range") bytes.size + 1 else bytes.size
                        exchange.responseHeaders.set("Content-Range", "bytes $first-$last/$total")
                        val body = bytes.copyOfRange(first, last + 1)
                        exchange.send(206, if (corruptRanges) corrupted(body) else body)
                    }
                }
            } catch (_: IOException) {
                // The client can close a rejected or cancelled range before the server finishes writing.
            } finally {
                exchange.close()
            }
        }
        server.start()
        try {
            val url = URI("http://127.0.0.1:${server.address.port}/update.apk").toURL()
            test(UpdateTransfer {
                (url.openConnection() as HttpURLConnection).apply {
                    connectTimeout = 2_000
                    readTimeout = 12_000
                }
            }, requests)
        } finally {
            server.stop(0)
            executor.shutdownNow()
        }
    }

    private fun HttpExchange.send(status: Int, body: ByteArray) {
        sendResponseHeaders(status, body.size.toLong())
        responseBody.use { it.write(body) }
    }

    private fun corrupted(bytes: ByteArray): ByteArray = bytes.copyOf().apply { this[0] = 127 }
}
