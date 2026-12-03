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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.LinearProgressIndicator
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
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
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
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import com.qingzhou.remote.BootHelper
import com.qingzhou.remote.Prefs
import android.widget.Toast
import com.qingzhou.remote.core.Downloads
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
        // 接收文件落到 App 自己的外部目录，不需要存储权限，卸载时随之清理
        val dl = File(ctx.getExternalFilesDir(null), "Downloads").apply { mkdirs() }
        engine.setDownloadDir(dl.absolutePath)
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
                is Event.FileBegin -> snack.showSnackbar(
                    if (e.dir == "up") "正在发送 ${e.name}" else "正在接收 ${e.name}"
                )
                is Event.FileDone -> {
                    if (e.dir == "up") {
                        snack.showSnackbar("已发送 ${e.name}")
                    } else {
                        // 收到的文件先落在 App 私有目录，这里搬到系统「下载」。
                        // 搬完之后用户在任何文件管理器里都能直接看到，不用再翻 Android/data。
                        scope.launch {
                            val r = withContext(Dispatchers.IO) {
                                Downloads.saveToPublic(ctx, File(e.path), e.name)
                            }
                            if (r.isSuccess) {
                                val res = snack.showSnackbar(
                                    "已存到「下载」：${e.name}",
                                    actionLabel = "打开",
                                    withDismissAction = true,
                                    duration = SnackbarDuration.Long,
                                )
                                if (res == SnackbarResult.ActionPerformed) {
                                    openUri(ctx, r.getOrNull(), Downloads.guessMime(e.name))
                                }
                            } else {
                                // 搬不过去（存储满、被系统拦）也不丢文件，仍在私有目录里
                                snack.showSnackbar(
                                    "已收到 ${e.name}，但没能存到「下载」（${r.exceptionOrNull()?.message}），文件留在应用内",
                                    duration = SnackbarDuration.Long,
                                )
                            }
                        }
                    }
                }
                is Event.FileFailed -> snack.showSnackbar("文件传输失败：${e.reason}")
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
                    snack = snack,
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
    snack: SnackbarHostState,
    onBack: () -> Unit,
    onKeyboard: () -> Unit,
    secondaryOn: Boolean,
    onToggleSecondary: (RemoteView?) -> Unit,
) {
    val ctx = LocalContext.current
    val engine = Engine.instance
    val scope = rememberCoroutineScope()
    var view by remember { mutableStateOf<RemoteView?>(null) }
    var stats by remember { mutableStateOf("") }
    var quality by remember { mutableStateOf(1) }
    var showMore by remember { mutableStateOf(false) }
    var showPad by remember { mutableStateOf(false) }
    var tx by remember { mutableStateOf<Tx?>(null) }
    val clip = LocalClipboardManager.current

    LaunchedEffect(Unit) {
        while (true) {
            val s = engine.stats.value
            stats = "%.0f fps · %d kbps · %d ms".format(s.first, s.second, s.third)
            delay(1000)
        }
    }

    // 传输进度：事件里带百分比，只保留最近一个，避免堆一屏
    LaunchedEffect(Unit) {
        engine.events.collect { e ->
            when (e) {
                is Event.FileBegin -> tx = Tx(e.name, 0f, 0, e.total, e.dir)
                is Event.FileProgress -> {
                    val cur = tx
                    if (cur != null && cur.name == e.name) {
                        val p = if (e.total > 0) e.done.toFloat() / e.total else 0f
                        tx = cur.copy(progress = p, done = e.done)
                    }
                }
                is Event.FileDone -> {
                    tx = tx?.copy(progress = 1f)
                    // 完成后停 2 秒再收起，让人看清"传完了"
                    delay(2000)
                    tx = null
                }
                is Event.FileFailed -> tx = null
                else -> {}
            }
        }
    }

    // 选文件：SAF 选完先拷到 cache（Rust 侧只能读普通路径，读不了 content://）
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val name = queryName(ctx, uri) ?: "file"
            val dst = File(ctx.cacheDir, "send").apply { mkdirs() }.resolve(name)
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    ctx.contentResolver.openInputStream(uri)?.use { ins ->
                        dst.outputStream().use { ins.copyTo(it) }
                    }
                    true
                }.getOrDefault(false)
            }
            if (!ok) {
                snack.showSnackbar("读取文件失败")
                return@launch
            }
            val id = engine.sendFile(dst.absolutePath)
            if (id == 0L) snack.showSnackbar("发送失败，检查是否已连接")
        }
    }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        AndroidView(
            factory = { c ->
                RemoteView(c).also {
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

        Column(Modifier.fillMaxWidth()) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .background(Color(0xCC000000))
                    .padding(horizontal = 2.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onBack) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "返回", tint = Color.White)
                }
                Text(stats, color = Color.White, fontSize = 11.sp)
                Spacer(Modifier.weight(1f))

                IconButton(onClick = { picker.launch(arrayOf("*/*")) }) {
                    Icon(Icons.Default.AttachFile, contentDescription = "发送文件", tint = Color.White)
                }
                TextButton(onClick = { onToggleSecondary(view) }) {
                    Icon(
                        Icons.Default.Star,
                        contentDescription = null,
                        tint = if (secondaryOn) Brand else Color.White,
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(Modifier.width(2.dp))
                    Text(
                        if (secondaryOn) "退出副屏" else "副屏",
                        color = if (secondaryOn) Brand else Color.White,
                        fontSize = 11.sp,
                    )
                }
                TextButton(onClick = { showPad = !showPad }) {
                    Text(
                        "控制板",
                        color = if (showPad) Brand else Color.White,
                        fontSize = 11.sp,
                    )
                }
                IconButton(onClick = onKeyboard) {
                    Icon(Icons.Default.Keyboard, contentDescription = "键盘", tint = Color.White)
                }
                Box {
                    IconButton(onClick = { showMore = true }) {
                        Icon(Icons.Default.MoreVert, contentDescription = "更多", tint = Color.White)
                    }
                    DropdownMenu(expanded = showMore, onDismissRequest = { showMore = false }) {
                        DropdownMenuItem(
                            text = { Text("画质：" + listOf("流畅", "均衡", "清晰")[quality]) },
                            onClick = {
                                quality = (quality + 1) % 3
                                engine.control(10 + quality)   // 10/11/12 → 内部转成 Quality
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("重新请求画面") },
                            onClick = {
                                engine.control(0)
                                showMore = false
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("复位缩放") },
                            onClick = {
                                view?.resetView()
                                showMore = false
                            },
                        )
                        DropdownMenuItem(
                            text = {
                                Text(if (view?.fitMode == RemoteView.FitMode.FILL) "画面：铺满（点切整屏）" else "画面：整屏（点切铺满）")
                            },
                            onClick = {
                                val mode = view?.cycleFitMode()
                                scope.launch {
                                    snack.showSnackbar(if (mode == RemoteView.FitMode.FILL) "画面铺满屏幕，双指可平移" else "整屏显示，可能留黑边")
                                }
                                showMore = false
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("发送剪贴板") },
                            onClick = {
                                showMore = false
                                scope.launch {
                                    snack.showSnackbar("在「键盘」里长按粘贴，或复制文本后再点这里")
                                }
                            },
                        )
                    }
                }
            }

            val t = tx
            if (t != null) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .background(Color(0xE6000000))
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(
                            (if (t.dir == "up") "发送 " else "接收 ") + t.name,
                            color = Color.White,
                            fontSize = 12.sp,
                            maxLines = 1,
                        )
                        Spacer(Modifier.height(4.dp))
                        LinearProgressIndicator(
                            progress = { t.progress },
                            modifier = Modifier.fillMaxWidth().height(3.dp),
                            color = Brand,
                        )
                    }
                    Spacer(Modifier.width(10.dp))
                    Text("${(t.progress * 100).toInt()}%", color = Color.White, fontSize = 11.sp)
                }
            }
        }

        // 虚拟控制板：手机上精确右键/滚轮/中键很难用手指做，给一排显式按钮。
        // 画布区双指上下滑也是滚轮，但有些人习惯点按钮，两种都留着。
        if (showPad) {
            Row(
                Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 16.dp)
                    .background(Color(0xDD1A1D24), RoundedCornerShape(12.dp))
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                PadButton("◉ 左键") { view?.clickButton(0) }
                PadButton("◎ 右键") { view?.clickButton(1) }
                PadButton("⬤ 中键") { view?.clickButton(2) }
                VerticalDivider()
                PadButton("↑ 滚") { view?.scroll(1) }
                PadButton("↓ 滚") { view?.scroll(-1) }
            }
        }
    }

    DisposableEffect(Unit) {
        onDispose { view?.stopLoop() }
    }
}

@Composable
private fun PadButton(label: String, onClick: () -> Unit) {
    TextButton(
        onClick = onClick,
        modifier = Modifier.background(Color(0x33FFFFFF), RoundedCornerShape(8.dp)),
    ) {
        Text(label, color = Color.White, fontSize = 12.sp)
    }
}

@Composable
private fun VerticalDivider() {
    Box(
        Modifier
            .width(1.dp)
            .height(24.dp)
            .background(Color(0x55FFFFFF))
    )
}

private data class Tx(
    val name: String,
    val progress: Float,
    val done: Long,
    val total: Long,
    val dir: String,
)

private fun queryName(ctx: android.content.Context, uri: Uri): String? {
    if (uri.scheme == "file") return uri.lastPathSegment
    return runCatching {
        ctx.contentResolver.query(uri, null, null, null, null)?.use { c ->
            val i = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (i >= 0 && c.moveToFirst()) c.getString(i) else null
        }
    }.getOrNull()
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

/**
 * 用系统默认应用打开收到的文件。
 *
 * 文件在 `Android/data/<包名>/files/Downloads` 下面，用户自己翻要装文件管理器，
 * 所以收完给一个直达入口。没有能处理的应用（比如没装的 .zip）就回退
 * 到文件管理器定位，总比什么都不发生强。
 */
/** 打开一个已保存的 uri（MediaStore 给的 content:// 或旧版 file://） */
private fun openUri(ctx: android.content.Context, uri: Uri?, mime: String) {
    if (uri == null) {
        Toast.makeText(ctx, "打不开这个文件", Toast.LENGTH_SHORT).show()
        return
    }
    try {
        val intent = android.content.Intent(android.content.Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mime)
            addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        ctx.startActivity(intent)
    } catch (_: Exception) {
        Toast.makeText(ctx, "没有能打开这种文件的应用", Toast.LENGTH_SHORT).show()
    }
}

private fun openFile(ctx: android.content.Context, path: String) {
    if (path.isBlank()) return
    val f = File(path)
    if (!f.exists()) return
    val uri = androidx.core.content.FileProvider.getUriForFile(
        ctx,
        "${ctx.packageName}.files",
        f,
    )
    val mime = ctx.contentResolver.getType(uri) ?: guessMime(f.name)
    val view = android.content.Intent(android.content.Intent.ACTION_VIEW).apply {
        setDataAndType(uri, mime)
        addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    val r = runCatching { ctx.startActivity(view) }
    if (r.isFailure) {
        // 没有应用能打开：至少把所在目录交给文件管理器
        runCatching {
            ctx.startActivity(
                android.content.Intent(android.content.Intent.ACTION_VIEW).apply {
                    setDataAndType(uri, "*/*")
                    addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
            )
        }
    }
}

private fun guessMime(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
    "jpg", "jpeg" -> "image/jpeg"
    "png" -> "image/png"
    "gif" -> "image/gif"
    "webp" -> "image/webp"
    "mp4" -> "video/mp4"
    "mp3" -> "audio/mpeg"
    "pdf" -> "application/pdf"
    "txt", "log", "md" -> "text/plain"
    "zip" -> "application/zip"
    "apk" -> "application/vnd.android.package-archive"
    else -> "application/octet-stream"
}
