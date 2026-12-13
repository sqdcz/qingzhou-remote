package com.qingzhou.remote.ui

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import java.io.File
import java.net.URI
import javax.net.ssl.HttpsURLConnection
import kotlinx.coroutines.ensureActive
import org.json.JSONObject
import kotlin.coroutines.coroutineContext

internal data class AndroidUpdate(val version: String, val uri: URI, val size: Long, val hash: String)

internal object AndroidUpdater {
    private fun <T> get(uri: URI, read: (HttpsURLConnection) -> T): T {
        val connection = UpdatePolicy.officialUrl(uri.toASCIIString()).toURL().openConnection() as HttpsURLConnection
        try {
            connection.instanceFollowRedirects = false
            connection.useCaches = false
            connection.connectTimeout = 10_000
            connection.readTimeout = 20_000
            connection.setRequestProperty("Accept-Encoding", "identity")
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

    suspend fun download(context: Context, update: AndroidUpdate, progress: (Int) -> Unit): File {
        val jobContext = coroutineContext
        val directory = File(context.cacheDir, "app-updates").apply { mkdirs() }
        directory.listFiles()?.filter { System.currentTimeMillis() - it.lastModified() > 86_400_000L }
            ?.forEach { it.delete() }
        val file = File.createTempFile("qingzhou-", ".apk", directory)
        try {
            get(update.uri) { connection ->
                val length = connection.contentLengthLong
                require(length == -1L || length == update.size)
                connection.inputStream.use { input ->
                    file.outputStream().use { output ->
                        UpdatePolicy.copyVerified(input, output, update.size, update.hash) { bytes ->
                            jobContext.ensureActive()
                            progress((bytes * 100 / update.size).toInt())
                        }
                    }
                }
            }
            verifyArchive(context, file, update)
            return file
        } catch (e: Exception) {
            file.delete()
            throw e
        }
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

    fun requestInstall(context: Context, file: File): Boolean {
        require(file.isFile)
        if (!context.packageManager.canRequestPackageInstalls()) {
            context.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}")))
            return false
        }
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
        context.startActivity(Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        })
        return true
    }
}
