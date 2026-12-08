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
import androidx.compose.foundation.clickable
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.History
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
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.activity.compose.BackHandler
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.saveable.rememberSaveable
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
        primaryContainer = Color(0xFF183456),
        onPrimaryContainer = Color(0xFFD8E9FF),
        background = Color(0xFF0E1014),
        surface = Color(0xFF171A21),
        onSurface = Color(0xFFE8EAF0),
    )
} else {
    lightColorScheme(
        primary = Brand,
        primaryContainer = Color(0xFFE0EBFF),
        onPrimaryContainer = Color(0xFF122D55),
        background = Color(0xFFF5F7FB),
        surface = Color.White,
        onSurface = Color(0xFF1A1D24),
    )
}

@Composable
fun QingzhouApp(invitation: String?, clearInvitation: () -> Unit) {
    MaterialTheme(colorScheme = scheme(isSystemInDarkTheme())) {
        Surface(Modifier.fillMaxSize()) {
            Root(invitation, clearInvitation)
        }
    }
}

@Composable
private fun Root(invitation: String?, clearInvitation: () -> Unit) {
    val ctx = LocalContext.current
    val prefs = remember { Prefs(ctx) }
    val engine = Engine.instance
    val snack = remember { SnackbarHostState() }
    // Snackbar 是 suspend 的，按钮回调里要经 scope 调用
    val scope = rememberCoroutineScope()

    var nodePlan by remember { mutableStateOf(prefs.nodePlan) }
    val server = remember(nodePlan) { nodePlan.registration() }
    val activeServer by engine.onlineServer.collectAsStateWithLifecycle()
    fun applyPlan(plan: com.qingzhou.remote.NodePlan) {
        prefs.nodePlan = plan
        nodePlan = plan
    }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if (event == androidx.lifecycle.Lifecycle.Event.ON_RESUME) {
                prefs.pendingTailnet?.let { endpoint ->
                    prefs.pendingTailnet = null
                    val current = prefs.nodePlan
                    val nodes = (current.nodes.map { it.copy(selected = it.address == endpoint) } +
                        com.qingzhou.remote.ServerNode(endpoint, true)).distinctBy { it.address }
                    applyPlan(current.copy(nodes = nodes, lockedSignal = "", forcedRelay = ""))
                }
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    var peer by remember { mutableStateOf(prefs.lastPeer) }
    var pwd by remember { mutableStateOf(prefs.lastPwd) }
    val inSession by engine.inSession.collectAsStateWithLifecycle()
    val progress = ConnectionProgressState
    val activePeer by engine.peer.collectAsStateWithLifecycle()
    var showSettings by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(invitation) { if (invitation != null) showSettings = true }
    val sessionId by engine.sessionId.collectAsStateWithLifecycle()
    var secondaryOn by remember(sessionId) { mutableStateOf(false) }
    val lanDevices by engine.lanDevices.collectAsStateWithLifecycle()
    val online by engine.online.collectAsStateWithLifecycle()
    BackHandler(enabled = showSettings && !inSession) { showSettings = false }

    // 首次进入：服务器地址和 ID 都从本地读，自动上线
    val startedServer by engine.startedServer.collectAsStateWithLifecycle()
    var preparedServer by remember { mutableStateOf<String?>(null) }
    val starting = preparedServer != server || startedServer != server
    LaunchedEffect(server, nodePlan.mode, nodePlan.lockedSignal, nodePlan.forcedRelay) {
        preparedServer = null
        // 接收文件落到 App 自己的外部目录，不需要存储权限，卸载时随之清理
        withContext(Dispatchers.IO) {
            val dl = File(ctx.getExternalFilesDir(null), "Downloads").apply { mkdirs() }
            engine.setDownloadDir(dl.absolutePath)
        }
        engine.codecPreference = Prefs(ctx, peer.trim()).codecPref
        engine.start(server, prefs.deviceId, prefs.deviceName, ctx.filesDir.absolutePath, ctx.noBackupFilesDir.absolutePath, nodePlan.lockedSignal, nodePlan.forcedRelay, nodePlan.mode == "automatic")
        preparedServer = server
    }

    // 事件 → 界面
    LaunchedEffect(Unit) {
        fun notify(message: String) {
            scope.launch { snack.showSnackbar(message) }
        }
        engine.events.collect { e ->
            when (e) {
                is Event.Connected -> {
                    val target = engine.connectionTarget
                    if (target.isNotBlank()) withContext(Dispatchers.IO) {
                        val snapshot = com.qingzhou.remote.core.NativeBridge.nativeRouteDiagnostics(engine.handle())
                        val route = runCatching { org.json.JSONObject(snapshot).getJSONArray("history").getJSONObject(0) }.getOrNull()
                        if (route != null) Prefs(ctx, target).lastRoute = route.toString()
                    }
                }
                is Event.Online -> notify("已连上服务器 · ${e.server}")
                is Event.Offline -> if (e.retry > 0) notify("服务器断开：${e.reason}（${e.retry} 秒后重试）")
                is Event.Failed -> if (progress.stages.isEmpty()) notify(e.reason)
                is Event.Ended -> {
                    secondaryOn = false
                    notify(e.reason)
                }
                is Event.IncomingRejected -> notify("${e.from} 想连你，手机版暂不支持被控")
                is Event.FileBegin -> notify(
                    if (e.dir == "up") "正在发送 ${e.name}" else "正在接收 ${e.name}"
                )
                is Event.FileDone -> {
                    if (e.dir == "up") {
                        notify("已发送 ${e.name}")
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
                is Event.FileFailed -> notify("文件传输失败：${e.reason}")
                is Event.Clipboard -> notify("对方剪贴板：${e.text.take(40)}")
                else -> {}
            }
        }
    }

    Scaffold(
        snackbarHost = { SnackbarHost(snack) },
        containerColor = MaterialTheme.colorScheme.background,
    ) { pad ->
        // 会话页自己吃掉整块屏（沉浸式），不能套 Scaffold 的内边距，
        // 否则状态栏那条会被留白，刘海两边是黑的
        Box(Modifier.fillMaxSize().then(if (inSession) Modifier else Modifier.padding(pad))) {
            if (inSession) {
                androidx.compose.runtime.key(sessionId) {
                    SessionScreen(
                        snack = snack,
                        peer = activePeer.ifBlank { peer },
                        deviceKey = engine.connectionTarget,
                        path = progress.path,
                        plan = nodePlan,
                        onBack = { engine.disconnect() },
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
                }
            } else if (progress.stages.isNotEmpty()) {
                BackHandler { progress.leave() }
                ConnectionProgress(peer, progress.stages, progress.failure, progress.cancelling,
                    onLeave = progress::leave, onRetry = { progress.connect(peer.trim(), pwd) })
            } else if (showSettings) {
                SettingsScreen(prefs, nodePlan, activeServer.takeIf { online }.orEmpty(),
                    onClose = { clearInvitation(); showSettings = false }, onApply = ::applyPlan,
                    invitation = invitation, clearInvitation = clearInvitation)
            } else {
                HomeScreen(
                    deviceId = prefs.deviceId,
                    online = online,
                    lanDevices = lanDevices,
                    plan = nodePlan,
                    server = activeServer.takeIf { online && it.isNotBlank() } ?: nodePlan.selected.firstOrNull().orEmpty(),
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
                    connecting = if (starting) "正在连接服务器" else null,
                    onConnect = {
                        val target = peer.trim()
                        val lanDirect = serverEndpoint(target, requirePort = true) != null
                        if (target.isBlank() || (!lanDirect && server.isBlank())) {
                            scope.launch { snack.showSnackbar(if (lanDirect) "请填写局域网 IP:端口" else "请先填服务器地址") }
                        } else {
                            engine.setCodecPref(Prefs(ctx, target).codecPref)
                            progress.connect(target, pwd)
                        }
                    },
                    onOpenSettings = { showSettings = true },
                )
            }
        }
    }

}

/* ------------------------------- 首页 ------------------------------- */

@Composable
private fun HomeScreen(
    deviceId: String,
    online: Boolean,
    lanDevices: List<Event.LanDevice>,
    server: String,
    plan: com.qingzhou.remote.NodePlan,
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
    val prefs = remember { Prefs(ctx) }
    val recent = remember { prefs.lastPeer }
    val surface = MaterialTheme.colorScheme.surface

    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // ── 标题栏 ────────────────────────────────────────────────
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("轻舟远程", fontSize = 22.sp, fontWeight = FontWeight.Bold)
            Spacer(Modifier.width(8.dp))
            StatusChip(online, server.isBlank())
            Spacer(Modifier.weight(1f))
            IconButton(onClick = onOpenSettings) {
                Icon(Icons.Default.Settings, contentDescription = "设置", tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }

        if (server.isBlank()) {
            Card { Column(Modifier.fillMaxWidth().padding(16.dp)) {
                Text("选择连接节点", style = MaterialTheme.typography.titleMedium)
                Text("通过邀请、配置文件或手动添加节点连接设备 ID。局域网地址可以直接连接。")
                TextButton(onClick = onOpenSettings) { Text("配置节点") }
            } }
        }

        if (server.isNotBlank()) {
            TextButton(onClick = onOpenSettings) { Text("节点配置 · " + plan.name + " · " + when (plan.mode) {
                "automatic" -> "自动"; "ordered" -> "顺序"; "locked_signal" -> "锁定信令"; else -> "指定中继"
            }) }
        }

        // ── 连接其他设备 ──────────────────────────────────────────
        Card(
            colors = CardDefaults.cardColors(containerColor = surface),
            shape = RoundedCornerShape(16.dp),
        ) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("连接电脑", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)

                OutlinedTextField(
                    value = peer,
                    onValueChange = { v -> onPeerChange(v.trim().take(255)) },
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
                    placeholder = { Text("对方首页上显示的那串") },
                    singleLine = true,
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(),
                )

                if (connecting != null) {
                    Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.primaryContainer) {
                        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text("连接状态", style = MaterialTheme.typography.labelMedium)
                            Text(connecting, style = MaterialTheme.typography.bodyMedium)
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                        }
                    }
                }

                Button(
                    onClick = onConnect,
                    enabled = connecting == null && (peer.matches(Regex("[0-9]{9}")) || serverEndpoint(peer, requirePort = true) != null),
                    modifier = Modifier.fillMaxWidth().height(48.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = Brand),
                ) {
                    Text(if (connecting == null) "连接设备" else "连接中…", fontSize = 15.sp)
                }
            }
        }

        MoonlightSessionButton(0L, plan.sunshineHosts, plan.mode)
        if (plan.lockedSignal.isEmpty() && plan.forcedRelay.isEmpty()) {
            TextButton(onClick = { openMoonlight(ctx).onFailure {
                Toast.makeText(ctx, it.message, Toast.LENGTH_LONG).show()
            } }) { Text("打开本机 Moonlight") }
        }

        // ── 最近连接：一条就够，省得每次重新输 ──────────────────────
        if (recent.isNotBlank() && recent != peer) {
            Card(
                colors = CardDefaults.cardColors(containerColor = surface),
                shape = RoundedCornerShape(16.dp),
                modifier = Modifier.clickable {
                    onPeerChange(recent)
                },
            ) {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Default.History, contentDescription = null, tint = Color(0xFF9AA0AC), modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(12.dp))
                    Column(Modifier.weight(1f)) {
                        Text("上次连接", fontSize = 11.sp, color = Color(0xFF8A90A0))
                        Text(recent, fontSize = 14.sp, fontFamily = FontFamily.Monospace)
                    }
                    Text("填入", fontSize = 12.sp, color = Brand)
                }
            }
        }

        // 局域网自动发现：信令服务器不在线时，这里仍会出现可直连设备。
        if (lanDevices.isNotEmpty()) {
            Text("局域网设备", fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(horizontal = 4.dp))
            lanDevices.forEach { d ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = surface),
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.fillMaxWidth().clickable {
                        onPeerChange(d.addr)
                    },
                ) {
                    Row(Modifier.fillMaxWidth().padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Default.Star, contentDescription = null, tint = Brand, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(10.dp))
                        Column(Modifier.weight(1f)) {
                            Text(d.name, fontSize = 14.sp)
                            Text("${d.platform} · ${d.addr}", fontSize = 11.sp, color = Color(0xFF8A90A0))
                        }
                        Text("填入", fontSize = 12.sp, color = Brand)
                    }
                }
            }
        }

        Surface(
            shape = RoundedCornerShape(20.dp),
            color = MaterialTheme.colorScheme.primaryContainer,
        ) {
            Row(Modifier.fillMaxWidth().padding(18.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("本机 ID", style = MaterialTheme.typography.labelMedium)
                    Text(deviceId.chunked(3).joinToString(" "), style = MaterialTheme.typography.titleLarge,
                        fontFamily = FontFamily.Monospace, fontWeight = FontWeight.Bold)
                    Text(when (server) { "" -> "仅局域网"; Prefs.OFFICIAL_SERVER -> "官方服务器"; else -> server },
                        style = MaterialTheme.typography.bodySmall)
                }
                IconButton(onClick = { clip.setText(AnnotatedString(deviceId)) }) {
                    Icon(Icons.Default.ContentCopy, contentDescription = "复制本机 ID")
                }
            }
        }
    }
}

/** 顶部状态胶囊 */
@Composable
private fun StatusChip(online: Boolean, lanOnly: Boolean) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = if (online) Color(0xFF18A058).copy(alpha = 0.12f) else Color(0xFF9AA0AC).copy(alpha = 0.15f),
    ) {
        Row(
            Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier
                    .size(6.dp)
                    .background(
                        if (online) Color(0xFF18A058) else Color(0xFF9AA0AC),
                        RoundedCornerShape(3.dp),
                    )
            )
            Spacer(Modifier.width(5.dp))
            Text(
                if (online) "在线" else if (lanOnly) "局域网" else "信令离线",
                fontSize = 11.sp,
                color = if (online) Color(0xFF18A058) else Color(0xFF9AA0AC),
            )
        }
    }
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
