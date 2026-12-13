package com.qingzhou.remote.ui

import android.app.Activity
import android.content.Context
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.absolutePadding
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.KeyboardAlt
import androidx.compose.material.icons.filled.KeyboardHide
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Mouse
import androidx.compose.material.icons.filled.UnfoldLess
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.OutlinedTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.Dialog
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.Event
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal fun SessionScreen(
    snack: SnackbarHostState,
    peer: String,
    deviceKey: String,
    path: String,
    onBack: () -> Unit,
    secondaryOn: Boolean,
    onToggleSecondary: (RemoteView?) -> Unit,
) {
    val ctx = LocalContext.current
    val engine = Engine.instance
    val scope = rememberCoroutineScope()
    val prefs = remember(deviceKey) { Prefs(ctx, deviceKey) }
    var mode by remember(deviceKey) { mutableStateOf(prefs.videoMode) }
    var encodingQuality by remember(mode) { mutableStateOf(prefs.encodingQuality) }

    var view by remember { mutableStateOf<RemoteView?>(null) }
    val metrics by engine.stats.collectAsStateWithLifecycle()
    val receivedRate = metrics?.kbps?.let { "${mbps(it)} Mbps" } ?: "未收到"
    val receivedFps = metrics?.fps?.let { "%.1f fps".format(it) } ?: "未收到"
    val latency = metrics?.rtt?.let { "$it ms" } ?: "未收到"
    val stats = "接收 $receivedRate · 帧率 $receivedFps · 延迟 $latency"
    var showSheet by rememberSaveable { mutableStateOf(false) }
    var tab by rememberSaveable { mutableStateOf(0) }
    var showMetrics by rememberSaveable { mutableStateOf(false) }
    var showPad by rememberSaveable { mutableStateOf(false) }
    var controls by rememberSaveable { mutableStateOf(true) }
    var confirmExit by rememberSaveable { mutableStateOf(false) }
    var computerKeyboard by rememberSaveable { mutableStateOf(false) }

    var maxEdge by remember(mode) { mutableStateOf(prefs.maxEdge) }
    var bitrate by remember(mode) { mutableStateOf(prefs.bitrate) }
    var fitFill by remember { mutableStateOf(false) }
    var tx by remember { mutableStateOf<Tx?>(null) }


    var fps by remember(mode) { mutableStateOf(prefs.fps) }
    var touchpad by remember { mutableStateOf(prefs.touchpad) }
    var codecPref by remember(mode) { mutableStateOf(prefs.codecPref) }

    LaunchedEffect(mode, encodingQuality, fps, maxEdge, bitrate) {
        engine.videoPref(encodingQuality, fps)
        engine.videoCustom(maxEdge, bitrate, fps)
        engine.videoMode(mode)
    }

    LaunchedEffect(Unit) {
        engine.events.collect { e ->
            when (e) {
                is Event.FileBegin -> tx = Tx(e.id, e.name, 0f, e.dir)
                is Event.FileProgress -> {
                    val cur = tx
                    if (cur != null && cur.id == e.id) {
                        val p = if (e.total > 0) e.done.toFloat() / e.total else 0f
                        tx = cur.copy(progress = p.coerceIn(0f, 1f))
                    }
                }
                is Event.FileDone -> if (tx?.id == e.id) tx = null
                is Event.FileFailed -> if (tx?.id == e.id) tx = null
                else -> {}
            }
        }
    }

    ImmersiveSession()
    // 工具对话框关闭后恢复主窗口的沉浸模式。
    LaunchedEffect(showSheet) {
        if (!showSheet) {
            val act = ctx as? Activity ?: return@LaunchedEffect
            val ctl = WindowCompat.getInsetsController(act.window, act.window.decorView)
            ctl.hide(WindowInsetsCompat.Type.systemBars())
            ctl.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
    }

    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val dst = withContext(Dispatchers.IO) {
                runCatching {
                    val name = queryName(ctx, uri)?.substringAfterLast('/')
                        ?.takeUnless { it.isBlank() || it == "." || it == ".." } ?: "file"
                    val file = File(ctx.cacheDir, "send").apply { mkdirs() }.resolve(name)
                    ctx.contentResolver.openInputStream(uri)?.use { input ->
                        file.outputStream().use { input.copyTo(it) }
                        file
                    }
                }.getOrNull()
            }
            if (dst == null) {
                snack.showSnackbar("读取文件失败")
                return@launch
            }
            val id = withContext(Dispatchers.IO) { engine.sendFile(dst.absolutePath) }
            if (id == 0L) snack.showSnackbar("发送失败，检查是否已连接")
        }
    }

    BackHandler { if (showPad) showPad = false else confirmExit = true }
    val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
    val imeVisible = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    fun openSpecialKeys() {
        view?.hideKeyboard()
        showPad = false
        computerKeyboard = true
    }
    Box(Modifier.fillMaxSize().background(Color.Black).imePadding()) {
        val cutout = WindowInsets.displayCutout.asPaddingValues()
        val dockWidth = DockRailWidth + cutout.calculateRightPadding(LayoutDirection.Ltr)
        val dockHeight = DockBarHeight + cutout.calculateBottomPadding()
        val reservedRight = if (controls && landscape && !imeVisible) dockWidth else 0.dp
        val reservedBottom = when {
            imeVisible -> ImeBarHeight
            controls && !landscape -> dockHeight
            else -> 0.dp
        }
        AndroidView(
            factory = { c ->
                RemoteView(c).also {
                    view = it
                    it.setTouchpad(touchpad)
                }
            },
            modifier = Modifier.fillMaxSize().absolutePadding(right = reservedRight, bottom = reservedBottom),
            onReset = null,
            onRelease = { released ->
                released.stopLoop()
                if (view === released) view = null
            },
            update = { it.setTouchpad(touchpad) },
        )

        val chrome = Modifier.windowInsetsPadding(WindowInsets.displayCutout)
        if (imeVisible) {
            Row(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(ImeBarHeight)
                .background(DockColor).absolutePadding(left = cutout.calculateLeftPadding(LayoutDirection.Ltr),
                    right = cutout.calculateRightPadding(LayoutDirection.Ltr)),
                verticalAlignment = Alignment.CenterVertically) {
                val keyboard = view?.ime?.keyboard
                Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                    verticalAlignment = Alignment.CenterVertically) {
                    ImeKey("Esc", "退出键", keyboard, 27)
                    ImeKey("Tab", "制表键", keyboard, 9)
                    ImeKey("回车", "回车键", keyboard, 13)
                    ImeKey("←", "左方向键", keyboard, 37)
                    ImeKey("→", "右方向键", keyboard, 39)
                }
                IconButton(onClick = ::openSpecialKeys, enabled = keyboard != null) {
                    Icon(Icons.Default.KeyboardAlt, "更多特殊键", tint = Color.White)
                }
                IconButton(onClick = { view?.hideKeyboard() }) {
                    Icon(Icons.Default.KeyboardHide, "收起输入法", tint = Color.White)
                }
            }
        } else if (controls) {
            val items = listOf(
                Triple("输入文字", Icons.Default.Keyboard, { showPad = false; view?.showKeyboard(); Unit }),
                Triple("特殊键", Icons.Default.KeyboardAlt, ::openSpecialKeys),
                Triple("鼠标", Icons.Default.Mouse, { showPad = !showPad }),
                Triple("工具", Icons.Default.MoreHoriz, { showSheet = true }),
                Triple("收起", Icons.Default.UnfoldLess, { controls = false; showPad = false }),
            )
            val buttons: @Composable () -> Unit = {
                items.forEach { (label, icon, click) -> DockItem(label, icon, label == "鼠标" && showPad, click) }
            }
            if (landscape) {
                Column(Modifier.align(AbsoluteAlignment.CenterRight).fillMaxHeight().width(dockWidth)
                    .background(DockColor).absolutePadding(right = cutout.calculateRightPadding(LayoutDirection.Ltr),
                        top = cutout.calculateTopPadding(), bottom = cutout.calculateBottomPadding())
                    .verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center) { buttons() }
            } else {
                Row(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(dockHeight)
                    .background(DockColor).absolutePadding(left = cutout.calculateLeftPadding(LayoutDirection.Ltr),
                        right = cutout.calculateRightPadding(LayoutDirection.Ltr), bottom = cutout.calculateBottomPadding())
                    .horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.SpaceEvenly,
                    verticalAlignment = Alignment.CenterVertically) { buttons() }
            }
        } else {
            Row(Modifier.align(if (landscape) AbsoluteAlignment.CenterRight else Alignment.BottomCenter)
                .then(chrome).padding(6.dp).background(DockColor, RoundedCornerShape(16.dp))) {
                IconButton(onClick = { view?.showKeyboard() }, enabled = view != null) {
                    Icon(Icons.Default.Keyboard, contentDescription = "输入文字", tint = Color.White)
                }
                IconButton(onClick = { controls = true }) {
                    Icon(Icons.Default.Menu, contentDescription = "展开会话工具", tint = Color.White)
                }
            }
        }
        if (showPad && controls && !imeVisible) {
            Row(Modifier.align(Alignment.BottomCenter).then(chrome)
                .absolutePadding(right = if (landscape) DockRailWidth else 0.dp,
                    bottom = 8.dp + if (landscape) 0.dp else DockBarHeight)
                .background(DockColor, RoundedCornerShape(14.dp)).horizontalScroll(rememberScrollState())
                .padding(4.dp), horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                PadBtn("左键") { view?.clickButton(0) }
                PadBtn("右键") { view?.clickButton(1) }
                PadBtn("中键") { view?.clickButton(2) }
                PadBtn("上滚") { view?.scroll(1) }
                PadBtn("下滚") { view?.scroll(-1) }
            }
        }
        if (showMetrics || tx != null) {
            Column(Modifier.align(Alignment.TopStart).then(chrome)
                .absolutePadding(left = 8.dp, top = 8.dp, right = 8.dp + if (landscape && controls) DockRailWidth else 0.dp)
                .background(DockColor, RoundedCornerShape(12.dp)).padding(10.dp)) {
                if (showMetrics) Text(stats, color = Color.White, fontSize = 12.sp)
                tx?.let { transfer ->
                    val direction = if (transfer.dir == "up") "发送" else "接收"
                    Text("$direction · ${transfer.name}  ${(transfer.progress * 100).toInt()}%", color = Color.White, fontSize = 12.sp,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }

    if (confirmExit) AlertDialog(onDismissRequest = { confirmExit = false }, title = { Text("断开远程会话？") },
        text = { Text(peer) }, confirmButton = { TextButton(onClick = { confirmExit = false; onBack() }) { Text("断开连接") } },
        dismissButton = { TextButton(onClick = { confirmExit = false }) { Text("继续会话") } })

    if (computerKeyboard) {
        SessionPanel(landscape, onDismiss = { computerKeyboard = false }) {
            ComputerKeyboard(view?.ime?.keyboard) { computerKeyboard = false }
        }
    }

    if (showSheet) SessionPanel(landscape, onDismiss = { showSheet = false }) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(peer.ifBlank { "远程设备" }, color = Color.White, fontSize = 18.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(path.ifBlank { "活动会话" }, color = Color(0xFFAEBDCF), fontSize = 12.sp)
            }
            IconButton(onClick = { showSheet = false }) { Icon(Icons.Default.Close, "关闭工具", tint = Color.White) }
        }
        SegRow(listOf("画面", "输入", "会话"), tab) { tab = it }
        androidx.compose.runtime.key(tab) {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(top = 12.dp)) {
                if (tab == 0) {
                    // 实时状态：分辨率/码率/帧率/延迟，让人知道当前到底什么规格
                    Column(
                        Modifier.fillMaxWidth().background(Color(0xFF1E2128), RoundedCornerShape(10.dp))
                            .padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(3.dp),
                    ) {
                        val sample = metrics
                        InfoLine("实际接收分辨率", if (sample != null && sample.w > 0 && sample.h > 0) "${sample.w} × ${sample.h}" else "未收到")
                        InfoLine("实际接收码率", receivedRate)
                        InfoLine("帧率 / 延迟", "$receivedFps / $latency")
                        // 已发送的触控事件数：手机上不动时，看这个就知道是没发出去还是发了没生效
                        InfoLine("触控", "${RemoteView.sentEvents.get()} 次")
                    }

                    SheetRow(if (showMetrics) "隐藏画面上的实时指标" else "在画面上显示实时指标") { showMetrics = !showMetrics }
                    Spacer(Modifier.height(14.dp))
                    SheetLabel("此设备的画面模式")
                    SegRow(listOf("低延迟", "均衡", "高画质"), mode) {
                        prefs.videoMode = it
                        mode = it
                        engine.setCodecPref(prefs.codecPref)
                    }
                    SheetLabel("编码质量")
                    SegRow(listOf("低", "中", "高"), encodingQuality) {
                        prefs.encodingQuality = it
                        encodingQuality = it
                    }
                    VideoOptions("分辨率（最长边）", listOf(1280, 1920, 2560, 3840, 7680), maxEdge,
                        listOf("720p", "1080p", "1440p", "4K", "8K"), false) {
                        maxEdge = it
                        prefs.maxEdge = it
                    }
                    VideoOptions("目标码率", listOf(1000, 2000, 4000, 8000, 12000, 20000, 50000), bitrate,
                        listOf("1", "2", "4", "8", "12", "20", "50"), true) {
                        bitrate = it
                        prefs.bitrate = it
                    }

                    Spacer(Modifier.height(12.dp))
                    SheetLabel("编码（下次连接生效）")
                    SegRow(
                        options = listOf("自动", "H.264 实验", "JPEG"),
                        selected = codecPref.coerceIn(0, 2),
                    ) {
                        codecPref = it
                        prefs.codecPref = it
                        engine.setCodecPref(it)
                    }
                    Text(
                        "H.264 省流量但部分机型不出画面，出问题请切回自动",
                        color = Color(0xFF8A8F98), fontSize = 10.sp,
                        modifier = Modifier.padding(start = 2.dp, top = 4.dp),
                    )

                    Spacer(Modifier.height(12.dp))
                    SheetLabel("帧率")
                    SegRow(
                        options = listOf("30", "60"),
                        selected = if (fps >= 60) 1 else 0,
                    ) {
                        fps = if (it == 0) 30 else 60
                        prefs.fps = fps
                    }

                    if (fps >= 60) {
                        Text(
                            "连续滚动时若实测帧率持续低于 30 fps，可先切到 30 帧并降低画质。",
                            color = Color(0xFF8A8F98), fontSize = 10.sp,
                            modifier = Modifier.padding(start = 2.dp, top = 4.dp),
                        )
                    }

                    Spacer(Modifier.height(12.dp))
                    SheetLabel("显示比例")
                    SegRow(
                        options = listOf("适应", "铺满"),
                        selected = if (fitFill) 1 else 0,
                    ) {
                        val want = if (it == 0) RemoteView.FitMode.FIT else RemoteView.FitMode.FILL
                        view?.let { current ->
                            if (current.fitMode != want) current.cycleFitMode()
                            fitFill = current.fitMode == RemoteView.FitMode.FILL
                        }
                    }

                    SheetRow("复位缩放") { view?.resetView() }
                } else if (tab == 1) {
                    SheetLabel("操作方式")
                    SegRow(
                        options = listOf("触控板", "直接点"),
                        selected = if (touchpad) 0 else 1,
                    ) {
                        touchpad = it == 0
                        prefs.touchpad = touchpad
                        view?.setTouchpad(touchpad)
                    }
                    Text(
                        if (touchpad) "滑动移动光标，按住后滑动拖拽，轻点左键，长按右键"
                        else "轻点左键，单指滑动拖拽，长按右键",
                        color = Color(0xFF8A8F98), fontSize = 10.sp,
                        modifier = Modifier.padding(start = 2.dp, top = 4.dp),
                    )

                } else {
                    val grants by engine.permissions.collectAsStateWithLifecycle()
                    SheetLabel("被控端授权")
                    for ((key, label) in mapOf("input" to "键鼠输入", "clipboard" to "剪贴板", "files" to "文件传输",
                        "terminal" to "终端", "sunshine_stream" to "桌面串流", "port_forward" to "端口转发")) {
                        InfoLine(label, when (grants?.get(key)) { true -> "允许"; false -> "未授权"; null -> "主机未通告" })
                    }
                    RouteDiagnostics(deviceKey)
                    SheetRow("重新请求画面") {
                        engine.control(0)
                        showSheet = false
                    }
                    SheetRow(if (secondaryOn) "退出副屏" else "开启副屏") {
                        onToggleSecondary(view)
                        showSheet = false
                    }
                    SheetRow("发送文件") {
                        showSheet = false
                        picker.launch(arrayOf("*/*"))
                    }
                    SheetRow("断开连接", danger = true) {
                        showSheet = false
                        confirmExit = true
                    }
                }
            }
        }
    }

}

/** 进入沉浸式：收起状态栏/导航栏，画面延伸到刘海区域 */
@Composable
private fun ImmersiveSession() {
    val view = LocalView.current
    val ctx = LocalContext.current
    DisposableEffect(Unit) {
        val activity = ctx as? Activity
        val window = activity?.window
        if (window != null) {
            val controller = WindowCompat.getInsetsController(window, view)
            controller.hide(WindowInsetsCompat.Type.systemBars())
            // 上滑临时唤出系统栏，随后自动收起——这是看视频/远程桌面的标准手势
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                // 让画面也画到刘海区域，否则刘海两边永远是黑边
                window.attributes = window.attributes.apply {
                    layoutInDisplayCutoutMode =
                        WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                }
            }
        }
        onDispose {
            if (window != null) {
                val controller = WindowCompat.getInsetsController(window, view)
                controller.show(WindowInsetsCompat.Type.systemBars())
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    window.attributes = window.attributes.apply {
                        layoutInDisplayCutoutMode =
                            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT
                    }
                }
            }
        }
    }
}

@Composable
private fun SessionPanel(landscape: Boolean, onDismiss: () -> Unit, content: @Composable () -> Unit) {
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        BoxWithConstraints(Modifier.fillMaxSize()) {
            Spacer(Modifier.fillMaxSize().clickable(onClick = onDismiss))
            val panel = if (landscape) Modifier.align(AbsoluteAlignment.CenterRight).fillMaxWidth(0.5f).fillMaxHeight()
                else Modifier.align(Alignment.BottomCenter).fillMaxWidth().heightIn(max = maxHeight * 0.78f)
            Column(panel.background(DockColor).windowInsetsPadding(WindowInsets.safeDrawing)
                .padding(horizontal = 10.dp, vertical = 8.dp)) {
                content()
            }
        }
    }
}

@Composable
private fun ComputerKeyboard(keyboard: RemoteKeyboard?, close: () -> Unit) {
    var modifiers by remember(keyboard) { mutableStateOf(emptySet<Int>()) }
    DisposableEffect(keyboard) {
        onDispose { keyboard?.modifiers = emptySet() }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("特殊键", Modifier.weight(1f), color = Color.White, fontSize = 18.sp)
        IconButton(onClick = close) { Icon(Icons.Default.Close, "关闭特殊键", tint = Color.White) }
    }
    val groups = remember {
        listOf(
            "修饰键" to listOf("Ctrl" to 17, "Alt" to 18, "Shift" to 16, "Win" to 91),
            "编辑与导航" to listOf("Esc" to 27, "Tab" to 9, "Enter" to 13, "退格" to 8, "Del" to 46,
                "空格" to 32, "←" to 37, "↑" to 38, "↓" to 40, "→" to 39,
                "Home" to 36, "End" to 35, "PgUp" to 33, "PgDn" to 34, "Ins" to 45),
            "功能键" to (1..12).map { "F$it" to 111 + it },
            "字母与数字" to "1234567890QWERTYUIOPASDFGHJKLZXCVBNM".map { it.toString() to it.code },
        )
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val columns = (maxWidth / 48.dp).toInt().coerceIn(2, 12)
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            SheetLabel("常用快捷键")
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                PlaybackShortcut.entries.forEach { shortcut ->
                    TextButton(enabled = keyboard != null, onClick = { keyboard?.let(shortcut::send) }) {
                        Text(shortcut.label, color = Color.White)
                    }
                }
            }
            groups.forEachIndexed { index, (title, keys) ->
                SheetLabel(title)
                for (row in keys.chunked(columns)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                        row.forEach { (label, code) ->
                            val selected = code in modifiers
                            val action = if (index == 0) {
                                Modifier.toggleable(value = selected, enabled = keyboard != null, role = Role.Checkbox) { checked ->
                                    modifiers = if (checked) modifiers + code else modifiers - code
                                    keyboard?.modifiers = modifiers
                                }
                            } else {
                                Modifier.clickable(enabled = keyboard != null, role = Role.Button) { keyboard?.tap(code) }
                            }
                            val description = when (label) {
                                "←" -> "左方向键"
                                "↑" -> "上方向键"
                                "↓" -> "下方向键"
                                "→" -> "右方向键"
                                else -> label
                            }
                            Box(Modifier.weight(1f).heightIn(min = 48.dp)
                                .background(if (selected) BrandColor else Color(0xFF344962), RoundedCornerShape(8.dp))
                                .then(action).then(if (description != label) Modifier.semantics { contentDescription = description } else Modifier),
                                contentAlignment = Alignment.Center) {
                                Text(label, color = Color.White, fontSize = 12.sp, maxLines = 1)
                            }
                        }
                        repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            }
        }
    }
}

private val BrandColor = Color(0xFF4C8DFF)

@Composable
private fun ImeKey(label: String, description: String, keyboard: RemoteKeyboard?, code: Int) {
    Box(Modifier.size(ImeBarHeight)
        .clickable(enabled = keyboard != null, role = Role.Button) { keyboard?.tap(code) }
        .semantics { contentDescription = description }, contentAlignment = Alignment.Center) {
        Text(label, color = Color.White, maxLines = 1)
    }
}

private val ImeBarHeight = 48.dp
private val DockRailWidth = 76.dp
private val DockBarHeight = 60.dp
private val DockColor = Color(0xFF192532)

@Composable
private fun DockItem(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector, selected: Boolean, onClick: () -> Unit) {
    Column(Modifier.width(62.dp).heightIn(min = 52.dp)
        .background(if (selected) Color(0xFF344962) else Color.Transparent, RoundedCornerShape(12.dp))
        .clickable(role = Role.Button, onClick = onClick), horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center) {
        Icon(icon, contentDescription = null, tint = Color.White, modifier = Modifier.size(21.dp))
        Text(label, color = Color.White, fontSize = 11.sp)
    }
}

@Composable
private fun PadBtn(label: String, onClick: () -> Unit) {
    Box(
        Modifier
            .background(Color(0x33FFFFFF), RoundedCornerShape(8.dp))
            .clickable(onClick = onClick)
            .heightIn(min = 48.dp).padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(label, color = Color.White, fontSize = 11.sp)
    }
}

@Composable
private fun VideoOptions(label: String, values: List<Int>, selected: Int, labels: List<String>, rate: Boolean, choose: (Int) -> Unit) {
    var open by remember { mutableStateOf(false) }
    var editing by rememberSaveable { mutableStateOf(false) }
    val unit = if (rate) "Mbps" else "px"
    val value = if (rate) mbps(selected) else selected.toString()
    val preset = labels.getOrNull(values.indexOf(selected)) ?: "自定义"
    Box {
        SheetRow("$label · $preset" + (if (rate && preset != "自定义") " Mbps" else "（$value $unit）") + " ▾") { open = true }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            values.forEachIndexed { index, number ->
                val option = if (rate) "${labels[index]} Mbps" else "${labels[index]}（$number px）"
                DropdownMenuItem(text = { Text(if (selected == number) "✓ $option" else option) },
                    onClick = { choose(number); open = false })
            }
            DropdownMenuItem(text = { Text("自定义…") }, onClick = { open = false; editing = true })
        }
    }
    if (editing) {
        var draft by rememberSaveable { mutableStateOf(value) }
        val number = parseVideoValue(draft, rate)
        AlertDialog(onDismissRequest = { editing = false }, title = { Text("自定义$label") },
            text = { OutlinedTextField(value = draft, onValueChange = { draft = it }, singleLine = true,
                label = { Text(if (rate) "0.5–100 Mbps" else "640–7680 px") },
                keyboardOptions = KeyboardOptions(keyboardType = if (rate) KeyboardType.Decimal else KeyboardType.Number)) },
            confirmButton = { TextButton(enabled = number != null, onClick = { number?.let(choose); editing = false }) { Text("应用") } },
            dismissButton = { TextButton(onClick = { editing = false }) { Text("取消") } })
    }
}


@Composable
private fun SheetLabel(t: String) {
    Text(t, color = Color(0xFFB7BCC5), fontSize = 12.sp, modifier = Modifier.padding(bottom = 6.dp))
}

/** 分段选择器：选中项高亮，未选中灰底 */
@Composable
private fun SegRow(
    options: List<String>,
    selected: Int,
    onPick: (Int) -> Unit,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(Color(0xFF1E2128), RoundedCornerShape(10.dp))
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        options.forEachIndexed { i, label ->
            val on = i == selected
            Box(
                Modifier
                    .weight(1f)
                    .background(if (on) BrandColor else Color.Transparent, RoundedCornerShape(8.dp))
                    .selectable(selected = on, role = Role.RadioButton, onClick = { onPick(i) })
                    .heightIn(min = 48.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label,
                    color = if (on) Color.White else Color(0xFFC6CBD4),
                    fontSize = 11.sp,
                    fontWeight = if (on) FontWeight.Medium else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
private fun SheetRow(label: String, danger: Boolean = false, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = if (danger) Color(0xFFFF6B6B) else Color.White, fontSize = 14.sp)
    }
}

private data class Tx(
    val id: Long,
    val name: String,
    val progress: Float,
    val dir: String,
)

private fun queryName(ctx: Context, uri: Uri): String? {
    if (uri.scheme == "file") return uri.lastPathSegment
    return runCatching {
        ctx.contentResolver.query(uri, null, null, null, null)?.use { c ->
            val i = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
            if (i >= 0 && c.moveToFirst()) c.getString(i) else null
        }
    }.getOrNull()
}

/** 抽屉里的一行「标签 + 值」 */
@Composable
private fun InfoLine(label: String, value: String) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(label, color = Color(0xFF8A8F98), fontSize = 10.sp)
        Spacer(Modifier.width(8.dp))
        Text(
            value, color = Color(0xFFE6E8EC), fontSize = 10.sp,
            maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
            textAlign = androidx.compose.ui.text.style.TextAlign.End,
        )
    }
}
