package com.qingzhou.remote.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
internal fun DeviceCard(title: String, content: @Composable ColumnScope.() -> Unit) {
    Card(Modifier.fillMaxWidth(), shape = RoundedCornerShape(16.dp),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

private suspend fun AccountDirectory.perform(action: suspend () -> Unit) {
    if (busy) return
    busy = true
    try { notice = ""; action() }
    catch (e: CancellationException) { throw e }
    catch (e: Exception) {
        if (e is AccountError && e.status == 401) { clearLogin(); notice = "授权已过期，请重新登录。" }
        else notice = when (e) {
            is IllegalArgumentException -> "请输入有效的 HTTPS 网关地址。"
            is AccountError -> e.message.orEmpty()
            else -> "无法访问账号服务，请检查网关地址和网络后重试。"
        }
    } finally { busy = false }
}

@Composable
internal fun DirectoryEffects(directory: AccountDirectory) {
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle, directory.token) {
        if (directory.token.isNotEmpty()) lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
            directory.perform { directory.refresh() }
        }
    }
    LaunchedEffect(directory.deviceCode) {
        val code = directory.deviceCode
        if (code.isEmpty()) return@LaunchedEffect
        var wait = directory.interval
        while (directory.deviceCode == code) {
            delay(wait * 1000)
            if (System.currentTimeMillis() >= directory.expires) {
                directory.clearChallenge(); directory.notice = "授权码已过期，请重新获取。"; break
            }
            try { directory.poll(code) }
            catch (e: CancellationException) { throw e }
            catch (e: AccountError) {
                when (e.reason) {
                    "authorization_pending" -> Unit
                    "slow_down" -> wait = (wait + 5).coerceAtMost(120)
                    else -> { directory.clearChallenge(); directory.notice = "授权已失效，请重新获取授权码。" }
                }
            } catch (e: Exception) { directory.notice = "暂时无法查询授权状态，将自动重试。" }
        }
    }
}

@Composable
internal fun AccountPanel(directory: AccountDirectory) {
    val context = LocalContext.current
    val clip = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    var origin by rememberSaveable { mutableStateOf(directory.origin) }
    DeviceCard("账号") {
        if (directory.token.isNotEmpty()) {
            Text(directory.account)
            Text(directory.origin, style = MaterialTheme.typography.bodySmall)
            TextButton(enabled = !directory.busy, onClick = { scope.launch { directory.perform { directory.logout() } } }) { Text("退出账号") }
        } else if (directory.deviceCode.isNotEmpty()) {
            Text("在浏览器中输入授权码")
            Text(directory.userCode, style = MaterialTheme.typography.headlineSmall)
            Button(onClick = {
                clip.setText(AnnotatedString(directory.userCode))
                try { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(directory.browserUrl)).addCategory(Intent.CATEGORY_BROWSABLE)) }
                catch (e: android.content.ActivityNotFoundException) { directory.notice = "没有可用的浏览器。" }
            }) { Text("复制授权码并打开浏览器") }
            TextButton(onClick = { directory.clearChallenge(); directory.notice = "" }) { Text("取消授权") }
        } else {
            OutlinedTextField(origin, { origin = it }, Modifier.fillMaxWidth(), singleLine = true,
                label = { Text("自托管账号网关") }, placeholder = { Text("https://gateway.example.org") })
            Text("登录后可查看账号设备。远程连接仍需设备授权。", style = MaterialTheme.typography.bodyMedium)
            Button(enabled = !directory.busy && origin.isNotBlank(), onClick = { scope.launch { directory.perform { directory.start(origin) } } }) { Text("获取授权码") }
        }
        if (directory.notice.isNotEmpty()) Text(directory.notice)
    }
}

@Composable
internal fun AccountDevices(directory: AccountDirectory, openSettings: () -> Unit, fill: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var visibleDevices by rememberSaveable(directory.account) { mutableIntStateOf(12) }
    var visibleTailDevices by rememberSaveable(directory.account) { mutableIntStateOf(12) }
    val context = LocalContext.current
    var showProviders by rememberSaveable { mutableStateOf(false) }
    DeviceCard("账号设备") {
        if (directory.token.isEmpty()) {
            Text("登录后可查看此账号的设备。")
            TextButton(onClick = openSettings) { Text(if (directory.deviceCode.isEmpty()) "前往账号设置" else "继续授权") }
        } else {
            Text(directory.account, style = MaterialTheme.typography.bodySmall)
            if (directory.notice.isNotEmpty()) Text(directory.notice)
            else if (directory.devices.isEmpty()) Text(if (directory.busy) "正在加载设备…" else "暂无账号设备。")
            directory.devices.take(visibleDevices).forEach { device ->
                HorizontalDivider()
                Text(device.name.ifBlank { device.id })
                Text(listOf(device.id, device.platform, if (device.online) "在线" else "离线").filter(String::isNotBlank).joinToString(" · "), style = MaterialTheme.typography.bodySmall)
                if (!device.online && device.lastSeen in 1..253402300799L) {
                    val seen = java.text.DateFormat.getDateTimeInstance().format(java.util.Date(device.lastSeen * 1000))
                    Text("上次在线 · $seen", style = MaterialTheme.typography.bodySmall)
                }
                TextButton(onClick = { fill(device.id) }) { Text("填入设备 ID") }
            }
            if (visibleDevices < directory.devices.size) {
                TextButton(onClick = { visibleDevices += 12 }) { Text("显示更多账号设备") }
            }
            if (directory.tailStatus.isNotEmpty() || directory.tailDevices.isNotEmpty()) {
                HorizontalDivider()
                Text("Tailscale 管理员配置的只读设备", style = MaterialTheme.typography.titleSmall)
                if (directory.tailStatus.isNotEmpty()) Text(directory.tailStatus)
                directory.tailDevices.take(visibleTailDevices).forEach { device ->
                    Text(device.name)
                    Text((device.addresses + device.os).filter(String::isNotBlank).joinToString(" · "), style = MaterialTheme.typography.bodySmall)
                }
                if (visibleTailDevices < directory.tailDevices.size) {
                    TextButton(onClick = { visibleTailDevices += 12 }) { Text("显示更多 Tailscale 设备") }
                }
            }
            TextButton(enabled = !directory.busy, onClick = { scope.launch { directory.perform { directory.refresh() } } }) { Text("刷新设备") }
        }
        TextButton(onClick = { showProviders = !showProviders }) { Text(if (showProviders) "收起服务商账号页" else "服务商账号页") }
        if (showProviders) {
            Text("用系统浏览器登录，在服务商页面查看该账号的设备。", style = MaterialTheme.typography.bodySmall)
            for ((name, url) in listOf("Osmium 账号页" to "https://web.osmiumremote.org/", "Tailscale 设备页" to "https://login.tailscale.com/admin/machines")) {
                TextButton(onClick = {
                    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE)
                    try { context.startActivity(intent) } catch (e: android.content.ActivityNotFoundException) { directory.notice = "没有可用的浏览器。" }
                }) { Text(name) }
            }
        }
    }
}
