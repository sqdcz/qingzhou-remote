package com.qingzhou.remote.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import com.qingzhou.remote.R
import androidx.compose.ui.unit.dp
import com.qingzhou.remote.ProviderActivity
import com.qingzhou.remote.WebProvider
import com.qingzhou.remote.BootHelper
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.NodePlan
import com.qingzhou.remote.ServerNode
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.zIndex
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.DragHandle

private const val WEBSITE = "https://xn--eprp19h.xn--0iv.gay/"
private fun openPage(context: Context, url: String) {
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
        .onFailure { Toast.makeText(context, "没有可用的浏览器", Toast.LENGTH_SHORT).show() }
}

@Composable
internal fun SettingsScreen(directory: AccountDirectory, prefs: Prefs, plan: NodePlan, activeServer: String, onClose: () -> Unit,
                            onApply: (NodePlan) -> Unit, invitation: String?, clearInvitation: () -> Unit) {
    var showAbout by rememberSaveable { mutableStateOf(false) }
    val pageState = rememberSaveableStateHolder()
    BackHandler(enabled = showAbout) { showAbout = false }
    if (showAbout) {
        pageState.SaveableStateProvider("about") {
            AboutScreen(onBack = { showAbout = false })
        }
    } else {
        pageState.SaveableStateProvider("settings") {
            SettingsHome(directory, prefs, plan, activeServer, onClose, onApply, invitation, clearInvitation,
                onAbout = { showAbout = true })
        }
    }
}

@Composable
internal fun ExpandableSection(title: String, summary: String, content: @Composable () -> Unit) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    val state = rememberSaveableStateHolder()
    OutlinedCard(onClick = { expanded = !expanded }, modifier = Modifier.fillMaxWidth(), shape = PanelShape) {
        Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleMedium)
                Text(summary, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            Text(if (expanded) "收起 ▴" else "展开 ▾", color = MaterialTheme.colorScheme.primary)
        }
    }
    if (expanded) state.SaveableStateProvider("content") { content() }
}

@Composable
private fun SettingsHeading(title: String) {
    Text(title, Modifier.padding(top = 4.dp).semantics { heading() },
        style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
}

@Composable
private fun SettingsHome(directory: AccountDirectory, prefs: Prefs, plan: NodePlan, activeServer: String, onClose: () -> Unit,
                         onApply: (NodePlan) -> Unit, invitation: String?, clearInvitation: () -> Unit, onAbout: () -> Unit) {
    val context = LocalContext.current
    var autostart by remember { mutableStateOf(prefs.autostart) }
    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(Modifier.widthIn(max = 640.dp).fillMaxWidth().padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onClose) { Text("返回") }
            Text("设置", style = MaterialTheme.typography.headlineSmall)
        }
        Column(Modifier.widthIn(max = 640.dp).fillMaxWidth().weight(1f)
            .verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            SettingsHeading("连接")
            ProfileImport(plan, invitation, clearInvitation, onApply)
            ExpandableSection("高级连接设置", "编辑轻舟节点、中继和线路，管理其他连接方式") {
                ConnectionMethods(prefs, plan, activeServer, onApply)
                RouteDiagnostics(prefs.lastPeer)
            }
            SettingsHeading("画面")
            OutlinedCard { StreamQualityButton() }
            SettingsHeading("账号与同步")
            ExpandableSection("账号管理", directory.account.ifBlank { "登录、上传与同步节点配置" }) {
                AccountPanel(directory, plan, onApply)
            }
            SettingsHeading("系统")
            OutlinedCard { Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("开机自启", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                Switch(checked = autostart, onCheckedChange = { enabled ->
                    BootHelper.setEnabled(context, enabled)
                    prefs.autostart = enabled
                    autostart = enabled
                })
            } }
            OutlinedButton(shape = ControlShape, onClick = onAbout, modifier = Modifier.fillMaxWidth()) {
                Text("关于轻舟远程")
            }
        }
    }
}

@Composable
private fun ConnectionMethods(prefs: Prefs, plan: NodePlan, activeServer: String, onApply: (NodePlan) -> Unit) {
    val context = LocalContext.current
    var methods by remember { mutableStateOf(prefs.methodOrder) }
    var expanded by remember { mutableStateOf(prefs.expandedMethods) }
    val drag = remember { OrderDrag() }
    Text("点按展开设置，长按右侧手柄调整顺序。", style = MaterialTheme.typography.bodySmall)
    methods.forEach { method -> key(method) {
        val title = when (method) {
            "moonlight" -> "桌面串流"
            "qingzhou" -> "轻舟节点"
            "tailscale" -> "Tailscale"
            "osmium" -> "Osmium"
            "crossdesk" -> "CrossDesk"
            else -> "RustDesk"
        }
        OutlinedCard(modifier = drag.row(method)) { Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(modifier = Modifier.weight(1f), onClick = {
                    expanded = if (method in expanded) expanded - method else expanded + method
                    prefs.expandedMethods = expanded
                }) { Text("$title  " + if (method in expanded) "收起 ▴" else "展开 ▾") }
                OrderHandle(method, methods, drag) { order -> methods = order; prefs.methodOrder = order }
            }
            if (method in expanded) when (method) {
                "moonlight" -> MoonlightSettings(hosts = plan.sunshineHosts, policy = plan.mode)
                "qingzhou" -> NodeEditor(plan, activeServer, onApply)
                "tailscale" -> TailnetPanel(prefs, plan)
                "osmium", "crossdesk" -> {
                    val provider = if (method == "osmium") WebProvider.OSMIUM else WebProvider.CROSSDESK
                    Button(shape = ControlShape, onClick = { ProviderActivity.open(context, provider) }) { Text("选择节点并连接") }
                }
                else -> RustDeskPanel()
            }
        } }
    } }
}

@Composable
private fun AboutScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    val version = remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty() }
    val debug = context.packageName.endsWith(".debug")
    var showDonation by rememberSaveable { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        TextButton(onClick = onBack) { Text("返回设置") }
        Text("关于轻舟远程", style = MaterialTheme.typography.headlineSmall)
        OutlinedCard {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("当前版本 $version" + if (debug) " · 调试版" else "", style = MaterialTheme.typography.bodyMedium)
                Text("第三方声明：内置播放器基于 Moonlight Android 12.1（轻舟修改版，GPLv3），兼容 Sunshine。", style = MaterialTheme.typography.bodySmall)
                AndroidUpdateSection(version)
                OutlinedButton(shape = ControlShape, onClick = { openPage(context, WEBSITE) }, modifier = Modifier.fillMaxWidth()) {
                    Text("访问官网")
                }
                OutlinedButton(
                    shape = ControlShape,
                    onClick = { openPage(context, "https://github.com/sqdcz/qingzhou-remote") },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("GitHub 仓库") }
                OutlinedButton(
                    shape = ControlShape,
                    onClick = { openPage(context, "https://space.bilibili.com/1219488529") },
                    modifier = Modifier.fillMaxWidth()
                ) { Text("哔哩哔哩") }
                OutlinedButton(shape = ControlShape, onClick = { showDonation = !showDonation }, modifier = Modifier.fillMaxWidth()) {
                    Text(if (showDonation) "收起捐赠二维码" else "自愿捐赠")
                }
                if (showDonation) {
                    Text("你可以自愿扫码支持轻舟的开发与维护。")
                    Image(
                        painter = painterResource(R.drawable.donation),
                        contentDescription = "自愿捐赠收款二维码",
                        modifier = Modifier.align(Alignment.CenterHorizontally).sizeIn(maxWidth = 300.dp, maxHeight = 300.dp)
                    )
                }
            }
        }
    }
}

private fun launchOfficial(context: Context, pkg: String, name: String): Boolean {
    val intent = context.packageManager.getLaunchIntentForPackage(pkg)
    if (intent != null && runCatching { context.startActivity(intent) }.isSuccess) return true
    Toast.makeText(context, "无法打开 $name，请先安装官方客户端", Toast.LENGTH_SHORT).show()
    return false
}

private class OrderDrag {
    private val bounds = mutableMapOf<String, Rect>()
    private var source by mutableStateOf<String?>(null)
    private var delta by mutableFloatStateOf(0f)
    private var order = emptyList<String>()
    private var slots = emptyMap<String, Rect>()
    private var from = -1
    private var target by mutableIntStateOf(-1)

    fun start(id: String, items: List<String>) {
        order = items
        slots = bounds.toMap()
        from = items.indexOf(id)
        target = from
        delta = 0f
        source = id
    }

    fun move(dy: Float) {
        val original = slots[source] ?: return
        delta += dy
        val center = original.center.y + delta
        target = from
        for ((i, id) in order.withIndex()) {
            val other = slots[id] ?: continue
            if (i < from && center <= other.center.y) { target = i; break }
            if (i > from && center >= other.center.y) target = i
        }
    }

    fun finish(): Int {
        source = null
        return target
    }

    @Composable
    fun row(id: String): Modifier {
        val i = order.indexOf(id)
        val original = slots[source]
        val shift = when {
            original == null || id == source -> 0f
            i > from && i <= target -> original.top - (slots[order[from + 1]]?.top ?: original.top)
            i < from && i >= target -> original.bottom - (slots[order[from - 1]]?.bottom ?: original.bottom)
            else -> 0f
        }
        val neighborShift by animateFloatAsState(shift, tween(110), label = "行让位")
        return Modifier.onGloballyPositioned { coordinates ->
            bounds[id] = Rect(coordinates.positionInRoot(), Size(coordinates.size.width.toFloat(), coordinates.size.height.toFloat()))
        }.zIndex(if (source == id) 1f else 0f).graphicsLayer {
            translationY = when (source) {
                null -> 0f
                id -> delta
                else -> neighborShift
            }
        }
    }
}

@Composable
private fun OrderHandle(id: String, order: List<String>, drag: OrderDrag, onChange: (List<String>) -> Unit) {
    val applyOrder by rememberUpdatedState(onChange)
    fun move(target: Int): Boolean {
        val from = order.indexOf(id)
        if (from < 0 || target !in order.indices || from == target) return false
        applyOrder(order.toMutableList().apply { removeAt(from); add(target, id) })
        return true
    }
    Box(Modifier.size(48.dp).semantics {
        customActions = listOf(CustomAccessibilityAction("上移") { move(order.indexOf(id) - 1) },
            CustomAccessibilityAction("下移") { move(order.indexOf(id) + 1) })
    }.pointerInput(id, order) {
        detectDragGesturesAfterLongPress(onDragStart = { drag.start(id, order) },
            onDrag = { change, delta -> change.consume(); drag.move(delta.y) },
            onDragCancel = { drag.finish() }, onDragEnd = { move(drag.finish()) })
    }, contentAlignment = Alignment.Center) {
        Icon(Icons.Default.DragHandle, "长按拖动排序")
    }
}

@Composable
private fun NodeEditor(plan: NodePlan, activeServer: String, onApply: (NodePlan) -> Unit) {
    var address by rememberSaveable { mutableStateOf("") }
    val endpoint = serverEndpoint(address)
    val drag = remember { OrderDrag() }
    Text(if (activeServer.isBlank()) "尚未连上节点" else "已连接 · $activeServer", style = MaterialTheme.typography.bodySmall)
    OutlinedButton(shape = ControlShape, onClick = { onApply(Prefs.officialPlan()) }) { Text("恢复官方服务器") }
    val canSelectMore = plan.selected.size < 16
    if (!canSelectMore) Text("已勾选最多 16 个节点", style = MaterialTheme.typography.bodySmall)
    plan.nodes.forEach { node -> key(node.address) {
        Row(drag.row(node.address).fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerHighest),
            verticalAlignment = Alignment.CenterVertically) {
            Checkbox(checked = node.selected, enabled = node.selected || canSelectMore,
                onCheckedChange = { check ->
                    val nodes = plan.nodes.map { if (it == node) it.copy(selected = check) else it }
                    onApply(plan.copy(nodes = nodes, lockedSignal = plan.lockedSignal.takeUnless { !check && it == node.address }.orEmpty(),
                        forcedRelay = plan.forcedRelay.takeIf { nodes.any(ServerNode::selected) }.orEmpty()))
                })
            Text(if (node.address == Prefs.OFFICIAL_SERVER) "官方 · " + node.address else node.address, Modifier.weight(1f))
            if (!node.selected) TextButton(onClick = {
                onApply(plan.copy(nodes = plan.nodes - node))
            }) { Text("移除") }
            OrderHandle(node.address, plan.nodes.map { it.address }, drag) { order ->
                val nodes = plan.nodes.associateBy { it.address }
                onApply(plan.copy(nodes = order.map(nodes::getValue)))
            }
        }
    } }
    OutlinedTextField(value = address, onValueChange = { address = it }, label = { Text("可信轻舟服务器 · 主机:端口") },
        singleLine = true, isError = address.isNotBlank() && endpoint == null, modifier = Modifier.fillMaxWidth())
    Button(shape = ControlShape, enabled = canSelectMore && endpoint != null && plan.nodes.none { it.address.equals(endpoint, ignoreCase = true) }, onClick = {
        endpoint?.let { onApply(plan.copy(nodes = plan.nodes + ServerNode(it, true))); address = "" }
    }) { Text("添加并勾选节点") }
    if (plan.selected.isNotEmpty()) {
        var relay by rememberSaveable { mutableStateOf("") }
        val relayEndpoint = serverEndpoint(relay, requirePort = true)
        OutlinedTextField(value = relay, onValueChange = { relay = it }, label = { Text("中继地址 · 主机:端口") },
            singleLine = true, modifier = Modifier.fillMaxWidth())
        Button(shape = ControlShape, enabled = plan.relays.size < 32 && relayEndpoint != null && relayEndpoint !in plan.relays, onClick = {
            relayEndpoint?.let { onApply(plan.copy(relays = plan.relays + it)); relay = "" }
        }) { Text("添加中继") }
        Text("线路选择", style = MaterialTheme.typography.titleSmall)
        val options = listOf("自动择路" to plan.copy(parallel = true, lockedSignal = "", forcedRelay = ""),
            "顺序尝试" to plan.copy(parallel = false, lockedSignal = "", forcedRelay = "")) +
            plan.selected.map { "锁定信令 · $it" to plan.copy(parallel = true, lockedSignal = it, forcedRelay = "") } +
            plan.relays.map { "强制中继 · $it" to plan.copy(parallel = true, lockedSignal = "", forcedRelay = it) }
        var open by remember { mutableStateOf(false) }
        Box {
            OutlinedButton(shape = ControlShape, onClick = { open = true }) { Text(options.firstOrNull { it.second == plan }?.first ?: "选择线路策略") }
            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                options.forEach { (title, next) -> DropdownMenuItem(text = { Text(title) }, onClick = {
                    open = false
                    onApply(next)
                }) }
            }
        }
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
    Button(shape = ControlShape, enabled = endpoint != null, onClick = {
        if (launchOfficial(context, "com.tailscale.ipn", "Tailscale")) prefs.pendingTailnet = endpoint
    }) { Text("打开 Tailscale 并在返回后连接") }
    OutlinedButton(shape = ControlShape, onClick = { launchOfficial(context, "com.tailscale.ipn", "Tailscale") }) { Text("管理 Tailscale 登录和 VPN") }
    OutlinedButton(shape = ControlShape, onClick = { openPage(context, "https://tailscale.com/download/android") }) { Text("下载官方 Tailscale ↗") }
}

@Composable
private fun RustDeskPanel() {
    val context = LocalContext.current
    var peer by rememberSaveable { mutableStateOf("") }
    OutlinedTextField(value = peer, onValueChange = { value ->
        if (value.length <= 24 && value.all { it in '0'..'9' || it == ' ' }) peer = value
    }, label = { Text("RustDesk 数字设备 ID（可选）") }, singleLine = true, modifier = Modifier.fillMaxWidth())
    Button(shape = ControlShape, onClick = {
        val id = peer.replace(" ", "")
        if (id.isEmpty()) launchOfficial(context, "com.carriez.flutter_hbb", "RustDesk")
        else runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("rustdesk://" + id)).setPackage("com.carriez.flutter_hbb")) }
            .onFailure { Toast.makeText(context, "无法打开 RustDesk，请检查官方客户端", Toast.LENGTH_SHORT).show() }
    }) { Text(if (peer.isBlank()) "打开本机 RustDesk" else "通过 RustDesk 连接") }
    OutlinedButton(shape = ControlShape, onClick = { openPage(context, "https://rustdesk.com/") }) { Text("RustDesk 官网 ↗") }
}
