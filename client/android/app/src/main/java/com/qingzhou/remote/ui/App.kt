package com.qingzhou.remote.ui

import android.net.Uri
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Shapes
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.core.Downloads
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.Event
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

internal val ControlShape = RoundedCornerShape(8.dp)
internal val PanelShape = RoundedCornerShape(10.dp)

private val AppShapes = Shapes(
    extraSmall = ControlShape,
    small = ControlShape,
    medium = PanelShape,
    large = PanelShape,
    extraLarge = PanelShape,
)

private fun scheme(dark: Boolean) = if (dark) {
    darkColorScheme(
        primary = Color(0xFF7BA6FF),
        onPrimary = Color(0xFF0D1930),
        primaryContainer = Color(0xFF1C2740),
        onPrimaryContainer = Color(0xFFD8E9FF),
        background = Color(0xFF16181C),
        surface = Color(0xFF1E2127),
        onSurface = Color(0xFFE8EAF0),
        surfaceVariant = Color(0xFF24272E),
        onSurfaceVariant = Color(0xFFA0A8B4),
        outline = Color(0xFF828B9B),
        outlineVariant = Color(0xFF373C46),
    )
} else {
    lightColorScheme(
        primary = Color(0xFF1F5CDC),
        onPrimary = Color.White,
        primaryContainer = Color(0xFFEBF1FE),
        onPrimaryContainer = Color(0xFF122D55),
        background = Color(0xFFF5F7FB),
        surface = Color.White,
        onSurface = Color(0xFF171B22),
        surfaceVariant = Color(0xFFF4F6F9),
        onSurfaceVariant = Color(0xFF5C6472),
        outline = Color(0xFF747D8B),
        outlineVariant = Color(0xFFD5DAE3),
    )
}

@Composable
fun QingzhouApp(invitation: String?, clearInvitation: () -> Unit) {
    MaterialTheme(colorScheme = scheme(isSystemInDarkTheme()), shapes = AppShapes) {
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
    val directory = remember { AccountDirectory(ctx.applicationContext) { applyPlan(Prefs.officialPlan()) } }
    DirectoryEffects(directory)
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
            if (event == androidx.lifecycle.Lifecycle.Event.ON_RESUME) {
                engine.refreshLanDevices()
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
    var connectMethod by rememberSaveable {
        mutableStateOf(if (peer.isBlank() && server.isBlank()) ConnectionMethod.LanAddress else ConnectionMethod.forTarget(peer))
    }
    var formError by rememberSaveable { mutableStateOf<String?>(null) }
    val inSession by engine.inSession.collectAsStateWithLifecycle()
    val progress = ConnectionProgressState
    val activePeer by engine.peer.collectAsStateWithLifecycle()
    var showSettings by rememberSaveable { mutableStateOf(false) }
    var homePage by rememberSaveable { mutableStateOf(HomePage.Connect) }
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

    fun connect(): Boolean {
        val target = peer.trim()
        formError = connectionFormError(connectMethod, target, server.isNotBlank())
        if (formError != null || starting) return false
        engine.setCodecPref(Prefs(ctx, target).codecPref)
        progress.connect(target, pwd)
        return true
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
                        prefs.recentPeer = target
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
                    direct = ConnectionMethod.forTarget(peer) == ConnectionMethod.LanAddress,
                    onLeave = progress::leave, onRetry = { progress.connect(peer.trim(), pwd) })
            } else if (showSettings) {
                SettingsScreen(directory, prefs, nodePlan, activeServer.takeIf { online }.orEmpty(),
                    onClose = { clearInvitation(); showSettings = false }, onApply = ::applyPlan,
                    invitation = invitation, clearInvitation = clearInvitation)
            } else {
                HomeScreen(
                    page = homePage,
                    onPageChange = { homePage = it },
                    directory = directory,
                    deviceId = prefs.deviceId,
                    online = online,
                    lanDevices = lanDevices,
                    plan = nodePlan,
                    onApplyPlan = ::applyPlan,
                    server = activeServer.takeIf { online && it.isNotBlank() } ?: nodePlan.selected.firstOrNull().orEmpty(),
                    peer = peer,
                    onPeerChange = {
                        if (peer != it) formError = null
                        peer = it
                        prefs.lastPeer = it
                    },
                    pwd = pwd,
                    onPwdChange = {
                        pwd = it
                        prefs.lastPwd = it
                    },
                    connecting = if (starting) "正在初始化连接" else null,
                    method = connectMethod,
                    onMethodChange = {
                        connectMethod = it
                        formError = null
                    },
                    hasNode = server.isNotBlank(),
                    error = formError,
                    onConnect = ::connect,
                    onOpenSettings = { showSettings = true },
                )
            }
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
