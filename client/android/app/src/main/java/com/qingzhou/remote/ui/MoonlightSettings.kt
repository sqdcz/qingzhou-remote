package com.qingzhou.remote.ui

import android.content.Context
import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.limelight.PcView
import com.limelight.preferences.AddComputerManually
import com.qingzhou.remote.core.NativeBridge
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray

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

private fun openMoonlight(context: Context, host: String): String = runCatching {
    context.startActivity(Intent(context, PcView::class.java).apply {
        putExtra(AddComputerManually.EXTRA_HOST, host)
    })
    "已打开内置播放器，点 + 可添加 $host"
}.getOrElse { it.message ?: "无法打开内置播放器" }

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
        Text("内置 Moonlight Android 12.1（轻舟修改版，GPLv3）。首次连接点 +，核对预填地址后添加主机。选择主机，将 PIN 输入电脑端 Sunshine，再选择桌面或游戏。可在播放器设置中调整分辨率、码率和帧率。")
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
        Text("电脑已批准串流。请保持轻舟运行。首次打开内置播放器后点 + 核对预填地址并添加主机，在电脑端 Sunshine 输入 PIN，再选择桌面或游戏。已配对时请选择对应主机。")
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
        Text("强制指定中继时已禁用 Moonlight。内置播放器会自行选择连接地址。")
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
    if (target.isNotEmpty()) Button(shape = ControlShape, onClick = { message = openMoonlight(context, target) }) { Text("打开内置 Moonlight") }
    if (message.isNotEmpty()) Text(message)
}
