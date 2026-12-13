package com.qingzhou.remote.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import com.qingzhou.remote.NodePlan
import com.qingzhou.remote.Prefs
import kotlinx.coroutines.CancellationException
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

@Composable
internal fun DeviceCard(title: String, content: @Composable ColumnScope.() -> Unit) {
    OutlinedCard(Modifier.fillMaxWidth(), shape = PanelShape) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            content()
        }
    }
}

internal suspend fun AccountDirectory.perform(report: (String) -> Unit = { notice = it }, action: suspend () -> Unit) {
    if (busy) return
    busy = true
    try { report(""); action() }
    catch (e: CancellationException) { throw e }
    catch (e: Exception) {
        if (e is AccountError && e.status == 401) { clearLogin(); notice = "授权已过期，请重新登录。" }
        else report(when {
            e is AccountError && e.revisionConflict -> "服务器节点配置已被其他客户端修改，本次上传未写入。请重新查看服务器配置后再确认。"
            e is AccountError && e.status == 403 -> "当前会话缺少此操作的权限，请重新登录授权。"
            e is AccountError && e.reason == "invalid_profile" -> "网关拒绝了此节点配置，请检查节点后重试。"
            e is AccountError -> e.message.orEmpty()
            else -> "无法完成操作，请检查网络和账号网关后重试。"
        })
    } finally { busy = false }
}

@Composable
internal fun DirectoryEffects(directory: AccountDirectory) {
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(directory.token, directory.registrationRequest) {
        if (directory.registrationRequest > 0) directory.registerDevice()
    }
    LaunchedEffect(lifecycle, directory.token) {
        if (directory.token.isNotEmpty()) lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
            while (true) {
                snapshotFlow { directory.busy }.first { !it }
                directory.perform { directory.refresh() }
                kotlinx.coroutines.delay(6L * 60 * 60 * 1000)
            }
        }
    }

}

@Composable
internal fun AccountPanel(directory: AccountDirectory, plan: NodePlan, onApply: (NodePlan) -> Unit) {
    val scope = rememberCoroutineScope()
    DeviceCard("账号") {
        Text("账号网关用于登录和查看设备。远程连接使用节点配置中的信令地址。",
            style = MaterialTheme.typography.bodySmall)
        if (directory.token.isNotEmpty()) {
            Text(directory.account)
            Text(directory.origin, style = MaterialTheme.typography.bodySmall)
            val official = Prefs.officialPlan()
            if (isOfficialAccountOrigin(directory.origin)) {
                if (plan != official) {
                    OutlinedButton(shape = ControlShape, enabled = !directory.busy, onClick = { onApply(official) }) { Text("切回官服节点") }
                }
                Text("可以在设置的「节点配置」中切换已保存的自建配置。", style = MaterialTheme.typography.bodySmall)
            }
            TextButton(enabled = !directory.busy, onClick = { scope.launch { directory.perform { directory.logout() } } }) { Text("退出账号") }
        } else {
            AccountEmailLogin(directory)
        }
        if (directory.notice.isNotEmpty()) Text(directory.notice)
    }
    if (directory.token.isNotEmpty()) {
        key(directory.token) {
            AccountSyncPanel(directory, plan, onApply)
            AccountSessionsPanel(directory)
        }
    }
    DeviceCard("账号提供方") { ProviderCapabilities(directory) }
}

@Composable
internal fun AccountDevices(directory: AccountDirectory, deviceId: String, openAccount: () -> Unit, fill: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboardManager.current
    var visibleDevices by rememberSaveable(directory.account) { mutableIntStateOf(12) }
    var visibleTailDevices by rememberSaveable(directory.account) { mutableIntStateOf(12) }
    DeviceCard("账号设备") {
        if (directory.token.isEmpty()) {
            Text("登录后可查看此账号的设备。")
            TextButton(onClick = openAccount) { Text("接入账号") }
        } else {
            Text(directory.account, style = MaterialTheme.typography.bodySmall)
            val devices = directory.devices
            when {
                directory.notice.isNotEmpty() -> Text(directory.notice)
                devices == null -> Text("正在加载设备…")
                devices.isEmpty() -> {
                    Text("此账号暂无设备。", style = MaterialTheme.typography.titleSmall)
                    Text("请在其他设备登录同一账号，或刷新列表重试。需要核对时可复制本机设备 ID。")
                    TextButton(onClick = { clipboard.setText(AnnotatedString(deviceId)) }) {
                        Text("复制本机设备 ID")
                    }
                }
            }
            devices.orEmpty().take(visibleDevices).forEach { device ->
                HorizontalDivider()
                Text(device.name.ifBlank { device.id })
                val status = when {
                    device.online -> "在线"
                    device.lastSeen > 0 -> "离线"
                    else -> "此网关尚无信令记录"
                }
                Text(listOf(device.id, device.platform, status).filter(String::isNotBlank).joinToString(" · "), style = MaterialTheme.typography.bodySmall)
                if (!device.online && device.lastSeen in 1..253402300799L) {
                    val seen = java.text.DateFormat.getDateTimeInstance().format(java.util.Date(device.lastSeen * 1000))
                    Text("上次在线 · $seen", style = MaterialTheme.typography.bodySmall)
                }
                TextButton(onClick = { fill(device.id) }) { Text("填入设备 ID") }
            }
            if (visibleDevices < devices.orEmpty().size) {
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
        ProviderCapabilities(directory)
    }
}

@Composable
private fun ProviderCapabilities(directory: AccountDirectory) {
    val context = LocalContext.current
    var expanded by rememberSaveable { mutableStateOf(false) }
    TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) "收起提供方说明" else "查看提供方能力") }
    if (!expanded) return
    Text("轻舟自托管网关可列出账号设备，支持时也可同步节点配置和撤销账号会话。", style = MaterialTheme.typography.bodySmall)
    Text("Osmium 设备在其网页账号内查看，轻舟使用所选节点和设备授权连接。", style = MaterialTheme.typography.bodySmall)
    Text("CrossDesk 通过所选节点和设备 ID、密码配对。该入口仅提供手动连接。", style = MaterialTheme.typography.bodySmall)
    Text("Tailscale 的轻舟目录来自管理员配置，只读且受可见设备范围限制。连接私网地址需要本机能访问对应网络。", style = MaterialTheme.typography.bodySmall)
    for ((name, url) in listOf("打开 Osmium 账号页" to "https://web.osmiumremote.org/", "打开 Tailscale 设备页" to "https://login.tailscale.com/admin/machines")) {
        TextButton(onClick = {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE)
            try { context.startActivity(intent) }
            catch (e: android.content.ActivityNotFoundException) { directory.notice = "没有可用的浏览器。" }
        }) { Text(name) }
    }
}
