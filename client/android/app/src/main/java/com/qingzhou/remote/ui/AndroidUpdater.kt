package com.qingzhou.remote.ui

import android.content.Context
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Build
import java.io.File
import java.net.URI
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject

internal data class AndroidUpdate(val version: String, val uri: URI, val size: Long, val hash: String)

internal object AndroidUpdater {
    private fun open(uri: URI): HttpsURLConnection {
        return (UpdatePolicy.officialUrl(uri.toASCIIString()).toURL().openConnection() as HttpsURLConnection).apply {
            instanceFollowRedirects = false
            useCaches = false
            connectTimeout = 10_000
            readTimeout = 20_000
            setRequestProperty("Accept-Encoding", "identity")
        }
    }

    private fun <T> get(uri: URI, read: (HttpsURLConnection) -> T): T {
        val connection = open(uri)
        try {
            require(connection.responseCode == 200)
            return read(connection)
        } finally {
            connection.disconnect()
        }
    }

    fun check(current: String): AndroidUpdate? {
        val manifest = get(URI(UpdatePolicy.MANIFEST)) { connection ->
            connection.inputStream.bufferedReader().use { reader ->
                val text = StringBuilder()
                val buffer = CharArray(4096)
                while (true) {
                    val count = reader.read(buffer)
                    if (count < 0) break
                    require(text.length + count <= 64 * 1024)
                    text.append(buffer, 0, count)
                }
                JSONObject(text.toString())
            }
        }
        val version = manifest.get("version") as String
        if (!UpdatePolicy.newer(version, current)) return null
        val apk = manifest.getJSONObject("packages").getJSONObject("android")
        val size = apk.get("size")
        require(size is Int || size is Long)
        val update = AndroidUpdate(version, UpdatePolicy.officialUrl(apk.get("url") as String),
            (size as Number).toLong(), apk.get("sha256") as String)
        UpdatePolicy.validateMetadata(update.size, update.hash)
        return update
    }

    suspend fun prepare(context: Context, update: AndroidUpdate, progress: (Int) -> Unit): File =
        withContext(Dispatchers.IO) {
            val file = cachedFile(context, update)
            val directory = requireNotNull(file.parentFile)
            check(directory.isDirectory || directory.mkdirs())
            val entries = directory.listFiles().orEmpty()
            val candidates = listOf(file) + entries.filter {
                it != file && legacyName.matches(it.name) && it.length() == update.size
            }
            for (cached in candidates.filter(File::isFile)) {
                try {
                    verifyApk(context, cached, update)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    if (cached == file) cached.delete()
                    continue
                }
                check(cached == file || cached.renameTo(file))
                file.setLastModified(System.currentTimeMillis())
                return@withContext file
            }
            val expiredAt = System.currentTimeMillis() - 86_400_000L
            entries.filter { it.lastModified() < expiredAt }.forEach { it.delete() }

            val temporary = File.createTempFile("qingzhou-", ".part.apk", directory)
            try {
                UpdateTransfer { open(update.uri) }.download(temporary, update.size, update.hash, progress)
                verifyArchive(context, temporary, update)
                check(temporary.renameTo(file))
                file
            } finally {
                temporary.delete()
            }
        }

    private fun cachedFile(context: Context, update: AndroidUpdate): File {
        UpdatePolicy.validateMetadata(update.size, update.hash)
        return File(File(context.cacheDir, "app-updates"), "qingzhou-${update.hash}.apk")
    }

    private val legacyName = Regex("qingzhou--?[0-9]{1,20}[.]apk")

    suspend fun verifiedApk(context: Context, update: AndroidUpdate): File = withContext(Dispatchers.IO) {
        cachedFile(context, update).also { verifyApk(context, it, update) }
    }

    private suspend fun verifyApk(context: Context, file: File, update: AndroidUpdate) {
        UpdateTransfer.verify(file, update.size, update.hash)
        verifyArchive(context, file, update)
    }

    @Suppress("DEPRECATION")
    private fun verifyArchive(context: Context, file: File, update: AndroidUpdate) {
        val pm = context.packageManager
        val flags = if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES
            else PackageManager.GET_SIGNATURES
        val installed = pm.getPackageInfo(context.packageName, flags)
        val archive = requireNotNull(pm.getPackageArchiveInfo(file.absolutePath, flags))
        require(archive.packageName == context.packageName && archive.versionName == update.version)
        require(UpdatePolicy.newer(update.version, installed.versionName.orEmpty()))
        fun PackageInfo.code() = if (Build.VERSION.SDK_INT >= 28) longVersionCode else versionCode.toLong()
        require(archive.code() > installed.code())
        fun PackageInfo.signers() = if (Build.VERSION.SDK_INT >= 28) {
            signingInfo?.apkContentsSigners.orEmpty().toSet()
        } else signatures.orEmpty().toSet()
        val trusted = installed.signers()
        require(trusted.isNotEmpty() && archive.signers() == trusted)
    }

}
