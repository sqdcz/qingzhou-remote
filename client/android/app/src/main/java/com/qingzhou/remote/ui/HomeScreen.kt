package com.qingzhou.remote.ui

import android.widget.Toast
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
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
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

private val deviceIdPattern = Regex("[0-9]{9}")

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
    peer: String,
    onPeerChange: (String) -> Unit,
    pwd: String,
    onPwdChange: (String) -> Unit,
    connecting: String?,
    onConnect: () -> Unit,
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
    fun fillTarget(target: String) {
        onPeerChange(target)
        onPageChange(HomePage.Connect)
        scope.launch { connectScroll.scrollTo(0) }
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
                    LocalDevice(deviceId, online, connecting, server, plan, onOpenSettings)
                    ConnectForm(peer, onPeerChange, pwd, onPwdChange, connecting, server.isBlank(), onConnect)
                    if (recent.isNotBlank()) {
                        DeviceCard("最近连接") {
                            TargetRow(Icons.Default.History, recent, "填入连接信息") { fillTarget(recent) }
                        }
                    }
                    MoonlightSessionButton(0L, plan.sunshineHosts, plan.mode)
                    if (plan.lockedSignal.isEmpty() && plan.forcedRelay.isEmpty()) {
                        TextButton(onClick = {
                            openMoonlight(context).onFailure {
                                Toast.makeText(context, it.message, Toast.LENGTH_LONG).show()
                            }
                        }) { Text("打开本机 Moonlight") }
                    }
                }
                HomePage.Devices -> {
                    DeviceCard("局域网发现") {
                        if (lanDevices.isEmpty()) {
                            Text("尚未发现局域网设备。请确认两台设备连接到同一局域网。")
                        }
                        lanDevices.forEachIndexed { index, device ->
                            if (index > 0) HorizontalDivider()
                            TargetRow(
                                Icons.Default.Wifi,
                                device.name.ifBlank { device.addr },
                                listOf(device.platform, device.addr).filter(String::isNotBlank).joinToString(" · "),
                            ) { fillTarget(device.addr) }
                        }
                    }
                    pageState.SaveableStateProvider(HomePage.Devices.name) {
                        AccountDevices(directory, { onPageChange(HomePage.Account) }, ::fillTarget)
                    }
                }
                HomePage.Account -> {
                    pageState.SaveableStateProvider(HomePage.Account.name) {
                        AccountPanel(directory)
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
    val muted = Color(0xFFCDDBF3)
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
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(24.dp))
            .background(Brush.horizontalGradient(listOf(Color(0xFF102445), Color(0xFF21447D))))
            .padding(start = 18.dp, top = 16.dp, end = 12.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(Modifier.size(8.dp).background(if (online) Color(0xFF67E3B3) else muted, CircleShape))
            Text(signal, color = muted, style = MaterialTheme.typography.labelMedium)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("本机 ID", color = muted, style = MaterialTheme.typography.labelLarge)
                Text(
                    deviceId.chunked(3).joinToString(" "),
                    color = Color.White,
                    style = MaterialTheme.typography.headlineSmall,
                    fontFamily = FontFamily.Monospace,
                    fontWeight = FontWeight.Bold,
                )
            }
            IconButton(onClick = { clipboard.setText(AnnotatedString(deviceId)) }) {
                Icon(Icons.Default.ContentCopy, contentDescription = "复制本机 ID", tint = Color.White)
            }
        }
        HorizontalDivider(color = Color.White.copy(alpha = 0.24f))
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Column(Modifier.weight(1f)) {
                Text(currentNode, color = Color.White, style = MaterialTheme.typography.bodyMedium)
                if (server.isNotBlank()) {
                    Text("${plan.name} · $policy", color = muted, style = MaterialTheme.typography.bodySmall)
                }
            }
            TextButton(onClick = onOpenSettings) {
                Icon(Icons.Default.Tune, contentDescription = null, tint = muted, modifier = Modifier.size(18.dp))
                Text("配置节点", Modifier.padding(start = 6.dp), color = Color.White)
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
    needsNode: Boolean,
    onConnect: () -> Unit,
) {
    OutlinedCard(Modifier.fillMaxWidth(), shape = RoundedCornerShape(20.dp)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("连接电脑", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
            if (needsNode) {
                Text("设备 ID 连接需要节点。局域网地址可以直接连接。", style = MaterialTheme.typography.bodyMedium)
            }
            OutlinedTextField(
                value = peer,
                onValueChange = { onPeerChange(it.trim().take(255)) },
                label = { Text("对方设备 ID 或局域网地址") },
                placeholder = { Text("9 位设备 ID 或主机:端口") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = pwd,
                onValueChange = onPwdChange,
                label = { Text("临时密码") },
                singleLine = true,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                modifier = Modifier.fillMaxWidth(),
            )
            if (connecting != null) {
                Text(connecting, style = MaterialTheme.typography.bodySmall)
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            Button(
                onClick = onConnect,
                enabled = connecting == null && (deviceIdPattern.matches(peer) || serverEndpoint(peer, requirePort = true) != null),
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                shape = RoundedCornerShape(12.dp),
            ) {
                Text(if (connecting == null) "连接设备" else "连接中…")
            }
        }
    }
}

@Composable
private fun TargetRow(icon: ImageVector, title: String, details: String, onClick: () -> Unit) {
    Surface(onClick = onClick, shape = RoundedCornerShape(12.dp), modifier = Modifier.fillMaxWidth()) {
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
