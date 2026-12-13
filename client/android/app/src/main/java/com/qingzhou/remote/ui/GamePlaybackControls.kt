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
import android.widget.ToggleButton
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.limelight.Game
import kotlin.math.roundToInt

internal fun registerPlaybackControls() {
    Game.setPlaybackControlsFactory(::GamePlaybackControls)
}

private class GamePlaybackControls(private val game: Game) : FrameLayout(game) {
    private val input = game.getSystemService(InputMethodManager::class.java)
    private val remote = RemoteKeyboard(game::sendPlaybackKey, game::sendPlaybackText)
    private val editor = PlaybackEditor(game, remote)
    private val handle = action("工具", "展开串流侧栏") { setExpanded(true) }
    private val rail = ScrollView(game)
    private var dialog: AlertDialog? = null

    init {
        addView(editor, LayoutParams(1, 1, Gravity.START or Gravity.TOP))
        addView(handle, LayoutParams(dp(52), dp(48), Gravity.END or Gravity.CENTER_VERTICAL))
        addView(rail, LayoutParams(dp(144), LayoutParams.WRAP_CONTENT, Gravity.END or Gravity.CENTER_VERTICAL))
        handle.background = background(DockColor)
        rail.background = background(DockColor)
        rail.isFillViewport = false
        val content = LinearLayout(game).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(4), dp(4), dp(4), dp(4))
        }
        rail.addView(content)
        content.addView(row(action("输入文字", "显示手机键盘", ::showKeyboard),
            action("收起", "收起串流侧栏") { setExpanded(false) }))
        content.addView(row(key("Esc", "退出键", 0x1B), key("Tab", "制表键", 0x09)))
        content.addView(row(key("←", "左方向键", 0x25), key("↑", "上方向键", 0x26),
            key("↓", "下方向键", 0x28), key("→", "右方向键", 0x27)))
        content.addView(row(modifier("Ctrl", 0x11), modifier("Alt", 0x12)))
        content.addView(row(modifier("Shift", 0x10), modifier("Win", 0x5B)))
        content.addView(row(action("快捷键", "常用快捷键", ::showShortcuts),
            action("画质", "串流画质") { playbackQualityDialog(game, ::showDialog) }))
        content.addView(row(action("断开", "断开串流", ::confirmDisconnect)))
        setExpanded(false)
        ViewCompat.setOnApplyWindowInsetsListener(this) { _, insets ->
            val cutout = insets.getInsets(WindowInsetsCompat.Type.displayCutout())
            val keyboard = insets.getInsets(WindowInsetsCompat.Type.ime())
            setPadding(cutout.left, cutout.top, cutout.right, maxOf(cutout.bottom, keyboard.bottom))
            insets
        }
    }

    override fun onDetachedFromWindow() {
        dialog?.dismiss()
        editor.ime.release()
        super.onDetachedFromWindow()
    }

    private fun setExpanded(expanded: Boolean) {
        handle.visibility = if (expanded) View.GONE else View.VISIBLE
        rail.visibility = if (expanded) View.VISIBLE else View.GONE
    }

    private fun showKeyboard() {
        if (input?.isActive(editor) == true &&
            ViewCompat.getRootWindowInsets(this)?.isVisible(WindowInsetsCompat.Type.ime()) == true) {
            input.hideSoftInputFromWindow(editor.windowToken, 0)
            game.restorePlaybackFocus()
        } else {
            editor.requestFocus()
            editor.post { if (editor.hasFocus()) input?.showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT) }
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
        input?.hideSoftInputFromWindow(editor.windowToken, 0)
        game.restorePlaybackFocus()
        dialog = next
        next.setOnDismissListener { if (dialog === next) dialog = null }
        next.show()
    }

    private fun key(label: String, description: String, code: Int) = action(label, description) { remote.tap(code) }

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
