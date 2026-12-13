package com.qingzhou.remote.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal fun AndroidUpdateSection(current: String) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val updateStatus by AndroidUpdateService.status.collectAsStateWithLifecycle()
    var update by remember { mutableStateOf<AndroidUpdate?>(null) }
    var checking by remember { mutableStateOf(false) }
    var pendingPermission by remember { mutableStateOf<AndroidUpdate?>(null) }
    var notificationPermissionAsked by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf("") }
    val downloading = updateStatus as? AndroidUpdateStatus.Downloading
    val ready = updateStatus as? AndroidUpdateStatus.Ready
    val candidate = update

    fun start(candidate: AndroidUpdate) {
        try {
            AndroidUpdateService.start(context, candidate)
        } catch (_: Exception) {
            message = "无法启动更新下载，请稍后重试。"
        }
    }

    val requestNotifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        pendingPermission?.let { start(it) }
        pendingPermission = null
    }
    Button(
        shape = ControlShape,
        modifier = Modifier.fillMaxWidth(),
        enabled = !checking && downloading == null && pendingPermission == null,
        onClick = {
            message = ""
            when {
                ready != null -> context.startActivity(AndroidUpdateInstallActivity.intent(context, ready.update))
                candidate == null -> {
                    checking = true
                    scope.launch {
                        try {
                            update = withContext(Dispatchers.IO) { AndroidUpdater.check(current) }
                            message = if (update == null) "已是最新版本" else "发现新版本 ${update?.version}"
                        } catch (e: CancellationException) {
                            throw e
                        } catch (_: Exception) {
                            message = "检查更新失败，请稍后重试。"
                        } finally {
                            checking = false
                        }
                    }
                }
                Build.VERSION.SDK_INT >= 33 && !notificationPermissionAsked &&
                    ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
                    PackageManager.PERMISSION_GRANTED -> {
                    notificationPermissionAsked = true
                    pendingPermission = candidate
                    requestNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
                else -> start(candidate)
            }
        },
    ) {
        Text(when {
            checking -> "正在检查更新…"
            downloading?.progress == 100 -> "正在校验…"
            downloading != null -> "正在下载 ${downloading.progress}%"
            ready != null -> "安装更新"
            candidate != null -> "下载更新（%.1f MB）".format(Locale.ROOT, candidate.size / 1_000_000.0)
            else -> "检查软件更新"
        })
    }
    if (downloading != null) {
        OutlinedButton(shape = ControlShape, modifier = Modifier.fillMaxWidth(),
            onClick = { AndroidUpdateService.cancel(context) }) {
            Text("取消下载")
        }
    }
    val status = message.ifEmpty {
        when (updateStatus) {
            is AndroidUpdateStatus.Ready -> "安装包已通过校验，请在系统界面确认安装。"
            AndroidUpdateStatus.Cancelled -> "已取消下载。"
            AndroidUpdateStatus.Failed -> "下载或校验失败，请重试。"
            else -> ""
        }
    }
    if (status.isNotEmpty() && !checking && downloading == null) {
        Text(status, style = MaterialTheme.typography.bodySmall)
    }
}
