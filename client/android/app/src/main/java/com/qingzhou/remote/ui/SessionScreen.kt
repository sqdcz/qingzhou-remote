package com.qingzhou.remote.ui

import android.app.Activity
import android.content.Context
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.view.WindowManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Mouse
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.qingzhou.remote.Prefs
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.Event
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/**
 * 远程会话页。
 *
 * ## 为什么整页自己处理窗口
 *
 * 上一版把 `systemBarsPadding()` 套在整个 App 最外层，结果会话页被状态栏顶上去了
 * 一截，刘海那块也一直是黑的——远程桌面最忌讳"画面被系统栏切掉一条"。
 * 现在会话页进入时把状态栏和导航栏都收起来（上滑临时唤出），并把布局延伸到
 * 刘海区域（`shortEdges`），画面真正铺满整块屏。
 *
 * ## 布局参考了成熟产品
 *
 * 顶部只留一条会自动淡出的指标浮层（时间/链路/帧率/码率/延迟），
 * 底部一条工具栏放最常用的动作。工具再多就收进「操作」抽屉，
 * 不往画面上堆按钮。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SessionScreen(
    snack: SnackbarHostState,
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
    var stats by remember { mutableStateOf("--") }
    var chain by remember { mutableStateOf("") }
    var showSheet by remember { mutableStateOf(false) }
    var showPad by remember { mutableStateOf(false) }
    var showStats by remember { mutableStateOf(true) }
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
        while (true) {
            val s = engine.stats.value
            stats = "%.0f fps · %d kbps · %d ms".format(s.first, s.second, s.third)
            delay(1000)
        }
    }

    // 指标浮层几秒后自动淡出，点画面再叫出来
    LaunchedEffect(showStats) {
        if (showStats) {
            delay(4000)
            showStats = false
        }
    }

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
                    delay(2000)
                    tx = null
                }
                is Event.FileFailed -> tx = null
                is Event.Connected -> chain = e.path
                else -> {}
            }
        }
    }

    ImmersiveSession()
    // 底部抽屉是独立窗口，打开会让主窗口的系统栏冒出来；关掉后要重新收起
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

    // 横屏时工具栏放右侧竖排：手机横过来屏幕高度只有 ~360dp，
    // 底部再压一条工具栏会把画面挤掉一大截，横向反而有富余。
    BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
        val dockOnSide = maxWidth > maxHeight
        AndroidView(
            factory = { c ->
                RemoteView(c).also {
                    view = it
                    it.setTouchpad(touchpad)
                    it.startLoop()
                }
            },
            modifier = Modifier.fillMaxSize(),
            update = { v -> view = v; v.setTouchpad(touchpad); v.startLoop() },
        )

        // 注意：这里**不能**放全屏的点击层。上一版为了"点画面收起浮层"盖了一层
        // Box(clickable)，结果所有触摸都被它吃掉，RemoteView 一个事件都收不到——
        // 手机端完全没法控制电脑。收起浮层改为点胶囊自己。

        // ── 顶部指标浮层：避开刘海，不挡画面中心 ──────────────────────────
        if (showStats) {
            Row(
                Modifier
                    .align(Alignment.TopStart)
                    .windowInsetsPadding(WindowInsets.displayCutout)
                    .padding(8.dp)
                    .background(Color(0xB3000000), RoundedCornerShape(8.dp))
                    .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) {
                        showStats = false
                    }
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    if (chain.isBlank()) stats else "$chain · $stats",
                    color = Color.White,
                    fontSize = 10.sp,
                    fontWeight = FontWeight.Medium,
                )
            }
        } else {
            // 收起来后留一个小圆点，点它再展开展开，不占画面
            Box(
                Modifier
                    .align(Alignment.TopStart)
                    .windowInsetsPadding(WindowInsets.displayCutout)
                    .padding(10.dp)
                    .size(22.dp)
                    .background(Color(0x66000000), RoundedCornerShape(11.dp))
                    .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) {
                        showStats = true
                    },
                contentAlignment = Alignment.Center,
            ) {
                Box(Modifier.size(6.dp).background(Color(0xCCFFFFFF), RoundedCornerShape(3.dp)))
            }
        }

        // ── 左上返回：轻触即退出会话 ────────────────────────────────────
        IconCircle(
            icon = { tint ->
                Icon(
                    Icons.AutoMirrored.Filled.ArrowBack,
                    contentDescription = "返回",
                    tint = tint,
                    modifier = Modifier.size(20.dp),
                )
            },
            modifier = Modifier
                .align(Alignment.TopEnd)
                .windowInsetsPadding(WindowInsets.displayCutout)
                .padding(end = if (dockOnSide) 72.dp else 8.dp, top = 8.dp, bottom = 8.dp),
        ) { onBack() }

        // ── 传输进度 ──────────────────────────────────────────────────
        tx?.let { t ->
            Row(
                Modifier
                    .align(Alignment.TopCenter)
                    .windowInsetsPadding(WindowInsets.displayCutout)
                    .padding(top = 6.dp, start = 60.dp, end = 60.dp)
                    .background(Color(0xE6000000), RoundedCornerShape(6.dp))
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    (if (t.dir == "up") "发送 " else "接收 ") + t.name.take(18),
                    color = Color.White,
                    fontSize = 10.sp,
                    maxLines = 1,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Spacer(Modifier.width(8.dp))
                Text("${(t.progress * 100).toInt()}%", color = BrandColor, fontSize = 10.sp)
            }
        }

        // ── 虚拟鼠标板：手机上没有右键/滚轮，用显式按钮补 ─────────────────
        if (showPad) {
            Row(
                Modifier
                    .align(Alignment.BottomCenter)
                    .navigationBarsPadding()
                    .padding(bottom = if (dockOnSide) 10.dp else 78.dp)
                    .background(Color(0xDD1A1D24), RoundedCornerShape(12.dp))
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PadBtn("左键") { view?.clickButton(0) }
                PadBtn("右键") { view?.clickButton(1) }
                PadBtn("中键") { view?.clickButton(2) }
                Box(Modifier.width(1.dp).height(22.dp).background(Color(0x55FFFFFF)))
                PadBtn("上滚") { view?.scroll(1) }
                PadBtn("下滚") { view?.scroll(-1) }
            }
        }

        // ── 工具栏：竖屏在底部，横屏在右侧 ────────────────────────────
        val tools: List<Triple<String, androidx.compose.ui.graphics.vector.ImageVector, () -> Unit>> = listOf(
            Triple("键盘", Icons.Default.Keyboard, { onKeyboard() }),
            Triple("鼠标", Icons.Default.Mouse, { showPad = !showPad }),
            Triple("副屏", Icons.Default.Star, { onToggleSecondary(view) }),
            Triple("会话设置", Icons.Default.MoreHoriz, { showSheet = true }),
        )

        if (dockOnSide) {
            Column(
                Modifier
                    .align(Alignment.CenterEnd)
                    .windowInsetsPadding(WindowInsets.displayCutout)
                    .padding(end = 6.dp)
                    .background(Color(0x99101216), RoundedCornerShape(14.dp))
                    .padding(vertical = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                tools.forEach { (label, icon, act) -> SideDockItem(label, icon, act) }
            }
        } else {
            Row(
                Modifier
                    .align(Alignment.BottomCenter)
                    .navigationBarsPadding()
                    .padding(horizontal = 10.dp, vertical = 8.dp)
                    .fillMaxWidth()
                    .background(Color(0xE61B2329), RoundedCornerShape(16.dp))
                    .padding(top = 7.dp, bottom = 9.dp),
                horizontalArrangement = Arrangement.SpaceEvenly,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                tools.forEach { (label, icon, act) -> DockItem(label, icon, act) }
            }
        }
    }

    if (showSheet) {
        // 右侧抽屉，占屏幕约 1/3。之前是底部弹层 + 侧边一条大按钮，
        // 横屏时挡画面、竖屏时又占掉一截，现在统一成这一块可读可调的面板。
        BoxWithConstraints(Modifier.fillMaxSize()) {
            val panelW = if (maxWidth > maxHeight) (maxWidth * 0.50f).coerceIn(280.dp, 420.dp).coerceAtMost(maxWidth) else (maxWidth - 16.dp).coerceAtMost(420.dp)
            Box(
                Modifier
                    .fillMaxSize()
                    .background(Color(0x99000000))
                    .clickable(
                        indication = null,
                        interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource(),
                    ) { showSheet = false }
            )
            Column(
                Modifier
                    .align(Alignment.CenterEnd)
                    .fillMaxHeight()
                    .width(panelW)
                    .background(Color(0xFF15171C))
                    .navigationBarsPadding()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 14.dp, vertical = 14.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("操作", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                    Spacer(Modifier.weight(1f))
                    Text("关闭", fontSize = 12.sp, color = Color(0xFF8A8F98),
                        modifier = Modifier.clickable(
                            indication = null,
                            interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource(),
                        ) { showSheet = false })
                }

                Spacer(Modifier.height(12.dp))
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

                Spacer(Modifier.height(14.dp))
                SheetLabel("画质")
                SegRow(
                    options = listOf("流畅", "均衡", "清晰"),
                    selected = quality,
                    vip = emptyList(),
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
                    vip = emptyList(),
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
                    vip = emptyList(),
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
                    selected = if (view?.fitMode == RemoteView.FitMode.FILL) 1 else 0,
                    vip = emptyList(),
                ) {
                    val want = if (it == 0) RemoteView.FitMode.FIT else RemoteView.FitMode.FILL
                    view?.let { current -> if (current.fitMode != want) current.cycleFitMode() }
                }

                Spacer(Modifier.height(12.dp))
                SheetLabel("操作方式")
                SegRow(
                    options = listOf("触控板", "直接点"),
                    selected = if (touchpad) 0 else 1,
                    vip = emptyList(),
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

                Spacer(Modifier.height(6.dp))
                SheetRow("复位缩放", null) { view?.resetView() }
                SheetRow("重新请求画面", null) {
                    engine.control(0)
                    showSheet = false
                }
                SheetRow(if (secondaryOn) "退出副屏" else "开启副屏", null) {
                    onToggleSecondary(view)
                    showSheet = false
                }
                SheetRow("发送文件", null) {
                    showSheet = false
                    picker.launch(arrayOf("*/*"))
                }
                SheetRow("断开连接", null, danger = true) {
                    showSheet = false
                    onBack()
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

@Composable
private fun DockItem(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector, onClick: () -> Unit) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier
            .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) { onClick() }
            .padding(horizontal = 14.dp, vertical = 4.dp),
    ) {
        Icon(icon, contentDescription = label, tint = Color(0xFFE8EAED), modifier = Modifier.size(22.dp))
        Spacer(Modifier.height(3.dp))
        Text(label, color = Color(0xFFE8EAED), fontSize = 10.sp)
    }
}

/** 横屏侧边栏条目：图标在上、小字在下，宽度固定 */
@Composable
private fun SideDockItem(
    label: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .width(44.dp)
            .height(44.dp)
            .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) { onClick() },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = label, tint = Color(0xFFE8EAED), modifier = Modifier.size(20.dp))
    }
}

@Composable
private fun IconCircle(
    icon: @Composable (Color) -> Unit,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    Box(
        modifier
            .size(36.dp)
            .background(Color(0x99000000), RoundedCornerShape(18.dp))
            .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) { onClick() },
        contentAlignment = Alignment.Center,
    ) { icon(Color.White) }
}

@Composable
private fun PadBtn(label: String, onClick: () -> Unit) {
    Box(
        Modifier
            .background(Color(0x33FFFFFF), RoundedCornerShape(8.dp))
            .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) { onClick() }
            .padding(horizontal = 12.dp, vertical = 8.dp),
    ) {
        Text(label, color = Color.White, fontSize = 11.sp)
    }
}

@Composable
private fun SheetTitle(t: String) {
    Text(t, color = Color(0xFF8A8F98), fontSize = 12.sp, modifier = Modifier.padding(vertical = 8.dp))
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
    vip: List<Boolean>,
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
                    .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) { onPick(i) }
                    .padding(vertical = 9.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label + if (vip.getOrNull(i) == true) " VIP" else "",
                    color = if (on) Color.White else Color(0xFFC6CBD4),
                    fontSize = 11.sp,
                    fontWeight = if (on) FontWeight.Medium else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
private fun SheetRow(label: String, trailing: String?, danger: Boolean = false, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(indication = null, interactionSource = androidx.compose.foundation.interaction.MutableInteractionSource()) { onClick() }
            .padding(vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = if (danger) Color(0xFFFF6B6B) else Color.White, fontSize = 14.sp)
        Spacer(Modifier.weight(1f))
        if (trailing != null) Text(trailing, color = Color(0xFF8A8F98), fontSize = 12.sp)
    }
}

private data class Tx(
    val name: String,
    val progress: Float,
    val done: Long,
    val total: Long,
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
