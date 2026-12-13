package com.qingzhou.remote.ui

import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.qingzhou.remote.NodePlan
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.core.Event
import kotlinx.coroutines.launch

internal enum class HomePage(val label: String, val icon: ImageVector) {
    Connect("连接", Icons.Default.Link),
    Devices("设备", Icons.Default.Devices),
    Account("账号", Icons.Default.AccountCircle),
}

private enum class ConnectFocus { Target, Password }

@Composable
internal fun HomeScreen(
    page: HomePage,
    onPageChange: (HomePage) -> Unit,
    directory: AccountDirectory,
    deviceId: String,
    online: Boolean,
    lanDevices: List<Event.LanDevice>,
    server: String,
    plan: NodePlan,
    onApplyPlan: (NodePlan) -> Unit,
    peer: String,
    onPeerChange: (String) -> Unit,
    pwd: String,
    onPwdChange: (String) -> Unit,
    connecting: String?,
    method: ConnectionMethod,
    onMethodChange: (ConnectionMethod) -> Unit,
    hasNode: Boolean,
    error: String?,
    onConnect: () -> Boolean,
    onOpenSettings: () -> Unit,
) {
    val context = LocalContext.current
    val recent = remember(context) { Prefs(context).recentPeer }
    val scope = rememberCoroutineScope()
    val pageState = rememberSaveableStateHolder()
    val connectScroll = rememberScrollState()
    val devicesScroll = rememberScrollState()
    val accountScroll = rememberScrollState()
    val scroll = when (page) {
        HomePage.Connect -> connectScroll
        HomePage.Devices -> devicesScroll
        HomePage.Account -> accountScroll
    }
    var requestedFocus by remember { mutableStateOf<ConnectFocus?>(null) }
    fun fillTarget(target: String, focus: ConnectFocus? = null) {
        if (target != peer) onPwdChange("")
        onMethodChange(ConnectionMethod.forTarget(target))
        onPeerChange(target)
        requestedFocus = focus
        onPageChange(HomePage.Connect)
        scope.launch { connectScroll.scrollTo(0) }
    }
    fun selectMethod(next: ConnectionMethod) {
        if (next == method) return
        onMethodChange(next)
        onPeerChange("")
        onPwdChange("")
    }

    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(
            Modifier.widthIn(max = 640.dp).fillMaxWidth().padding(start = 20.dp, end = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                "轻舟远程",
                Modifier.weight(1f).semantics { heading() },
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.Bold,
            )
            IconButton(onClick = onOpenSettings) {
                Icon(Icons.Default.Settings, contentDescription = "设置")
            }
        }
        TabRow(
            selectedTabIndex = page.ordinal,
            modifier = Modifier.widthIn(max = 640.dp),
            containerColor = MaterialTheme.colorScheme.background,
        ) {
            HomePage.entries.forEach { item ->
                Tab(
                    selected = page == item,
                    onClick = { onPageChange(item) },
                    text = { Text(item.label) },
                    icon = { Icon(item.icon, contentDescription = null) },
                )
            }
        }
        Column(
            Modifier.widthIn(max = 640.dp).fillMaxWidth().weight(1f)
                .verticalScroll(scroll).padding(horizontal = 16.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            when (page) {
                HomePage.Connect -> {
                    var streaming by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf("轻舟远控", "高性能串流").forEachIndexed { index, label ->
                            androidx.compose.material3.FilterChip(
                                selected = streaming == (index == 1),
                                onClick = { streaming = index == 1 },
                                label = { Text(label) }, shape = ControlShape,
                            )
                        }
                    }
                    if (streaming) {
                        DeviceCard("Sunshine + Moonlight") {
                            Text("在电脑上打开 Sunshine，填写主机地址并核对标识。在 Moonlight 中完成 PIN 配对后选择桌面或游戏。")
                            MoonlightSettings(hosts = plan.sunshineHosts, policy = plan.mode)
                            if (plan.forcedRelay.isEmpty()) {
                                TextButton(onClick = {
                                    openMoonlight(context).onFailure {
                                        Toast.makeText(context, it.message, Toast.LENGTH_LONG).show()
                                    }
                                }) { Text("打开已配对的 Moonlight") }
                            }
                        }
                    } else {
                        ConnectForm(peer, onPeerChange, pwd, onPwdChange, connecting, method, ::selectMethod,
                            hasNode, error, requestedFocus, { requestedFocus = null }, onConnect)
                        if (method == ConnectionMethod.LanAddress) {
                            TargetRow(Icons.Default.Wifi, "查找局域网设备", "查看已发现的设备") { onPageChange(HomePage.Devices) }
                        }
                        LocalDevice(deviceId, online, connecting, server, plan, onOpenSettings)
                        if (recent.isNotBlank()) {
                            DeviceCard("最近连接") {
                                TargetRow(Icons.Default.History, recent, "填入连接信息") { fillTarget(recent) }
                            }
                        }
                    }
                }
                HomePage.Devices -> {
                    DeviceCard("局域网发现") {
                        TextButton(onClick = {
                            selectMethod(ConnectionMethod.LanAddress)
                            requestedFocus = ConnectFocus.Target
                            onPageChange(HomePage.Connect)
                            scope.launch { connectScroll.scrollTo(0) }
                        }) { Text("手工输入局域网地址") }
                        if (lanDevices.isEmpty()) {
                            Text(if (connecting != null) "正在启动客户端…"
                                else "尚未收到设备广播。确认电脑端轻舟正在运行，且两台设备在同一局域网。")
                        } else {
                            Text("选择设备以填入地址，再使用电脑端显示的临时密码连接。",
                                style = MaterialTheme.typography.bodySmall)
                        }
                        lanDevices.sortedWith(compareBy({ it.name }, { it.addr })).forEachIndexed { index, device ->
                            if (index > 0) HorizontalDivider()
                            TargetRow(
                                Icons.Default.Wifi,
                                device.name.ifBlank { device.addr },
                                listOf(device.platform, device.addr).filter(String::isNotBlank).joinToString(" · "),
                            ) { fillTarget(device.addr, ConnectFocus.Password) }
                        }
                    }
                    pageState.SaveableStateProvider(HomePage.Devices.name) {
                        AccountDevices(directory, deviceId, { onPageChange(HomePage.Account) }) { fillTarget(it) }
                    }
                }
                HomePage.Account -> {
                    pageState.SaveableStateProvider(HomePage.Account.name) {
                        AccountPanel(directory, plan, onApplyPlan)
                    }
                    if (directory.token.isNotEmpty()) {
                        TargetRow(Icons.Default.Devices, "查看账号设备", "打开设备列表") {
                            onPageChange(HomePage.Devices)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LocalDevice(
    deviceId: String,
    online: Boolean,
    connecting: String?,
    server: String,
    plan: NodePlan,
    onOpenSettings: () -> Unit,
) {
    val clipboard = LocalClipboardManager.current
    val colors = MaterialTheme.colorScheme
    val muted = colors.onSurfaceVariant
    val signal = when {
        online -> "信令在线"
        server.isBlank() -> "仅局域网"
        connecting != null -> "信令连接中"
        else -> "信令离线"
    }
    val currentNode = when (server) {
        "" -> "未选择节点"
        Prefs.OFFICIAL_SERVER -> "官方服务器"
        else -> server
    }
    val policy = when (plan.mode) {
        "automatic" -> "自动"
        "ordered" -> "顺序"
        "locked_signal" -> "锁定信令"
        else -> "指定中继"
    }
    OutlinedCard(
        Modifier.fillMaxWidth(),
        shape = PanelShape,
        colors = CardDefaults.outlinedCardColors(containerColor = colors.surface),
    ) {
        Column(
            Modifier.padding(start = 18.dp, top = 16.dp, end = 12.dp, bottom = 8.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(Modifier.size(8.dp).background(if (online) Color(0xFF18A058) else muted, CircleShape))
                Text(signal, color = muted, style = MaterialTheme.typography.labelMedium)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("本机 ID", color = muted, style = MaterialTheme.typography.labelLarge)
                    Text(
                        deviceId.chunked(3).joinToString(" "),
                        style = MaterialTheme.typography.headlineSmall,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                    )
                }
                IconButton(onClick = { clipboard.setText(AnnotatedString(deviceId)) }) {
                    Icon(Icons.Default.ContentCopy, contentDescription = "复制本机 ID", tint = muted)
                }
            }
            HorizontalDivider(color = colors.outlineVariant)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Column(Modifier.weight(1f)) {
                    Text(currentNode, style = MaterialTheme.typography.bodyMedium)
                    if (server.isNotBlank()) {
                        Text("${plan.name} · $policy", color = muted, style = MaterialTheme.typography.bodySmall)
                    }
                }
                TextButton(onClick = onOpenSettings, shape = ControlShape) {
                    Icon(Icons.Default.Tune, contentDescription = null, modifier = Modifier.size(18.dp))
                    Text("配置节点", Modifier.padding(start = 6.dp))
                }
            }
        }
    }
}

@Composable
private fun ConnectForm(
    peer: String,
    onPeerChange: (String) -> Unit,
    pwd: String,
    onPwdChange: (String) -> Unit,
    connecting: String?,
    method: ConnectionMethod,
    onMethodChange: (ConnectionMethod) -> Unit,
    hasNode: Boolean,
    error: String?,
    requestedFocus: ConnectFocus?,
    onFocusHandled: () -> Unit,
    onConnect: () -> Boolean,
) {
    val targetFocus = remember { FocusRequester() }
    val passwordFocus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    val direct = method == ConnectionMethod.LanAddress
    LaunchedEffect(requestedFocus) {
        when (requestedFocus) {
            ConnectFocus.Target -> targetFocus.requestFocus()
            ConnectFocus.Password -> passwordFocus.requestFocus()
            null -> return@LaunchedEffect
        }
        keyboard?.show()
        onFocusHandled()
    }
    fun submit() {
        if (connecting == null && onConnect()) keyboard?.hide()
    }
    OutlinedCard(Modifier.fillMaxWidth(), shape = PanelShape) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("连接电脑", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
            TabRow(
                selectedTabIndex = method.ordinal,
                containerColor = MaterialTheme.colorScheme.surface,
            ) {
                ConnectionMethod.entries.forEach { option ->
                    Tab(selected = method == option, onClick = { onMethodChange(option) }, text = { Text(option.label) })
                }
            }
            if (direct || !hasNode) {
                Text(if (direct) "填写电脑端的主机名或 IP 和端口。局域网直连无需节点。"
                    else "通过设备 ID 连接需要配置节点。", style = MaterialTheme.typography.bodyMedium)
            }
            OutlinedTextField(
                shape = ControlShape,
                value = peer,
                onValueChange = { onPeerChange(it.take(261)) },
                label = { Text(if (direct) "主机名或 IP 和端口" else "对方设备 ID") },
                placeholder = { Text(if (direct) "192.168.1.20:21118" else "9 位设备 ID") },
                singleLine = true,
                isError = error != null,
                supportingText = error?.let { message ->
                    { Text(message, Modifier.semantics { liveRegion = LiveRegionMode.Polite }) }
                },
                keyboardOptions = KeyboardOptions(keyboardType = if (direct) KeyboardType.Uri else KeyboardType.Number, imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { passwordFocus.requestFocus() }),
                modifier = Modifier.fillMaxWidth().focusRequester(targetFocus),
            )
            OutlinedTextField(
                shape = ControlShape,
                value = pwd,
                onValueChange = onPwdChange,
                label = { Text("临时密码") },
                supportingText = if (direct) {
                    { Text("请输入电脑端的一次性密码或协助码。仅用固定密码时，请在电脑首页开启“本次局域网协助”。连接仍需电脑批准。") }
                } else null,
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { submit() }),
                modifier = Modifier.fillMaxWidth().focusRequester(passwordFocus),
            )
            if (connecting != null) {
                Text(connecting, style = MaterialTheme.typography.bodySmall)
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            Button(
                onClick = ::submit,
                enabled = connecting == null,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = ControlShape,
            ) {
                Text(if (connecting != null) "正在初始化…" else if (direct) "局域网直连" else "连接设备")
            }
        }
    }
}

@Composable
private fun TargetRow(icon: ImageVector, title: String, details: String, onClick: () -> Unit) {
    Surface(
        onClick = onClick,
        shape = ControlShape,
        modifier = Modifier.fillMaxWidth(),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
    ) {
        Row(
            Modifier.padding(horizontal = 10.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(title, style = MaterialTheme.typography.titleSmall)
                Text(details, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            }
            Icon(Icons.AutoMirrored.Filled.ArrowForward, contentDescription = null)
        }
    }
}
