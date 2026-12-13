package com.qingzhou.remote.ui

import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.net.HttpURLConnection
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.runInterruptible
import kotlinx.coroutines.withContext
import kotlin.coroutines.coroutineContext

internal class UpdateTransfer(private val open: () -> HttpURLConnection) {
    suspend fun download(file: File, size: Long, hash: String, progress: (Int) -> Unit) {
        UpdatePolicy.validateMetadata(size, hash)
        if (size >= 4L * 1024 * 1024) {
            try {
                downloadRanges(file, size, progress)
                verify(file, size, hash)
                return
            } catch (_: IOException) {
                coroutineContext.ensureActive()
            } catch (_: IllegalArgumentException) {
                coroutineContext.ensureActive()
            }
        }

        progress(0)
        withContext(Dispatchers.IO) {
            val job = coroutineContext
            runInterruptible {
                request { connection ->
                    require(connection.responseCode == HttpURLConnection.HTTP_OK)
                    requireIdentity(connection)
                    val length = connection.contentLengthLong
                    require(length == -1L || length == size)
                    connection.inputStream.use { input ->
                        file.outputStream().use { output ->
                            UpdatePolicy.copyVerified(input, output, size, hash) { bytes ->
                                job.ensureActive()
                                progress((bytes * 100 / size).toInt())
                            }
                        }
                    }
                }
            }
        }
    }

    private suspend fun downloadRanges(file: File, size: Long, progress: (Int) -> Unit) = coroutineScope {
        val etag = runInterruptible(Dispatchers.IO) {
            request("bytes=0-0") { connection ->
                requireRange(connection, 0, 0, size)
                val validator = requireNotNull(connection.getHeaderField("ETag"))
                require(strongEtag.matches(validator))
                connection.inputStream.use { require(it.read() >= 0 && it.read() == -1) }
                validator
            }
        }
        withContext(Dispatchers.IO) { RandomAccessFile(file, "rw").use { it.setLength(size) } }
        val progressLock = Any()
        var downloaded = 0L
        val parts = 4
        (0 until parts).map { part ->
            async(Dispatchers.IO) {
                val job = coroutineContext
                val first = size * part / parts
                val last = size * (part + 1) / parts - 1
                runInterruptible {
                    request("bytes=$first-$last", etag) { connection ->
                        requireRange(connection, first, last, size)
                        require(connection.getHeaderField("ETag") == etag)
                        connection.inputStream.use { input ->
                            RandomAccessFile(file, "rw").use { output ->
                                output.seek(first)
                                val buffer = ByteArray(64 * 1024)
                                var remaining = last - first + 1
                                while (remaining > 0) {
                                    job.ensureActive()
                                    val count = input.read(buffer, 0, minOf(remaining, buffer.size.toLong()).toInt())
                                    require(count > 0)
                                    output.write(buffer, 0, count)
                                    remaining -= count
                                    synchronized(progressLock) {
                                        downloaded += count
                                        progress((downloaded * 100 / size).toInt())
                                    }
                                }
                                require(input.read() == -1)
                            }
                        }
                    }
                }
            }
        }.awaitAll()
    }

    private fun requireRange(connection: HttpURLConnection, first: Long, last: Long, size: Long) {
        require(connection.responseCode == HttpURLConnection.HTTP_PARTIAL)
        requireIdentity(connection)
        require(connection.getHeaderField("Content-Range") == "bytes $first-$last/$size")
        val length = connection.contentLengthLong
        require(length == -1L || length == last - first + 1)
    }

    private fun requireIdentity(connection: HttpURLConnection) {
        val encoding = connection.contentEncoding
        require(encoding == null || encoding.equals("identity", ignoreCase = true))
    }

    private inline fun <T> request(range: String? = null, etag: String? = null,
                                   read: (HttpURLConnection) -> T): T {
        val connection = open()
        try {
            if (range != null) connection.setRequestProperty("Range", range)
            if (etag != null) connection.setRequestProperty("If-Range", etag)
            return read(connection)
        } finally {
            connection.disconnect()
        }
    }

    companion object {
        private val strongEtag = Regex("\"[!#-~\u0080-\u00ff]*\"")

        suspend fun verify(file: File, size: Long, hash: String) = withContext(Dispatchers.IO) {
            val job = coroutineContext
            runInterruptible {
                require(file.isFile && file.length() == size)
                file.inputStream().use { input ->
                    UpdatePolicy.copyVerified(input, UpdatePolicy.discard, size, hash) { job.ensureActive() }
                }
            }
        }
    }
}
