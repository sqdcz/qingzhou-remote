package com.qingzhou.remote.ui

import android.content.Context
import android.widget.FrameLayout

/**
 * 远程画面容器：JPEG 画布与 H.264 Surface 双路径。
 *
 * 第一次收到 H.264 帧时自动切换，之后所有帧都走 MediaCodec Surface；
 * 老客户端协商到 JPEG 时继续用原来的 Bitmap 画布。对外 API 保持不变，
 * 会话页不需要知道底层换了渲染器。
 */
class RemoteView(context: Context) : FrameLayout(context) {

    enum class FitMode { FILL, FIT }

    private val canvas = RemoteCanvasView(context)
    private val surface = H264SurfaceView(context)
    private var useSurface = false

    init {
        addView(canvas, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(surface, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        surface.visibility = GONE
        canvas.onH264Detected = { payload, w, h ->
            if (!useSurface) {
                useSurface = true
                canvas.stopLoop()
                canvas.visibility = GONE
                surface.visibility = VISIBLE
                surface.setTouchpad(canvas.touchpadMode)
                surface.startLoop(payload, w, h)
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
        if (useSurface) {
            return when (surface.cycleFitMode()) {
                H264SurfaceView.FitMode.FILL -> FitMode.FILL
                H264SurfaceView.FitMode.FIT -> FitMode.FIT
            }
        }
        return when (canvas.cycleFitMode()) {
            RemoteCanvasView.FitMode.FILL -> FitMode.FILL
            RemoteCanvasView.FitMode.FIT -> FitMode.FIT
        }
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

    fun startLoop() {
        if (useSurface) surface.startLoop() else canvas.startLoop()
    }

    fun stopLoop() {
        canvas.stopLoop()
        surface.stopLoop()
    }

    companion object {
        val sentEvents = RemoteCanvasView.sentEvents
    }
}
