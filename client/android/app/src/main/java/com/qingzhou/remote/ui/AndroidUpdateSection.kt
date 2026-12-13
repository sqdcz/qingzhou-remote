package com.qingzhou.remote.ui

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import java.io.File
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal fun AndroidUpdateSection(current: String) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var update by remember { mutableStateOf<AndroidUpdate?>(null) }
    var ready by remember { mutableStateOf<File?>(null) }
    var busy by remember { mutableStateOf(false) }
    var status by remember { mutableStateOf("") }
    var progress by remember { mutableIntStateOf(0) }
    val candidate = update
    val file = ready
    Button(shape = ControlShape, modifier = Modifier.fillMaxWidth(), enabled = !busy, onClick = {
        busy = true
        scope.launch {
            try {
                when {
                    candidate == null -> {
                        update = withContext(Dispatchers.IO) { AndroidUpdater.check(current) }
                        status = if (update == null) "已是最新版本" else "发现新版本 ${update?.version}"
                    }
                    file == null -> {
                        progress = 0
                        ready = withContext(Dispatchers.IO) {
                            AndroidUpdater.download(context, candidate) { progress = it }
                        }
                        status = "版本 ${candidate.version} 已通过校验，安装需在系统界面确认。"
                    }
                    AndroidUpdater.requestInstall(context, file) -> status = "请在系统界面确认安装。"
                    else -> status = "如需安装，请允许轻舟安装应用，然后返回此页再次点安装。"
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                status = when {
                    candidate == null -> "检查更新失败，请稍后重试。"
                    file == null -> "下载或校验失败，已停止更新。请重新检查。"
                    else -> "无法打开安装界面，请检查安装权限或重新下载。"
                }
                ready = null
                update = null
            } finally {
                busy = false
            }
        }
    }) {
        Text(when {
            busy && candidate == null -> "正在检查更新…"
            busy && file == null -> if (progress == 100) "正在校验…" else "正在下载 $progress%"
            file != null -> "安装更新"
            candidate != null -> "下载更新（%.1f MB）".format(Locale.ROOT, candidate.size / 1_000_000.0)
            else -> "检查软件更新"
        })
    }
    if (status.isNotEmpty() && !busy) Text(status, style = MaterialTheme.typography.bodySmall)
}
