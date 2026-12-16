package com.qingzhou.remote.ui

import android.app.AlertDialog
import android.content.Context
import android.graphics.Color
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Button
import android.widget.TextView
import android.widget.ToggleButton
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.limelight.Game
import com.limelight.nvstream.input.MouseButtonPacket
import com.qingzhou.remote.Prefs
import kotlin.math.roundToInt

internal fun registerPlaybackControls() {
    Game.setPlaybackControlsFactory(::GamePlaybackControls)
}

private class GamePlaybackControls(private val game: Game) : FrameLayout(game), Game.PlaybackInput {
    private val input = game.getSystemService(InputMethodManager::class.java)
    private val remote = RemoteKeyboard(game::sendPlaybackKey, game::sendPlaybackText)
    private val editor = PlaybackEditor(game, remote)
    private val host = game.intent.getStringExtra(Game.EXTRA_SELECTED_HOST).orEmpty()
    private val prefs = Prefs(game, host)
    private val speeds = game.getSharedPreferences("playback_mouse_speed", Context.MODE_PRIVATE)
    private var speed = speeds.getInt(host, StandardSpeedIndex).coerceIn(playbackSpeeds.indices)
    private var trackpad = prefs.touchpad
    private val handle = action("工具", "展开串流侧栏") { setExpanded(true) }
    private val rail = column()
    private val keyboard = column()
    private val keys = column()
    private val modifiers = mutableListOf<Pair<Int, ToggleButton>>()
    private var dialog: AlertDialog? = null
    private val traffic = caption("")
    private val trafficUpdate = object : Runnable {
        override fun run() {
            if (!isAttachedToWindow || !rail.isShown || windowVisibility != VISIBLE) return
            val label = playbackTrafficLabel()
            traffic.text = label
            traffic.visibility = if (label == null) GONE else VISIBLE
            postDelayed(this, 1000L)
        }
    }

    init {
        beginPlaybackTraffic()
        addView(editor, LayoutParams(1, 1, Gravity.START or Gravity.TOP))
        addView(handle, LayoutParams(dp(52), dp(48), Gravity.END or Gravity.CENTER_VERTICAL))
        addView(rail, LayoutParams(dp(192), LayoutParams.WRAP_CONTENT, Gravity.END or Gravity.CENTER_VERTICAL))
        addView(keyboard, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT, Gravity.BOTTOM))
        handle.background = background(DockColor)
        rail.background = background(DockColor)
        keyboard.background = background(DockColor)
        rail.isClickable = true
        keyboard.isClickable = true
        keyboard.visibility = GONE
        rail.addView(row(action("电脑键盘", "打开电脑全键盘", ::openKeyboard),
            action("收起", "收起串流侧栏") { closePlaybackPanel() }))
        val content = column()
        rail.addView(ScrollView(game).apply { addView(content) })
        traffic.visibility = GONE
        content.addView(traffic)
        content.addView(row(action("输入文字", "显示或隐藏手机中文输入法", ::togglePlaybackIme),
            action("快捷键", "常用快捷键", ::showShortcuts)))
        content.addView(row(key("Esc", 0x1B), key("Tab", 0x09), key("回车", 0x0D), key("退格", 0x08)))
        content.addView(row(key("←", 0x25), key("↑", 0x26), key("↓", 0x28), key("→", 0x27)))
        content.addView(modifierRow())
        content.addView(row(mouse("左键", MouseButtonPacket.BUTTON_LEFT), mouse("中键", MouseButtonPacket.BUTTON_MIDDLE),
            mouse("右键", MouseButtonPacket.BUTTON_RIGHT)))
        content.addView(row(action("上滚", "滚轮向上") { game.scrollPlaybackMouse(1) },
            action("下滚", "滚轮向下") { game.scrollPlaybackMouse(-1) }))
        configureMouse(content)
        content.addView(row(action("画质", "串流画质") { playbackQualityDialog(game, ::showDialog) },
            action("断开", "断开串流", ::confirmDisconnect)))

        keyboard.addView(row(*playbackModifiers.map { (name, code) -> modifier(name, code) }.toTypedArray(),
            action("收起", "收起电脑键盘") { closePlaybackPanel() }))
        // The empty scroll content cannot supply its own initial width or height.
        keyboard.addView(ScrollView(game).apply {
            isFillViewport = true
            addView(keys, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        }, LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))
        setExpanded(false)
        ViewCompat.setOnApplyWindowInsetsListener(this) { _, insets ->
            val safe = insets.getInsets(WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.systemBars())
            val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
            setPadding(safe.left, safe.top, safe.right, maxOf(safe.bottom, ime.bottom))
            insets
        }
    }

    private fun configureMouse(content: LinearLayout) {
        val mode = action("", "切换触控板或直触") {}
        val value = action("", "恢复标准鼠标速度") {}
        val slower = action("−", "降低鼠标速度") {}
        val faster = action("+", "提高鼠标速度") {}
        val hint = caption("")
        fun update() {
            mode.text = if (trackpad) "触控板  ›" else "直触  ›"
            hint.text = if (trackpad) "滑动移动 · 按住再滑拖拽\n轻点左键 · 长按右键"
                else "点按定位 · 滑动拖拽\n长按右键 · 速度仅影响鼠标"
            value.text = "${playbackSpeeds[speed]}×"
            slower.isEnabled = speed > 0
            faster.isEnabled = speed < playbackSpeeds.lastIndex
            slower.alpha = if (slower.isEnabled) 1f else 0.35f
            faster.alpha = if (faster.isEnabled) 1f else 0.35f
            game.configurePlaybackMouse(trackpad, playbackSpeeds[speed])
        }
        mode.setOnClickListener {
            trackpad = !trackpad
            prefs.touchpad = trackpad
            update()
        }
        fun changeSpeed(index: Int) {
            speed = index.coerceIn(playbackSpeeds.indices)
            speeds.edit().putInt(host, speed).apply()
            update()
        }
        slower.setOnClickListener { changeSpeed(speed - 1) }
        faster.setOnClickListener { changeSpeed(speed + 1) }
        value.setOnClickListener { changeSpeed(StandardSpeedIndex) }
        content.addView(row(caption("操作方式"), mode))
        content.addView(hint)
        content.addView(caption("鼠标速度 · 点倍率复位"))
        content.addView(row(slower, value, faster))
        update()
    }

    private var keyboardColumns = 0

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        if (keyboard.visibility == VISIBLE) {
            val available = (MeasureSpec.getSize(heightMeasureSpec) - paddingTop - paddingBottom).coerceAtLeast(0)
            keyboard.layoutParams.height = (available * 0.64f).roundToInt()
                .coerceIn(dp(144), dp(420)).coerceAtMost(available)
            val width = MeasureSpec.getSize(widthMeasureSpec) - paddingLeft - paddingRight
            drawKeys(width)
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    private fun drawKeys(width: Int) {
        val columns = (width / dp(54)).coerceIn(2, 12)
        if (columns == keyboardColumns) return
        keyboardColumns = columns
        keys.removeAllViews()
        playbackKeyGroups.forEach { (title, group) ->
            keys.addView(caption(title))
            group.chunked(columns).forEach { chunk ->
                val buttons = chunk.map { (label, code) -> key(label, code) }
                keys.addView(row(*(buttons + List(columns - chunk.size) { View(game) }).toTypedArray()))
            }
        }
    }

    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        removeCallbacks(trafficUpdate)
        if (isVisible && rail.visibility == VISIBLE) trafficUpdate.run()
    }

    override fun onDetachedFromWindow() {
        removeCallbacks(trafficUpdate)
        dialog?.dismiss()
        releasePlaybackInput()
        super.onDetachedFromWindow()
    }

    override fun releasePlaybackInput() {
        editor.ime.release()
        modifiers.forEach { it.second.isChecked = false }
        remote.modifiers = emptySet()
    }

    private fun setExpanded(expanded: Boolean) {
        handle.visibility = if (expanded) GONE else VISIBLE
        rail.visibility = if (expanded) VISIBLE else GONE
        removeCallbacks(trafficUpdate)
        if (expanded) trafficUpdate.run() else releasePlaybackInput()
    }

    private fun hideIme() {
        if (editor.hasFocus()) {
            input?.hideSoftInputFromWindow(editor.windowToken, 0)
            game.restorePlaybackFocus()
        }
    }

    private fun openKeyboard() {
        hideIme()
        setExpanded(false)
        handle.visibility = GONE
        drawKeys(width - paddingLeft - paddingRight)
        keyboard.visibility = VISIBLE
    }

    override fun closePlaybackPanel(): Boolean {
        when {
            keyboard.visibility == VISIBLE -> {
                keyboard.visibility = GONE
                releasePlaybackInput()
                setExpanded(true)
            }
            rail.visibility == VISIBLE -> {
                hideIme()
                setExpanded(false)
            }
            else -> return false
        }
        return true
    }

    override fun togglePlaybackIme() {
        if (keyboard.visibility == VISIBLE) closePlaybackPanel()
        if (input?.isActive(editor) == true &&
            ViewCompat.getRootWindowInsets(this)?.isVisible(WindowInsetsCompat.Type.ime()) == true) {
            hideIme()
        } else {
            editor.requestFocus()
            editor.post {
                if (isAttachedToWindow && hasWindowFocus() && editor.hasFocus()) {
                    input?.restartInput(editor)
                    input?.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT)
                }
            }
        }
    }

    private fun showShortcuts() {
        val shortcuts = PlaybackShortcut.entries
        showDialog(AlertDialog.Builder(game).setTitle("常用快捷键")
            .setItems(shortcuts.map { "${it.label} · ${it.keys}" }.toTypedArray()) { _, index ->
                shortcuts[index].send(remote)
            }
            .setNegativeButton("关闭", null).create())
    }

    private fun confirmDisconnect() {
        showDialog(AlertDialog.Builder(game).setTitle("断开串流？")
            .setNegativeButton("继续播放", null)
            .setPositiveButton("断开串流") { _, _ -> game.finish() }.create())
    }

    private fun showDialog(next: AlertDialog) {
        dialog?.dismiss()
        hideIme()
        dialog = next
        next.setOnDismissListener { if (dialog === next) dialog = null }
        next.show()
    }

    private fun key(label: String, code: Int) = action(label, when (label) {
        "←" -> "左方向键"
        "↑" -> "上方向键"
        "↓" -> "下方向键"
        "→" -> "右方向键"
        else -> label
    }) { remote.tap(code) }

    private fun mouse(label: String, button: Byte) = action(label, "鼠标$label") { game.clickPlaybackMouse(button) }

    private fun column() = LinearLayout(game).apply { orientation = LinearLayout.VERTICAL }

    private fun caption(label: String) = TextView(game).apply {
        text = label
        gravity = Gravity.CENTER
        textSize = 12f
        setTextColor(0xFFBDD2E9.toInt())
        setPadding(dp(4), dp(6), dp(4), dp(6))
    }

    private fun modifierRow() = row(*playbackModifiers.map { (name, code) -> modifier(name, code) }.toTypedArray())

    private fun action(label: String, description: String, onClick: () -> Unit) = Button(game, null, android.R.attr.borderlessButtonStyle).apply {
        text = label
        contentDescription = description
        gravity = Gravity.CENTER
        textSize = 13f
        isAllCaps = false
        setPadding(0, 0, 0, 0)
        minimumWidth = 0
        minWidth = 0
        setTextColor(Color.WHITE)
        setTypeface(null, Typeface.BOLD)
        setOnClickListener { onClick() }
        isFocusable = false
    }

    private fun modifier(label: String, code: Int) = ToggleButton(game).apply {
        textOn = label
        textOff = label
        text = label
        isAllCaps = false
        setTextColor(Color.WHITE)
        textSize = 12f
        setPadding(0, 0, 0, 0)
        minimumWidth = 0
        minWidth = 0
        background = background(DockColor)
        isFocusable = false
        modifiers.add(code to this)
        setOnCheckedChangeListener { _, enabled ->
            remote.modifiers = if (enabled) remote.modifiers + code else remote.modifiers - code
            background = background(if (enabled) SelectedColor else DockColor)
        }
    }

    private fun row(vararg items: View) = LinearLayout(game).apply {
        orientation = LinearLayout.HORIZONTAL
        items.forEach { addView(it, LinearLayout.LayoutParams(0, dp(48), 1f)) }
    }

    private fun background(color: Int) = GradientDrawable().apply {
        setColor(color)
        cornerRadius = dp(10).toFloat()
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).roundToInt()

    private companion object {
        val DockColor = 0xF2192532.toInt()
        val SelectedColor = 0xFF245DAA.toInt()
    }
}

private class PlaybackEditor(context: Context, keyboard: RemoteKeyboard) : View(context) {
    val ime = RemoteIme(this, keyboard)

    init {
        isFocusableInTouchMode = true
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onCheckIsTextEditor() = true
    override fun onCreateInputConnection(outAttrs: EditorInfo) = ime.connect(outAttrs)
    override fun onKeyDown(keyCode: Int, event: KeyEvent) = ime.handle(event) || super.onKeyDown(keyCode, event)
    override fun onKeyUp(keyCode: Int, event: KeyEvent) = ime.handle(event) || super.onKeyUp(keyCode, event)
    override fun onFocusChanged(gainFocus: Boolean, direction: Int, previouslyFocusedRect: Rect?) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        if (!gainFocus) ime.release()
    }
    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (!hasWindowFocus) ime.release()
    }
}
