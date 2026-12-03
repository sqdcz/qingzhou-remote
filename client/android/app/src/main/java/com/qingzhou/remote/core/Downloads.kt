package com.qingzhou.remote.core

import android.content.ContentValues
import android.content.Context
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream

/**
 * 把收到的文件放进系统「下载」目录（Downloads），而不是 App 的私有目录。
 *
 * 为什么不能直接写路径：
 * Android 10（API 29）起启用了分区存储，应用不能再往 `Downloads` 这类公共目录
 * 直接写文件。Android 10+ 必须走 MediaStore 拿一个 `content://` uri 再往里写；
 * Android 9 及以下没有分区存储，直接写公共目录路径 + 通知相册扫描即可。
 *
 * 为什么先落私有目录再搬：
 * 接收过程中分片是边收边写的，一条流写一半 App 被杀了就是半个文件。
 * 私有目录里那半个文件至少删得掉（卸载即清），放进公共目录的半个文件
 * 用户会永远看到它。所以先在私有目录收完，成功了再搬进「下载」，
 * 搬完删掉私有目录里的临时文件。
 */
object Downloads {

    /**
     * 把 [src] 搬进系统「下载」目录。
     *
     * @param src  已经收完的临时文件
     * @param name 显示名（已清洗过，不含路径分隔符）
     * @return 成功时返回可分享的 uri 与一句给用户看的说明；失败返回错误原因
     */
    fun saveToPublic(ctx: Context, src: File, name: String): Result<Uri> {
        if (!src.exists()) {
            return Result.failure(IllegalStateException("临时文件不见了"))
        }
        val mime = guessMime(name)
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            saveViaMediaStore(ctx, src, name, mime)
        } else {
            saveLegacy(ctx, src, name, mime)
        }
    }

    /** Android 10+：MediaStore 写入公共 Downloads */
    private fun saveViaMediaStore(ctx: Context, src: File, name: String, mime: String): Result<Uri> {
        val resolver = ctx.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, name)
            put(MediaStore.Downloads.MIME_TYPE, mime)
            put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
            // IS_PENDING：写入期间对其他应用不可见，写完再放出来。
            // 不这么做的话，下载工具 / 相册可能在半个文件上就开始干活
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
            ?: return Result.failure(IllegalStateException("无法在「下载」目录创建文件"))

        val ok = try {
            resolver.openOutputStream(uri)?.use { out ->
                FileInputStream(src).use { input -> input.copyTo(out, 64 * 1024) }
            } != null
        } catch (e: Exception) {
            false
        }
        if (!ok) {
            resolver.delete(uri, null, null)
            return Result.failure(IllegalStateException("写入「下载」目录失败"))
        }
        // 放开 pending，文件才真正出现在「下载」里
        resolver.update(uri, ContentValues().apply {
            put(MediaStore.Downloads.IS_PENDING, 0)
        }, null, null)
        src.delete()
        return Result.success(uri)
    }

    /** Android 9 及以下：直接写公共目录，再让媒体库扫一下 */
    @Suppress("DEPRECATION")
    private fun saveLegacy(ctx: Context, src: File, name: String, mime: String): Result<Uri> {
        val dir = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        if (!dir.exists() && !dir.mkdirs()) {
            return Result.failure(IllegalStateException("「下载」目录不可写"))
        }
        var dst = File(dir, name)
        var i = 1
        // 重名不要覆盖人家的文件，换个名字：(1)、(2)…
        val stem = name.substringBeforeLast('.', name)
        val ext = if (name.contains('.')) name.substring(name.lastIndexOf('.')) else ""
        while (dst.exists()) {
            dst = File(dir, "$stem($i)$ext")
            i++
        }
        return try {
            FileOutputStream(dst).use { out ->
                FileInputStream(src).use { input -> input.copyTo(out, 64 * 1024) }
            }
            src.delete()
            MediaScannerConnection.scanFile(ctx, arrayOf(dst.absolutePath), arrayOf(mime), null)
            Result.success(Uri.fromFile(dst))
        } catch (e: Exception) {
            dst.delete()
            Result.failure(IllegalStateException("写入「下载」目录失败：${e.message}"))
        }
    }

    /** 常见类型给个像样的 MIME，系统才知道用什么打开 */
    fun guessMime(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "gif" -> "image/gif"
        "webp" -> "image/webp"
        "pdf" -> "application/pdf"
        "txt", "log", "md" -> "text/plain"
        "json" -> "application/json"
        "zip" -> "application/zip"
        "apk" -> "application/vnd.android.package-archive"
        "mp4" -> "video/mp4"
        "mp3" -> "audio/mpeg"
        "doc" -> "application/msword"
        "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        "xls" -> "application/vnd.ms-excel"
        "xlsx" -> "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        "ppt" -> "application/vnd.ms-powerpoint"
        "pptx" -> "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        else -> "application/octet-stream"
    }
}
