package com.qingzhou.remote.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.qingzhou.remote.BootHelper
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.NodePlan
import com.qingzhou.remote.ServerNode
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.DragHandle
import kotlin.math.abs

private const val WEBSITE = "http://120.220.76.234:81/"
private fun openPage(context: Context, url: String) {
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
        .onFailure { Toast.makeText(context, "没有可用的浏览器", Toast.LENGTH_SHORT).show() }
}

@Composable
internal fun SettingsScreen(prefs: Prefs, plan: NodePlan, activeServer: String, onClose: () -> Unit,
                            onApply: (NodePlan) -> Unit) {
    val context = LocalContext.current
    var autostart by remember { mutableStateOf(prefs.autostart) }
    var methods by remember { mutableStateOf(prefs.methodOrder) }
    var expanded by remember { mutableStateOf(prefs.expandedMethods) }
    val bounds = remember { mutableMapOf<String, Rect>() }
    val version = remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty() }
    val debug = context.packageName.endsWith(".debug")
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onClose) { Text("返回") }
            Text("设置", style = MaterialTheme.typography.headlineSmall)
        }
        Text("连接方式", style = MaterialTheme.typography.titleMedium)
        methods.forEach { method -> key(method) {
            val title = when (method) {
                "qingzhou" -> "轻舟节点"
                "tailscale" -> "Tailscale"
                "osmium" -> "Osmium"
                else -> "RustDesk"
            }
            Card { Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)) {
                Row(Modifier.onGloballyPositioned { bounds[method] = it.boundsInWindow() }, verticalAlignment = Alignment.CenterVertically) {
                    TextButton(modifier = Modifier.weight(1f), onClick = {
                        expanded = if (method in expanded) expanded - method else expanded + method
                        prefs.expandedMethods = expanded
                    }) { Text("$title  " + if (method in expanded) "收起 ▴" else "展开 ▾") }
                    OrderHandle(method, methods, bounds) { order -> methods = order; prefs.methodOrder = order }
                }
                if (method in expanded) when (method) {
                    "qingzhou" -> NodeEditor(plan, activeServer, onApply)
                    "tailscale" -> TailnetPanel(prefs, plan)
                    "osmium" -> {
                        Text("在 Osmium 官方客户端或网页版中登录并连接设备。")
                        TextButton(onClick = { launchOfficial(context, "com.osmium.osmium_mobile", "Osmium") }) { Text("打开 Osmium") }
                        TextButton(onClick = { openPage(context, "https://web.osmiumremote.org/") }) { Text("使用 Osmium 网页版 ↗") }
                        TextButton(onClick = { openPage(context, "https://www.osmiumremote.org/") }) { Text("Osmium 官网 ↗") }
                    }
                    else -> RustDeskPanel()
                }
            } }
        } }
        Card { Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("开机自启", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            Switch(checked = autostart, onCheckedChange = { enabled ->
                BootHelper.setEnabled(context, enabled)
                prefs.autostart = enabled
                autostart = enabled
            })
        } }
        Card { Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("关于轻舟远程", style = MaterialTheme.typography.titleMedium)
            Text("版本 $version" + if (debug) " · 调试版" else "", style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = { openPage(context, WEBSITE + "?installed=" + Uri.encode(version) + "#updates") }) {
                Text(if (debug) "查看官方正式版" else "检查软件更新")
            }
            TextButton(onClick = { openPage(context, WEBSITE) }) { Text("轻舟官网 ↗") }
            TextButton(onClick = { openPage(context, "https://github.com/sqdcz/qingzhou-remote") }) { Text("GitHub 源码 ↗") }
            TextButton(onClick = { openPage(context, "https://space.bilibili.com/1219488529") }) { Text("B 站主页 ↗") }
        } }
    }
}

private fun launchOfficial(context: Context, pkg: String, name: String): Boolean {
    val intent = context.packageManager.getLaunchIntentForPackage(pkg)
    if (intent != null && runCatching { context.startActivity(intent) }.isSuccess) return true
    Toast.makeText(context, "无法打开 $name，请先安装官方客户端", Toast.LENGTH_SHORT).show()
    return false
}

@Composable
private fun OrderHandle(id: String, order: List<String>, bounds: Map<String, Rect>, onChange: (List<String>) -> Unit) {
    val applyOrder by rememberUpdatedState(onChange)
    fun move(target: Int): Boolean {
        val from = order.indexOf(id)
        if (from < 0 || target !in order.indices || from == target) return false
        applyOrder(order.toMutableList().apply { removeAt(from); add(target, id) })
        return true
    }
    var dragging by remember { mutableStateOf(false) }
    Box(Modifier.size(48.dp).semantics {
        customActions = listOf(CustomAccessibilityAction("上移") { move(order.indexOf(id) - 1) },
            CustomAccessibilityAction("下移") { move(order.indexOf(id) + 1) })
    }.pointerInput(id, order) {
        var y = 0f
        detectDragGesturesAfterLongPress(onDragStart = { dragging = true; y = bounds[id]?.center?.y ?: 0f },
            onDrag = { change, delta -> change.consume(); y += delta.y }, onDragCancel = { dragging = false }, onDragEnd = {
                dragging = false
                val nearest = order.indices.minByOrNull { abs((bounds[order[it]]?.center?.y ?: Float.MAX_VALUE) - y) }
                if (nearest != null) move(nearest)
            })
    }, contentAlignment = Alignment.Center) {
        Icon(Icons.Default.DragHandle, "长按拖动排序", tint = if (dragging) MaterialTheme.colorScheme.primary else LocalContentColor.current)
    }
}

@Composable
private fun NodeEditor(plan: NodePlan, activeServer: String, onApply: (NodePlan) -> Unit) {
    var address by rememberSaveable { mutableStateOf("") }
    val endpoint = serverEndpoint(address)
    val bounds = remember { mutableMapOf<String, Rect>() }
    Text(if (activeServer.isBlank()) "尚未连上节点" else "已连接 · $activeServer", style = MaterialTheme.typography.bodySmall)
    val canSelectMore = plan.selected.size < 16
    if (!canSelectMore) Text("已勾选最多 16 个节点", style = MaterialTheme.typography.bodySmall)
    plan.nodes.forEach { node -> key(node.address) {
        Row(Modifier.fillMaxWidth().onGloballyPositioned { bounds[node.address] = it.boundsInWindow() },
            verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = node.selected, enabled = if (node.selected) plan.selected.size > 1 else canSelectMore,
                onCheckedChange = { check -> onApply(plan.copy(nodes = plan.nodes.map { if (it == node) it.copy(selected = check) else it })) })
            Text(if (node.address == Prefs.OFFICIAL_SERVER) "官方 · " + node.address else node.address, Modifier.weight(1f))
            if (!node.selected && node.address != Prefs.OFFICIAL_SERVER) TextButton(onClick = {
                onApply(plan.copy(nodes = plan.nodes - node))
            }) { Text("移除") }
            OrderHandle(node.address, plan.nodes.map { it.address }, bounds) { order ->
                val nodes = plan.nodes.associateBy { it.address }
                onApply(plan.copy(nodes = order.map(nodes::getValue)))
            }
        }
    } }
    OutlinedTextField(value = address, onValueChange = { address = it }, label = { Text("可信轻舟服务器 · 主机:端口") },
        singleLine = true, isError = address.isNotBlank() && endpoint == null, modifier = Modifier.fillMaxWidth())
    TextButton(enabled = canSelectMore && endpoint != null && plan.nodes.none { it.address.equals(endpoint, ignoreCase = true) }, onClick = {
        endpoint?.let { onApply(plan.copy(nodes = plan.nodes + ServerNode(it, true))); address = "" }
    }) { Text("添加并勾选节点") }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(if (plan.parallel) "并行拨号 · 首个成功节点" else "顺序拨号 · 从上到下", Modifier.weight(1f))
        Switch(checked = plan.parallel, onCheckedChange = { onApply(plan.copy(parallel = it)) })
    }
}

@Composable
private fun TailnetPanel(prefs: Prefs, plan: NodePlan) {
    val context = LocalContext.current
    var address by rememberSaveable { mutableStateOf("") }
    val endpoint = serverEndpoint(address)
    Text("在 Tailscale 官方应用登录并开启 VPN。返回后，轻舟将尝试单独连接指定的 tailnet 节点。")
    OutlinedTextField(value = address, onValueChange = { address = it }, label = { Text("Tailnet 内轻舟节点 · 主机:端口") },
        modifier = Modifier.fillMaxWidth(), singleLine = true)
    plan.nodes.filter { it.address != Prefs.OFFICIAL_SERVER }.forEach { node ->
        TextButton(onClick = { address = node.address }) { Text(node.address) }
    }
    TextButton(enabled = endpoint != null, onClick = {
        if (launchOfficial(context, "com.tailscale.ipn", "Tailscale")) prefs.pendingTailnet = endpoint
    }) { Text("打开 Tailscale 并在返回后连接") }
    TextButton(onClick = { launchOfficial(context, "com.tailscale.ipn", "Tailscale") }) { Text("管理 Tailscale 登录和 VPN") }
    TextButton(onClick = { openPage(context, "https://tailscale.com/download/android") }) { Text("下载官方 Tailscale ↗") }
}

@Composable
private fun RustDeskPanel() {
    val context = LocalContext.current
    var peer by rememberSaveable { mutableStateOf("") }
    OutlinedTextField(value = peer, onValueChange = { value ->
        if (value.length <= 24 && value.all { it in '0'..'9' || it == ' ' }) peer = value
    }, label = { Text("RustDesk 数字设备 ID（可选）") }, singleLine = true, modifier = Modifier.fillMaxWidth())
    TextButton(onClick = {
        val id = peer.replace(" ", "")
        if (id.isEmpty()) launchOfficial(context, "com.carriez.flutter_hbb", "RustDesk")
        else runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("rustdesk://" + id)).setPackage("com.carriez.flutter_hbb")) }
            .onFailure { Toast.makeText(context, "无法打开 RustDesk，请检查官方客户端", Toast.LENGTH_SHORT).show() }
    }) { Text(if (peer.isBlank()) "打开本机 RustDesk" else "通过 RustDesk 连接") }
    TextButton(onClick = { openPage(context, "https://rustdesk.com/") }) { Text("RustDesk 官网 ↗") }
}
