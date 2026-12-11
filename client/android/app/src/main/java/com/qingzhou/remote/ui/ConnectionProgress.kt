package com.qingzhou.remote.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.Event
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp

/** 连接由进程级引擎持有，Activity 重建期间仍须接收成功、失败和取消事件。 */
internal object ConnectionProgressState {
    private val engine = Engine.instance
    var stages by mutableStateOf(emptyList<String>())
        private set
    var failure by mutableStateOf<Event.Failed?>(null)
        private set
    var cancelling by mutableStateOf(false)
        private set
    var path by mutableStateOf("")
        private set

    init {
        CoroutineScope(Dispatchers.Main.immediate).launch {
            engine.events.collect { event ->
                when (event) {
                    is Event.Connecting -> if (event.stage != stages.lastOrNull()) stages = stages + event.stage
                    is Event.Failed -> {
                        if (stages.isNotEmpty()) failure = event
                        cancelling = false
                    }
                    is Event.Connected -> {
                        clear()
                        path = event.path
                    }
                    is Event.Ended -> clear()
                    else -> Unit
                }
            }
        }
    }

    fun connect(peer: String, password: String) {
        if (stages.isNotEmpty() && failure == null) return
        failure = null
        stages = listOf("正在连接设备")
        engine.connect(peer, password)
    }

    fun leave() {
        if (failure != null) clear() else if (!cancelling) {
            cancelling = true
            engine.disconnect()
        }
    }

    private fun clear() {
        stages = emptyList()
        failure = null
        cancelling = false
        path = ""
    }
}

@Composable
internal fun ConnectionProgress(
    peer: String,
    stages: List<String>,
    failure: Event.Failed?,
    cancelling: Boolean,
    direct: Boolean,
    onLeave: () -> Unit,
    onRetry: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val history = rememberScrollState()
    val clipboard = LocalClipboardManager.current
    var copyStatus by remember(failure) { mutableStateOf<String?>(null) }
    LaunchedEffect(history.maxValue) { history.scrollTo(history.maxValue) }
    Box(Modifier.fillMaxSize().padding(horizontal = 20.dp), contentAlignment = Alignment.Center) {
        Column(Modifier.widthIn(max = 520.dp).fillMaxWidth().padding(vertical = 12.dp)) {
            Text(peer, style = MaterialTheme.typography.labelLarge, fontFamily = FontFamily.Monospace)
            Text(if (failure == null) "建立远程会话" else "连接失败", style = MaterialTheme.typography.headlineMedium)
            Spacer(Modifier.height(16.dp))
            Surface(
                Modifier.fillMaxWidth().weight(1f, fill = false),
                shape = PanelShape,
                border = BorderStroke(1.dp, colors.outlineVariant),
            ) {
                Column(Modifier.verticalScroll(history).padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    stages.forEachIndexed { index, stage ->
                        val active = index == stages.lastIndex && failure == null
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            Box(Modifier.size(18.dp), contentAlignment = Alignment.Center) {
                                if (active) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                                else Box(Modifier.size(6.dp).background(colors.outline, CircleShape))
                            }
                            Text(stage, color = if (active) colors.primary else colors.onSurfaceVariant,
                                modifier = if (active) Modifier.semantics { liveRegion = LiveRegionMode.Polite } else Modifier)
                        }
                    }
                    if (failure != null) {
                        val reason = failure.reason.ifBlank { "连接未建立，客户端未收到具体原因。" }
                        Text(reason, color = colors.error, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                        connectionFailureHelp(failure.reason, direct)?.let { Text(it) }
                    } else if (!cancelling) {
                        val help = when (stages.lastOrNull()) {
                            "正在联系对方" -> "如果对方收到连接请求，请让对方在轻舟中选择「接受」。"
                            "正在等待对方批准" -> "请让对方在轻舟的连接请求中选择「接受」。"
                            "已批准，正在等待首帧" -> "请让对方保持设备唤醒，并确认轻舟正在共享屏幕。"
                            else -> null
                        }
                        help?.let { Text(it) }
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
            if (failure != null) {
                OutlinedButton(shape = ControlShape, modifier = Modifier.fillMaxWidth(), onClick = {
                    val method = if (direct) "局域网直连" else "设备 ID"
                    val stage = failure.routeStage ?: "暂无记录"
                    val report = "轻舟远程连接诊断（Android）\n连接方式：$method\n失败阶段：$stage"
                    copyStatus = runCatching { clipboard.setText(AnnotatedString(report)) }.fold(
                        onSuccess = { "已复制脱敏诊断" },
                        onFailure = { "复制诊断失败" },
                    )
                }) { Text("复制诊断") }
                copyStatus?.let {
                    Text(it, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(shape = ControlShape, onClick = onLeave, enabled = !cancelling) {
                    Text(if (failure != null) "返回修改" else if (cancelling) "正在取消…" else "取消连接")
                }
                if (failure != null) Button(shape = ControlShape, onClick = onRetry) { Text("重新连接") }
            }
        }
    }
}

// 信令查询失败可能带有节点地址前缀。
private fun connectionFailureHelp(reason: String, direct: Boolean): String? = when (reason.substringAfterLast('：')) {
    "局域网地址不可达，请检查地址和防火墙" ->
        "请让对方打开轻舟并重新发来当前的直连地址和端口，确认两台设备所在的网络可以互通。"
    "对方未在此节点上线", "对方未在可信信令节点上线", "对方不在线" ->
        "请让对方打开轻舟，核对对方当前显示的设备 ID，再重新连接。"
    "未收到对方的批准或首帧，请检查被控端" ->
        "重试后，请让对方在轻舟的连接请求中选择「接受」。"
    "对方已批准，但未收到首帧，请检查被控端的屏幕共享状态" ->
        "请让对方保持设备唤醒，再重新连接。"
    "已连接，但收不到对方画面" ->
        "重试时，请让对方保持设备唤醒，并确认轻舟开始共享屏幕。"
    "连接超时" -> if (direct) "请核对地址和端口，确认电脑端的轻舟正在运行、两台设备可以互通。" else null
    else -> null
}
