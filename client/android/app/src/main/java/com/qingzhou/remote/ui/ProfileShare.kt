package com.qingzhou.remote.ui

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.common.BitMatrix
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import com.qingzhou.remote.NodePlan
import java.util.Base64
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal fun invitationLink(json: String): String = "qingzhou://profile/v1/" +
    Base64.getUrlEncoder().withoutPadding().encodeToString(json.toByteArray(Charsets.UTF_8))

internal fun invitationQr(link: String): BitMatrix {
    require(link.toByteArray(Charsets.UTF_8).size <= 2331) { "配置超过二维码容量，请分享邀请链接或导出文件" }
    return QRCodeWriter().encode(link, BarcodeFormat.QR_CODE, 768, 768,
        mapOf(EncodeHintType.ERROR_CORRECTION to ErrorCorrectionLevel.M, EncodeHintType.MARGIN to 4))
}

@Composable
internal fun ProfileShare(plan: NodePlan) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val profile = remember(plan) { runCatching { plan.exportProfile() } }
    val json = profile.getOrNull()
    if (json == null) {
        Text(profile.exceptionOrNull()?.message ?: "配置无法导出", color = MaterialTheme.colorScheme.error)
        return
    }
    val link = remember(json) { invitationLink(json) }
    var error by remember(plan) { mutableStateOf("") }
    var showQr by rememberSaveable(link) { mutableStateOf(false) }
    var pendingFile by rememberSaveable { mutableStateOf("") }
    val file = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        val content = pendingFile
        pendingFile = ""
        if (uri != null && content.isNotEmpty()) scope.launch {
            runCatching { withContext(Dispatchers.IO) {
                requireNotNull(context.contentResolver.openOutputStream(uri, "wt")) { "无法写入配置文件" }
                    .bufferedWriter(Charsets.UTF_8).use { it.write(content) }
            } }.onFailure { error = it.message ?: "导出失败" }
        }
    }
    Text("分享当前配置", style = MaterialTheme.typography.titleSmall)
    TextButton(onClick = {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
        runCatching { context.startActivity(Intent.createChooser(send, "分享邀请链接")) }
            .onFailure { error = it.message ?: "无法分享" }
    }) { Text("分享邀请链接") }
    TextButton(onClick = { pendingFile = json; file.launch("qingzhou-profile.json") }) { Text("导出配置 JSON 文件") }
    if (link.length <= 2331) TextButton(onClick = { showQr = true }) { Text("显示二维码") }
    else Text("配置超过二维码容量，可分享链接或文件。")
    if (error.isNotBlank()) Text(error, color = MaterialTheme.colorScheme.error)
    if (showQr) {
        var image by remember(link) { mutableStateOf<Bitmap?>(null) }
        LaunchedEffect(link) {
            runCatching { withContext(Dispatchers.Default) {
                val matrix = invitationQr(link)
                val pixels = IntArray(matrix.width * matrix.height) { i ->
                    if (matrix[i % matrix.width, i / matrix.width]) Color.BLACK else Color.WHITE
                }
                Bitmap.createBitmap(pixels, matrix.width, matrix.height, Bitmap.Config.ARGB_8888)
            } }.onSuccess { image = it }.onFailure { error = it.message ?: "无法生成二维码"; showQr = false }
        }
        AlertDialog(onDismissRequest = { showQr = false }, title = { Text(plan.name) }, text = {
            image?.let { Image(it.asImageBitmap(), "节点配置二维码", Modifier.fillMaxWidth().aspectRatio(1f)) }
                ?: CircularProgressIndicator()
        }, confirmButton = { TextButton(onClick = { showQr = false }) { Text("关闭") } })
    }
}
