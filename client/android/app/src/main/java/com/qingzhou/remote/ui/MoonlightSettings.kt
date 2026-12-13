package com.qingzhou.remote.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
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
private const val BRIDGE = "127.0.0.1:47989"
private fun Context.moonlightPrefs() = getSharedPreferences("moonlight", Context.MODE_PRIVATE)
private fun directAllowed(policy: String) = policy in setOf("automatic", "ordered", "locked_signal")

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
internal fun MoonlightSessionButton(handle: Long, hosts: List<String>, policy: String) {
    val prefs = LocalContext.current.moonlightPrefs()
    MoonlightLaunch(handle, hosts.ifEmpty { listOf(prefs.getString("host", "").orEmpty()) }, policy, prefs.getString("identity", "").orEmpty())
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
        Text("强制指定中继时已禁用 Moonlight。官方应用自行选择连接地址，可继续使用轻舟会话。")
        return
    }
    var installed by remember { mutableStateOf(context.packageManager.getLaunchIntentForPackage("com.limelight") != null) }
    LifecycleResumeEffect(context) {
        installed = context.packageManager.getLaunchIntentForPackage("com.limelight") != null
        onPauseOrDispose { }
    }
    if (!installed) {
        TextButton(onClick = {
            runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(OFFICIAL_RELEASE))) }
                .onFailure { message = "无法打开官方下载页面" }
        }) { Text("前往 Moonlight 官方下载页") }
        if (message.isNotEmpty()) Text(message)
        return
    }
    OutlinedButton(shape = ControlShape, enabled = !busy, onClick = {
        busy = true; message = "正在选择串流线路…"; target = ""
        scope.launch {
            try {
                target = withContext(Dispatchers.IO) {
                    val direct = NativeBridge.nativeSunshineDirect(JSONArray(hosts).toString(), policy, identity)
                    if (direct.isNotEmpty()) return@withContext direct
                    check(handle != 0L) { "请确认主机标识和候选地址，或在已连接的轻舟会话内重试" }
                    val failure = NativeBridge.nativeStartSunshineStream(handle)
                    check(failure.isEmpty()) { failure }
                    val actual = NativeBridge.nativeSunshineProbe(BRIDGE)
                    check(identity.isEmpty() || actual.equals(identity, ignoreCase = true)) { "轻舟通道终点的 Sunshine 主机标识与已绑定标识不同" }
                    BRIDGE
                }; message = "已选择 $target"
            } catch (e: CancellationException) { throw e } catch (e: Exception) { message = e.message ?: "无法连接 Sunshine" } finally { busy = false }
        }
    }) { Text("选择 Moonlight 串流线路") }
    if (target.isNotEmpty()) Button(shape = ControlShape, onClick = { message = copyAndOpen(context, target) }) { Text("复制地址并打开 Moonlight") }
    if (message.isNotEmpty()) Text(message)
}
