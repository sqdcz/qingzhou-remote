package com.qingzhou.remote.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowBack
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import com.qingzhou.remote.BootHelper
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.Event
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private val Brand = Color(0xFF2C6EF2)
private val BrandDark = Color(0xFF1A45D8)

private fun scheme(dark: Boolean) = if (dark) {
    darkColorScheme(
        primary = Brand,
        background = Color(0xFF0E1014),
        surface = Color(0xFF171A21),
        onSurface = Color(0xFFE8EAF0),
    )
} else {
    lightColorScheme(
        primary = Brand,
        background = Color(0xFFF5F7FB),
        surface = Color.White,
        onSurface = Color(0xFF1A1D24),
    )
}

@Composable
fun QingzhouApp() {
    MaterialTheme(colorScheme = scheme(isSystemInDarkTheme())) {
        Surface(Modifier.fillMaxSize()) {
            Root()
        }
    }
}

@Composable
private fun Root() {
    val ctx = LocalContext.current
    val prefs = remember { Prefs(ctx) }
    val engine = Engine.instance
    val snack = remember { SnackbarHostState() }
    // Snackbar 是 suspend 的，按钮回调里要经 scope 调用
    val scope = rememberCoroutineScope()

    var server by remember { mutableStateOf(prefs.server) }
    var peer by remember { mutableStateOf(prefs.lastPeer) }
    var pwd by remember { mutableStateOf(prefs.lastPwd) }
    var inSession by remember { mutableStateOf(false) }
    var connecting by remember { mutableStateOf<String?>(null) }
    var showSettings by remember { mutableStateOf(false) }
    var showKeyboard by remember { mutableStateOf(false) }
    var secondaryOn by remember { mutableStateOf(false) }

    // 首次进入：服务器地址和 ID 都从本地读，自动上线
    LaunchedEffect(Unit) {
        if (server.isBlank()) {
            server = "127.0.0.1:21116"
            prefs.server = server
        }
        engine.start(server, prefs.deviceId, prefs.deviceName)
    }

    // 事件 → 界面
    LaunchedEffect(Unit) {
        engine.events.collect { e ->
            when (e) {
                is Event.Online -> snack.showSnackbar("已连上服务器")
                is Event.Offline -> snack.showSnackbar("服务器断开：${e.reason}（${e.retry} 秒后重试）")
                is Event.Connecting -> connecting = e.stage
                is Event.Failed -> {
                    connecting = null
                    snack.showSnackbar(e.reason)
                }
                is Event.Connected -> {
                    connecting = null
                    inSession = true
                    snack.showSnackbar("已连接 · ${e.path}")
                }
                is Event.Ended -> {
                    inSession = false
                    secondaryOn = false
                    connecting = null
                    snack.showSnackbar(e.reason)
                }
                is Event.IncomingRejected -> snack.showSnackbar("${e.from} 想连你，手机版暂不支持被控")
                is Event.Clipboard -> snack.showSnackbar("对方剪贴板：${e.text.take(40)}")
                else -> {}
            }
        }
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snack) },
        containerColor = MaterialTheme.colorScheme.background,
    ) { pad ->
        Box(Modifier.fillMaxSize().padding(pad)) {
            if (inSession) {
                SessionScreen(
                    onBack = {
                        engine.disconnect()
                        inSession = false
                    },
                    onKeyboard = { showKeyboard = true },
                    secondaryOn = secondaryOn,
                    onToggleSecondary = { view ->
                        val r = view?.visibleRemoteRect()
                        if (secondaryOn) {
                            engine.secondary(-1, 0, 0, 0)
                            secondaryOn = false
                        } else if (r != null) {
                            engine.secondary(r[0], r[1], r[2], r[3])
                            secondaryOn = true
                        } else {
                            // 已经铺满整屏了，没有"更小的可见区域"可选
                        }
                    },
                )
            } else {
                HomeScreen(
                    deviceId = prefs.deviceId,
                    online = engine.online.value,
                    server = server,
                    onServerChange = {
                        server = it
                        prefs.server = it
                    },
                    peer = peer,
                    onPeerChange = {
                        peer = it
                        prefs.lastPeer = it
                    },
                    pwd = pwd,
                    onPwdChange = {
                        pwd = it
                        prefs.lastPwd = it
                    },
                    connecting = connecting,
                    onConnect = {
                        if (server.isBlank()) {
                            scope.launch { snack.showSnackbar("请先填服务器地址") }
                        } else {
                            prefs.server = server
                            engine.start(server, prefs.deviceId, prefs.deviceName)
                            engine.connect(peer.trim(), pwd)
                        }
                    },
                    onOpenSettings = { showSettings = true },
                )
            }
        }
    }

    if (showSettings) {
        SettingsDialog(
            prefs = prefs,
            onClose = { showSettings = false },
        )
    }

    if (showKeyboard) {
        KeyboardDialog(
            onClose = { showKeyboard = false },
            onSend = { t ->
                engine.text(t)
                showKeyboard = false
            },
        )
    }
}

/* ------------------------------- 首页 ------------------------------- */

@Composable
private fun HomeScreen(
    deviceId: String,
    online: Boolean,
    server: String,
    onServerChange: (String) -> Unit,
    peer: String,
    onPeerChange: (String) -> Unit,
    pwd: String,
    onPwdChange: (String) -> Unit,
    connecting: String?,
    onConnect: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val clip = LocalClipboardManager.current
    val ctx = LocalContext.current

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column {
                Text("轻舟远程", fontSize = 24.sp, fontWeight = FontWeight.Bold)
                Text(
                    if (online) "● 已连接服务器" else "○ 未连接",
                    fontSize = 12.sp,
                    color = if (online) Color(0xFF18A058) else Color(0xFF9AA0AC),
                )
            }
            IconButton(onClick = onOpenSettings) {
                Icon(Icons.Default.Settings, contentDescription = "设置")
            }
        }

        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("本机 ID", fontSize = 12.sp, color = Color(0xFF8A90A0))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        deviceId,
                        fontSize = 30.sp,
                        fontWeight = FontWeight.Bold,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    Spacer(Modifier.width(10.dp))
                    IconButton(onClick = {
                        clip.setText(AnnotatedString(deviceId))
                    }) {
                        Icon(Icons.Default.ContentCopy, contentDescription = "复制", modifier = Modifier.size(18.dp))
                    }
                }
                Text("把这个 ID 告诉对方，他就能连到你", fontSize = 11.sp, color = Color(0xFF8A90A0))
            }
        }

        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("连接到电脑", fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                OutlinedTextField(
                    value = server,
                    onValueChange = onServerChange,
                    label = { Text("服务器地址") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                    placeholder = { Text("1.2.3.4:21116") },
                )
                OutlinedTextField(
                    value = peer,
                    onValueChange = { v -> onPeerChange(v.filter { it.isDigit() }.take(9)) },
                    label = { Text("对方 ID") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedTextField(
                    value = pwd,
                    onValueChange = onPwdChange,
                    label = { Text("密码") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(),
                )

                if (connecting != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(10.dp))
                        Text(connecting, fontSize = 13.sp)
                    }
                }

                Button(
                    onClick = onConnect,
                    enabled = connecting == null && peer.length >= 6,
                    modifier = Modifier.fillMaxWidth().height(48.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = Brand),
                ) {
                    Text(if (connecting == null) "连接" else "连接中…")
                }
            }
        }

        Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("提示", fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                Text(
                    "• 手机版是主控端：用手机看电脑、操作电脑\n" +
                        "• 电脑上需要运行客户端，并填同一个服务器地址\n" +
                        "• 电脑的 ID 和临时密码在它首页上",
                    fontSize = 12.sp,
                    color = Color(0xFF8A90A0),
                    lineHeight = 18.sp,
                )
            }
        }
    }
}

/* ------------------------------- 会话 ------------------------------- */

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SessionScreen(
    onBack: () -> Unit,
    onKeyboard: () -> Unit,
    secondaryOn: Boolean,
    onToggleSecondary: (RemoteView?) -> Unit,
) {
    val engine = Engine.instance
    var view by remember { mutableStateOf<RemoteView?>(null) }
    var stats by remember { mutableStateOf("") }

    LaunchedEffect(Unit) {
        while (true) {
            val s = engine.stats.value
            stats = "%.0f fps · %d kbps · %d ms".format(s.first, s.second, s.third)
            delay(1000)
        }
    }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        AndroidView(
            factory = { ctx ->
                RemoteView(ctx).also {
                    view = it
                    it.startLoop()
                }
            },
            modifier = Modifier.fillMaxSize(),
            update = { v ->
                view = v
                v.startLoop()
            },
        )

        // 顶部浮层：返回 / 副屏 / 键盘 / 断开
        Row(
            Modifier
                .fillMaxWidth()
                .background(Color(0xCC000000))
                .padding(horizontal = 6.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack) {
                Icon(Icons.Default.ArrowBack, contentDescription = "返回", tint = Color.White)
            }
            Text(stats, color = Color.White, fontSize = 11.sp)
            Spacer(Modifier.weight(1f))
            TextButton(onClick = { onToggleSecondary(view) }) {
                Icon(
                    Icons.Default.Star,
                    contentDescription = null,
                    tint = if (secondaryOn) Brand else Color.White,
                    modifier = Modifier.size(18.dp),
                )
                Spacer(Modifier.width(4.dp))
                Text(
                    if (secondaryOn) "退出副屏" else "设为副屏",
                    color = if (secondaryOn) Brand else Color.White,
                    fontSize = 12.sp,
                )
            }
            IconButton(onClick = onKeyboard) {
                Icon(Icons.Default.Keyboard, contentDescription = "键盘", tint = Color.White)
            }
        }
    }

    DisposableEffect(Unit) {
        onDispose { view?.stopLoop() }
    }
}

/* ------------------------------- 对话框 ------------------------------- */

@Composable
private fun SettingsDialog(prefs: Prefs, onClose: () -> Unit) {
    val ctx = LocalContext.current
    var autostart by remember { mutableStateOf(prefs.autostart) }

    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("设置") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text("开机自启", fontSize = 14.sp)
                        Text(
                            "开机后在后台保持在线，打开即连",
                            fontSize = 11.sp,
                            color = Color(0xFF8A90A0),
                        )
                    }
                    Switch(
                        checked = autostart,
                        onCheckedChange = { v ->
                            autostart = v
                            prefs.autostart = v
                            BootHelper.setEnabled(ctx, v)
                        },
                    )
                }
                Text("设备名：${prefs.deviceName}", fontSize = 12.sp, color = Color(0xFF8A90A0))
                Text("版本 1.0.0", fontSize = 12.sp, color = Color(0xFF8A90A0))
            }
        },
        confirmButton = {
            TextButton(onClick = onClose) { Text("关闭") }
        },
    )
}

@Composable
private fun KeyboardDialog(onClose: () -> Unit, onSend: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("发送文字") },
        text = {
            Column {
                TextField(
                    value = text,
                    onValueChange = { text = it },
                    placeholder = { Text("输入要发送到电脑的文字") },
                    modifier = Modifier.fillMaxWidth(),
                )
                Spacer(Modifier.height(8.dp))
                Text(
                    "支持中文：用输入法打完再点发送",
                    fontSize = 11.sp,
                    color = Color(0xFF8A90A0),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onSend(text) }, enabled = text.isNotEmpty()) { Text("发送") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("取消") } },
    )
}
