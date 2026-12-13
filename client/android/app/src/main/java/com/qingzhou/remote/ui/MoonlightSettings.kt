package com.qingzhou.remote.ui

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.qingzhou.remote.core.NativeBridge
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray

private fun Context.moonlightPrefs() = getSharedPreferences("moonlight", Context.MODE_PRIVATE)

internal fun String.streamMessage() = replace(" Sunshine 主机", "串流主机").replace("Sunshine 主机", "串流主机").replace("Sunshine", "串流主机").replace("Moonlight", "串流")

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
        Text("桌面串流", style = MaterialTheme.typography.titleMedium)
        OutlinedTextField(value = host, onValueChange = { host = it }, singleLine = true,
            label = { Text("串流主机地址") }, modifier = Modifier.fillMaxWidth())
        Text("已绑定主机标识：" + identity.ifEmpty { "尚未确认" })
        OutlinedButton(shape = ControlShape, enabled = directAllowed(policy) && !busy && host.isNotBlank(), onClick = {
            val target = host.trim(); busy = true; pending = ""; message = "正在读取主机标识…"
            scope.launch {
                try {
                    val result = withContext(Dispatchers.IO) { NativeBridge.nativeSunshineProbe(target) }
                    if (currentHost == target && directAllowed(currentPolicy)) { pending = result; message = "请与受信电脑核对标识" }
                } catch (e: CancellationException) { throw e } catch (e: Exception) { message = e.message ?: "读取失败" } finally { busy = false }
            }
        }) { Text("读取主机标识") }
        if (pending.isNotEmpty() && directAllowed(policy)) {
            Text(pending)
            Button(shape = ControlShape, onClick = { identity = pending; prefs.edit().putString("identity", identity).putString("host", host.trim()).apply(); pending = ""; message = "主机已绑定" }) { Text("确认并绑定此主机") }
        }
        Text("首次连接请核对电脑端的主机标识，再按提示配对。")
        val targets = (listOf(host.trim()) + hosts).filter(String::isNotBlank).distinct()
        MoonlightLaunch(0L, targets, policy, identity)
        if (message.isNotEmpty()) Text(message.streamMessage())
    }
}

@Composable
internal fun MoonlightChannel(peer: String, path: String, policy: String, hosts: List<String>, handle: Long, disconnect: () -> Unit) {
    BackHandler(onBack = disconnect)
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("桌面串流", style = MaterialTheme.typography.headlineSmall)
        Text(listOf(peer, path).filter(String::isNotBlank).joinToString(" · "))
        Text("电脑已批准串流。请保持轻舟运行。")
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
    val scope = rememberCoroutineScope()
    var target by remember { mutableStateOf<StreamTarget?>(null) }
    var message by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    if (!directAllowed(policy)) {
        Text("强制指定中继时无法使用桌面串流。")
        return
    }
    suspend fun prepare() {
        if (busy) return
        busy = true
        message = "正在选择串流线路…"
        target = null
        try {
            target = if (handle == 0L) {
                withContext(Dispatchers.IO) {
                    check(identity.isNotBlank()) { "请先核对并绑定主机标识。" }
                    val address = NativeBridge.nativeSunshineDirect(JSONArray(hosts).toString(), policy, identity)
                        .also { check(it.isNotEmpty()) { "请确认主机标识和候选地址，或从首页连接设备。" } }
                    StreamTarget(address, identity)
                }
            } else {
                val failure = withContext(Dispatchers.IO) { NativeBridge.nativeStartSunshineStream(handle) }
                check(failure.isEmpty()) { failure }
                message = "串流网关已连接，正在等待电脑端串流服务就绪…"
                val actual = awaitStreamHost(probe = {
                    withContext(Dispatchers.IO) { NativeBridge.nativeSunshineProbe(BRIDGE) }
                })
                message = "正在选择串流线路…"
                withContext(Dispatchers.IO) {
                    val address = approvedTarget(actual, identity) {
                        NativeBridge.nativeSunshineDirect(JSONArray(hosts).toString(), policy, actual)
                    }
                    StreamTarget(address, actual)
                }
            }
            message = ""
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            message = e.message ?: "无法连接串流主机"
        } finally {
            busy = false
        }
    }
    if (handle != 0L) LaunchedEffect(handle) { prepare() }
    if (target == null && !busy) {
        OutlinedButton(shape = ControlShape, onClick = { scope.launch { prepare() } }) {
            Text(if (handle == 0L) "连接串流主机" else "重试通道")
        }
    }
    target?.let {
        Text(if (it.address == BRIDGE) "已选择当前设备的串流网关" else "已选择 ${it.address}")
        SelectedStream(it)
    }
    if (message.isNotEmpty()) Text(message.streamMessage())
}
