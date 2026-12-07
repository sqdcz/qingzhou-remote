package com.qingzhou.remote.ui

import android.app.Activity
import android.content.Context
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
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Keyboard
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
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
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
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
internal fun SessionScreen(
    snack: SnackbarHostState,
    peer: String,
    path: String,
    onBack: () -> Unit,
    onKeyboard: () -> Unit,
    secondaryOn: Boolean,
    onToggleSecondary: (RemoteView?) -> Unit,
) {
    val ctx = LocalContext.current
    val engine = Engine.instance
    val scope = rememberCoroutineScope()
    val prefs = remember { Prefs(ctx) }

    var view by remember { mutableStateOf<RemoteView?>(null) }
    val metrics by engine.stats.collectAsStateWithLifecycle()
    val stats = "%.0f fps · %d kbps · %d ms".format(metrics.first, metrics.second, metrics.third)
    var showSheet by rememberSaveable { mutableStateOf(false) }
    var tab by rememberSaveable { mutableStateOf(0) }
    var showMetrics by rememberSaveable { mutableStateOf(false) }
    var showPad by rememberSaveable { mutableStateOf(false) }
    var controls by rememberSaveable { mutableStateOf(true) }
    var confirmExit by rememberSaveable { mutableStateOf(false) }
    var fitFill by remember { mutableStateOf(false) }
    var tx by remember { mutableStateOf<Tx?>(null) }

    var quality by remember { mutableStateOf(prefs.quality) }
    var fps by remember { mutableStateOf(prefs.fps) }
    var touchpad by remember { mutableStateOf(prefs.touchpad) }
    var codecPref by remember { mutableStateOf(prefs.codecPref) }

    // 首次进入就把偏好推给被控端，别等用户去调
    LaunchedEffect(Unit) {
        delay(600)
        engine.videoPref(quality, fps)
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
    BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
        val dockOnSide = maxWidth > maxHeight
        val cutout = WindowInsets.displayCutout.asPaddingValues()
        val dockWidth = 76.dp + cutout.calculateEndPadding(LocalLayoutDirection.current)
        val dockHeight = 68.dp + cutout.calculateBottomPadding()
        AndroidView(
            factory = { c ->
                RemoteView(c).also {
                    view = it
                    it.setTouchpad(touchpad)
                    it.startLoop()
                }
            },
            modifier = Modifier.fillMaxSize().padding(
                end = if (controls && dockOnSide) dockWidth else 0.dp,
                bottom = if (controls && !dockOnSide) dockHeight else 0.dp,
            ),
            update = { it.setTouchpad(touchpad) },
        )

        val chrome = Modifier.windowInsetsPadding(WindowInsets.displayCutout)
        if (controls) {
            val items = listOf(
                Triple("键盘", Icons.Default.Keyboard, onKeyboard),
                Triple("鼠标", Icons.Default.Mouse, { showPad = !showPad }),
                Triple("工具", Icons.Default.MoreHoriz, { showSheet = true }),
                Triple("收起", Icons.Default.UnfoldLess, { controls = false; showPad = false }),
            )
            if (dockOnSide) {
                Column(Modifier.align(Alignment.CenterEnd).fillMaxHeight().background(DockColor)
                    .width(dockWidth).padding(end = dockWidth - 76.dp, top = cutout.calculateTopPadding(), bottom = cutout.calculateBottomPadding()).verticalScroll(rememberScrollState()),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center) {
                    items.forEach { (label, icon, click) -> DockItem(label, icon, label == "鼠标" && showPad, click) }
                }
            } else {
                Row(Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(DockColor)
                    .height(dockHeight).padding(bottom = cutout.calculateBottomPadding()), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceEvenly) {
                    items.forEach { (label, icon, click) -> DockItem(label, icon, label == "鼠标" && showPad, click) }
                }
            }
        } else {
            IconButton(onClick = { controls = true }, modifier = Modifier.align(Alignment.TopEnd)
                .then(chrome).padding(6.dp).background(DockColor, RoundedCornerShape(16.dp))) {
                Icon(Icons.Default.Menu, contentDescription = "展开会话工具", tint = Color.White)
            }
        }
        if (showPad && controls) {
            Row(Modifier.align(Alignment.BottomCenter).then(chrome)
                .padding(end = if (dockOnSide) 76.dp else 0.dp, bottom = if (dockOnSide) 8.dp else 74.dp)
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
            Column(Modifier.align(Alignment.TopStart).then(chrome).padding(start = 8.dp, top = 8.dp, end = 80.dp)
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

    if (showSheet) Dialog(onDismissRequest = { showSheet = false }) {
        Column(Modifier.widthIn(max = 460.dp).fillMaxWidth().background(DockColor, RoundedCornerShape(20.dp)).padding(16.dp)) {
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
                            val (rw, rh) = view?.remoteSize() ?: (0 to 0)
                            InfoLine("画面", if (rw > 0) "$rw × $rh" else "—")
                            InfoLine("传输", stats)
                            // 已发送的触控事件数：手机上不动时，看这个就知道是没发出去还是发了没生效
                            InfoLine("触控", "${RemoteView.sentEvents.get()} 次")
                        }

                        SheetRow(if (showMetrics) "隐藏画面上的实时指标" else "在画面上显示实时指标") { showMetrics = !showMetrics }
                        Spacer(Modifier.height(14.dp))
                        SheetLabel("画质")
                        SegRow(
                            options = listOf("流畅", "均衡", "清晰"),
                            selected = quality,
                        ) {
                            quality = it
                            prefs.quality = it
                            engine.videoPref(quality, fps)
                        }

                        Text(
                            listOf("宽度最高 1280 像素", "宽度最高 1920 像素", "原屏分辨率")[quality.coerceIn(0, 2)] +
                                " · 实际码率见上方传输数据",
                            color = Color(0xFF8A8F98), fontSize = 10.sp,
                            modifier = Modifier.padding(start = 2.dp, top = 4.dp),
                        )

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
                            engine.videoPref(quality, fps)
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
                            if (touchpad) "滑动=移动光标，轻点=左键，长按=右键"
                            else "点到哪，光标就跳到哪（整屏适应时不容易点准）",
                            color = Color(0xFF8A8F98), fontSize = 10.sp,
                            modifier = Modifier.padding(start = 2.dp, top = 4.dp),
                        )

                    } else {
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

    DisposableEffect(Unit) {
        onDispose { view?.stopLoop() }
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

private val BrandColor = Color(0xFF4C8DFF)

private val DockColor = Color(0xFF192532)

@Composable
private fun DockItem(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector, selected: Boolean, onClick: () -> Unit) {
    Column(Modifier.width(62.dp).heightIn(min = 52.dp)
        .background(if (selected) Color(0xFF344962) else Color.Transparent, RoundedCornerShape(12.dp))
        .clickable(onClick = onClick), horizontalAlignment = Alignment.CenterHorizontally,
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
