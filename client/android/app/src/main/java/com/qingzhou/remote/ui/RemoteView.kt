package com.qingzhou.remote.ui

import android.content.Context
import android.view.KeyEvent
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.NativeBridge

/**
 * 远程画面容器：JPEG 画布与 H.264 Surface 双路径。
 *
 * 按视频包切换渲染器，切换时将触发切换的首包交给新的渲染器。
 */
class RemoteView(context: Context) : FrameLayout(context) {

    enum class FitMode { FILL, FIT }

    private val binding = SessionBinding()
    private val canvas = RemoteCanvasView(context, binding)
    private val surface = H264SurfaceView(context, binding)
    private var useSurface = false

    internal val ime = RemoteIme(this, binding)

    override fun onCheckIsTextEditor() = true
    override fun onCreateInputConnection(outAttrs: EditorInfo) = ime.connect(outAttrs)
    override fun onKeyDown(keyCode: Int, event: KeyEvent) = ime.handle(event) || super.onKeyDown(keyCode, event)
    override fun onKeyUp(keyCode: Int, event: KeyEvent) = ime.handle(event) || super.onKeyUp(keyCode, event)

    fun hideKeyboard() {
        context.getSystemService(InputMethodManager::class.java)?.hideSoftInputFromWindow(windowToken, 0)
    }

    fun showKeyboard() {
        requestFocus()
        post { context.getSystemService(InputMethodManager::class.java)?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT) }
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (!hasWindowFocus) {
            canvas.cancelPointer()
            surface.cancelPointer()
            ime.release()
        } else if (isFocused) {
            context.getSystemService(InputMethodManager::class.java)?.restartInput(this)
        }
    }

    init {
        isFocusableInTouchMode = true
        requestFocus()
        descendantFocusability = FOCUS_BLOCK_DESCENDANTS
        addView(canvas, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(surface, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        surface.visibility = GONE
        surface.onJpegDetected = { frame ->
            surface.stopLoop()
            surface.visibility = GONE
            useSurface = false
            canvas.visibility = VISIBLE
            canvas.paintFrame(frame)
            canvas.invalidate()
            canvas.startLoop()
        }
        canvas.onH264Detected = { frame, w, h ->
            if (!useSurface) {
                useSurface = true
                canvas.stopLoop()
                canvas.visibility = GONE
                surface.visibility = VISIBLE
                surface.setTouchpad(canvas.touchpadMode)
                surface.startLoop(frame, w, h)
            }
        }
    }

    val fitMode: FitMode
        get() = if (useSurface) {
            if (surface.fitMode == H264SurfaceView.FitMode.FILL) FitMode.FILL else FitMode.FIT
        } else {
            if (canvas.fitMode == RemoteCanvasView.FitMode.FILL) FitMode.FILL else FitMode.FIT
        }

    fun setTouchpad(on: Boolean) {
        canvas.setTouchpad(on)
        surface.setTouchpad(on)
    }

    fun cycleFitMode(): FitMode {
        canvas.cycleFitMode()
        surface.cycleFitMode()
        return fitMode
    }

    fun resetView() {
        canvas.resetView()
        surface.resetView()
    }

    fun remoteSize(): Pair<Int, Int> = if (useSurface) surface.remoteSize() else canvas.remoteSize()

    fun visibleRemoteRect(): IntArray? = if (useSurface) surface.visibleRemoteRect() else canvas.visibleRemoteRect()

    fun clickButton(button: Int) {
        if (useSurface) surface.clickButton(button) else canvas.clickButton(button)
    }

    fun scroll(dir: Int) {
        if (useSurface) surface.scroll(dir) else canvas.scroll(dir)
    }

    private val rendering = RendererLifecycle(
        resume = {
            if (useSurface) surface.startLoop() else canvas.startLoop()
            binding.refresh()
        },
        pause = {
            ime.release()
            canvas.stopLoop()
            surface.stopLoop()
        },
    )

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        rendering.update(true, windowVisibility == VISIBLE)
    }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        rendering.update(isAttachedToWindow, visibility == VISIBLE)
    }

    override fun onDetachedFromWindow() {
        rendering.update(false, false)
        super.onDetachedFromWindow()
    }

    fun stopLoop() = rendering.release()

    companion object {
        val sentEvents = RemoteCanvasView.sentEvents
    }
}

/** A disposed renderer or input connection must never consume the next session's frames or input. */
class SessionBinding {
    private val engine = Engine.instance
    private val id = engine.sessionId.value
    private val active get() = engine.inSession.value && engine.sessionId.value == id

    fun refresh() { if (active) engine.control(0) }
    fun frame(): ByteArray? = if (active) engine.takeFrame() else null
    fun cursorAfter(sequence: Long): ByteArray? = if (active) NativeBridge.nativeCursorAfter(engine.handle(), sequence) else null
    fun key(code: Int, down: Boolean) { if (active) engine.key(code, down) }
    fun text(text: String) { if (active) engine.text(text) }
    fun pointer(x: Int, y: Int, kind: Int, button: Int, arg: Int) {
        if (active) NativeBridge.nativePointer(engine.handle(), x, y, kind, button, arg)
    }
}
