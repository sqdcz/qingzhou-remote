package com.qingzhou.remote.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import com.qingzhou.remote.core.NativeBridge
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray

private const val OFFICIAL_RELEASE = "https://github.com/moonlight-stream/moonlight-android/releases/tag/v12.2"
internal const val BRIDGE = "127.0.0.1:47989"
internal fun approvedTarget(actual: String, identity: String, direct: () -> String): String {
    check(actual.isNotBlank()) { "未能读取已批准通道的 Sunshine 主机标识" }
    if (identity.isEmpty()) return BRIDGE
    check(actual.equals(identity, ignoreCase = true)) { "轻舟通道终点的 Sunshine 主机标识与已绑定标识不同" }
    return direct().ifEmpty { BRIDGE }
}

private fun Context.moonlightPrefs() = getSharedPreferences("moonlight", Context.MODE_PRIVATE)
internal fun canOpenChannel(connected: Boolean, grants: Map<String, Boolean>?) =
    connected && grants?.get("sunshine_stream") == true

internal fun directAllowed(policy: String) = policy in setOf("automatic", "ordered", "locked_signal")

// Moonlight Android v12.1 and v12.2 export PcView (MAIN/LAUNCHER). Its add-host and game activities are private.
internal fun openMoonlight(context: Context): Result<Unit> = runCatching {
    val launcher = context.packageManager.getLaunchIntentForPackage("com.limelight")
        ?: error("未找到官方 Moonlight Android，请先安装。")
    context.startActivity(launcher)
}

private fun copyAndOpen(context: Context, host: String): String {
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    clipboard.setPrimaryClip(ClipData.newPlainText("Sunshine 主机", host))
    return openMoonlight(context).fold({ "已复制主机地址 $host，在 Moonlight 中点 + 粘贴。" }, { it.message ?: "无法打开 Moonlight" })
}

@Composable
internal fun MoonlightSettings(selectedHost: String? = null, hosts: List<String> = emptyList(), policy: String = "automatic") {
    val context = LocalContext.current
    val prefs = remember { context.moonlightPrefs() }
    var host by remember(selectedHost, hosts) { mutableStateOf(selectedHost ?: hosts.firstOrNull() ?: prefs.getString("host", "").orEmpty()) }
    var identity by remember { mutableStateOf(prefs.getString("identity", "").orEmpty()) }
    var pending by remember(host, policy) { mutableStateOf("") }
    var message by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val currentHost by rememberUpdatedState(host.trim())
    val currentPolicy by rememberUpdatedState(policy)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Moonlight 串流", style = MaterialTheme.typography.titleMedium)
        OutlinedTextField(value = host, onValueChange = { host = it }, singleLine = true,
            label = { Text("Sunshine 主机地址") }, modifier = Modifier.fillMaxWidth())
        Text("已绑定主机标识：" + identity.ifEmpty { "尚未确认" })
        OutlinedButton(shape = ControlShape, enabled = directAllowed(policy) && !busy && host.isNotBlank(), onClick = {
            val target = host.trim(); busy = true; pending = ""; message = "正在读取主机标识…"
            scope.launch {
                try {
                    val result = withContext(Dispatchers.IO) { NativeBridge.nativeSunshineProbe(target) }
                    if (currentHost == target && directAllowed(currentPolicy)) { pending = result; message = "请与受信 Sunshine 主机核对标识" }
                } catch (e: CancellationException) { throw e } catch (e: Exception) { message = e.message ?: "读取失败" } finally { busy = false }
            }
        }) { Text("读取主机标识") }
        if (pending.isNotEmpty() && directAllowed(policy)) {
            Text(pending)
            Button(shape = ControlShape, onClick = { identity = pending; prefs.edit().putString("identity", identity).putString("host", host.trim()).apply(); pending = ""; message = "主机已绑定" }) { Text("确认并绑定此主机") }
        }
        Text("已核对 Moonlight Android 12.1 和 12.2 的启动入口。首次连接请在 Moonlight 点 + 粘贴主机地址，点选主机，将显示的 PIN 输入被控机 Sunshine，再选择应用开始串流。分辨率、码率和帧率请在 Moonlight 设置中调整。")
        val targets = (listOf(host.trim()) + hosts).filter(String::isNotBlank).distinct()
        MoonlightLaunch(0L, targets, policy, identity)
        if (message.isNotEmpty()) Text(message)
    }
}

@Composable
internal fun MoonlightChannel(peer: String, path: String, policy: String, hosts: List<String>, handle: Long, disconnect: () -> Unit) {
    BackHandler(onBack = disconnect)
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Moonlight 串流", style = MaterialTheme.typography.headlineSmall)
        Text(listOf(peer, path).filter(String::isNotBlank).joinToString(" · "))
        Text("电脑已批准串流。请保持轻舟运行。首次打开 Moonlight 后点 + 粘贴地址，在电脑端 Sunshine 输入 PIN，再选择桌面或游戏。已配对时请选择对应主机。")
        MoonlightSessionButton(handle, hosts, policy)
        OutlinedButton(onClick = disconnect, shape = ControlShape) { Text("断开通道") }
    }
}

@Composable
internal fun MoonlightSessionButton(handle: Long, hosts: List<String>, policy: String) {
    MoonlightLaunch(handle, hosts, policy, LocalContext.current.moonlightPrefs().getString("identity", "").orEmpty())
}

@Composable
private fun MoonlightLaunch(handle: Long, hosts: List<String>, policy: String, identity: String) {
    key(handle, hosts, policy, identity) { MoonlightLaunchContent(handle, hosts, policy, identity) }
}

@Composable
private fun MoonlightLaunchContent(handle: Long, hosts: List<String>, policy: String, identity: String) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var target by remember { mutableStateOf("") }
    var message by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    if (!directAllowed(policy)) {
        Text("强制指定中继时已禁用 Moonlight。官方应用会自行选择连接地址。")
        return
    }
    var installed by remember { mutableStateOf(context.packageManager.getLaunchIntentForPackage("com.limelight") != null) }
    LifecycleResumeEffect(context) {
        installed = context.packageManager.getLaunchIntentForPackage("com.limelight") != null
        onPauseOrDispose { }
    }
    if (!installed) {
        Text("请从官方发布页下载 Moonlight Android，并按系统提示确认安装。安装后返回此页。")
        TextButton(onClick = {
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(OFFICIAL_RELEASE))) }
                .onFailure { message = "无法打开官方下载页面" }
        }) { Text("前往 Moonlight 官方下载页") }
        if (message.isNotEmpty()) Text(message)
        return
    }
    suspend fun prepare() {
        busy = true
        message = "正在选择串流线路…"
        target = ""
        try {
            target = withContext(Dispatchers.IO) {
                if (handle == 0L) {
                    NativeBridge.nativeSunshineDirect(JSONArray(hosts).toString(), policy, identity)
                        .also { check(it.isNotEmpty()) { "请确认主机标识和候选地址，或从首页连接设备。" } }
                } else {
                    // Probe the approved bridge before considering a matching bound host.
                    val failure = NativeBridge.nativeStartSunshineStream(handle)
                    check(failure.isEmpty()) { failure }
                    val actual = NativeBridge.nativeSunshineProbe(BRIDGE)
                    approvedTarget(actual, identity) {
                        NativeBridge.nativeSunshineDirect(JSONArray(hosts).toString(), policy, actual)
                    }
                }
            }
            message = "已选择 $target"
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            message = e.message ?: "无法连接 Sunshine"
        } finally {
            busy = false
        }
    }
    if (handle != 0L) LaunchedEffect(handle) { prepare() }
    if (target.isEmpty() && !busy) {
        OutlinedButton(shape = ControlShape, onClick = { scope.launch { prepare() } }) {
            Text(if (handle == 0L) "选择 Moonlight 串流线路" else "重试通道")
        }
    }
    if (target.isNotEmpty()) Button(shape = ControlShape, onClick = { message = copyAndOpen(context, target) }) { Text("复制地址并打开 Moonlight") }
    if (message.isNotEmpty()) Text(message)
}
