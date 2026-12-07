package com.qingzhou.remote.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.SurfaceTexture
import android.media.MediaCodec
import android.media.MediaFormat
import android.view.ViewConfiguration
import android.view.Choreographer
import android.view.MotionEvent
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.NativeBridge
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/**
 * H.264 远程画面：MediaCodec 解码到 Surface，由 TextureView 合成。
 *
 * 这条路径不读取 `Image.planes`。之前 ByteBuffer 输出在部分高通/ColorOS 设备上
 * 会在解码线程 SIGSEGV；Surface 输出把 YUV→RGB 交给 GPU，是 Android 官方推荐路径。
 */
class H264SurfaceView(context: Context) : ViewGroup(context) {

    enum class FitMode { FILL, FIT }

    private val engine = Engine.instance
    private val texture = TextureView(context)
    private val cursor = CursorView(context)
    private val sessions = DecoderSessions()
    private var outputSurface: Surface? = null
    private var videoW = 0
    private var videoH = 0
    private var looping = false
    private val frameCb = object : Choreographer.FrameCallback {
        override fun doFrame(t: Long) {
            if (!looping) return
            val count = pullAvailableFrames(System::nanoTime) {
                looping && sessions.hasCapacity() && pullFrame()
            }
            if (count > 0) invalidate()
            if (looping) Choreographer.getInstance().postFrameCallback(this)
        }
    }

    var fitMode = FitMode.FIT
        private set
    var touchpadMode = true
        private set

    private val viewport = RemoteViewport(::updateTransform) { scroll(it) }
    init {
        setBackgroundColor(0xFF000000.toInt())
        addView(texture, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(cursor, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        texture.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) {
                if (videoW > 0 && videoH > 0) st.setDefaultBufferSize(videoW, videoH)
                val surface = Surface(st)
                outputSurface = surface
                sessions.attach { run -> decodeLoop(run, surface) }
            }
            override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) {}
            override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                val surface = outputSurface
                outputSurface = null
                sessions.detach {
                    surface?.release()
                    st.release()
                }
                return false
            }
            override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
        }
    }

    fun setTouchpad(on: Boolean) {
        if (touchpadMode == on) return
        drag.cancel()
        touchpadMode = on
        cursor.setPos(0f, 0f, false)
    }

    fun cycleFitMode(): FitMode {
        fitMode = if (fitMode == FitMode.FILL) FitMode.FIT else FitMode.FILL
        viewport.reset()
        updateTransform()
        return fitMode
    }

    fun resetView() {
        viewport.reset()
        updateTransform()
    }

    fun remoteSize(): Pair<Int, Int> = videoW to videoH

    fun visibleRemoteRect(): IntArray? {
        if (videoW <= 0 || videoH <= 0 || width <= 0 || height <= 0) return null
        val t = transform()
        val x0 = ((0f - t[1]) / t[0]).coerceIn(0f, (videoW - 1).toFloat())
        val y0 = ((0f - t[2]) / t[0]).coerceIn(0f, (videoH - 1).toFloat())
        val x1 = ((width - t[1]) / t[0]).coerceIn(0f, videoW.toFloat())
        val y1 = ((height - t[2]) / t[0]).coerceIn(0f, videoH.toFloat())
        val w = (x1 - x0).toInt(); val h = (y1 - y0).toInt()
        if (w < 160 || h < 120) return null
        return intArrayOf(x0.toInt(), y0.toInt(), w, h)
    }

    fun clickButton(button: Int) = pointer.clickButton(button)

    fun scroll(dir: Int) = pointer.scroll(dir)

    private val pointer = RemotePointerPosition { x, y, kind, button, arg ->
        RemoteCanvasView.sentEvents.incrementAndGet()
        try {
            NativeBridge.nativePointer(engine.handle(), x, y, kind, button, arg)
        } catch (_: Throwable) {
        }
    }

    internal var onJpegDetected: ((ByteArray) -> Unit)? = null

    fun startLoop(initial: ByteArray? = null, w: Int = 0, h: Int = 0) {
        if (w > 0 && h > 0) {
            videoW = w; videoH = h
            pointer.reset(w, h)
            texture.surfaceTexture?.setDefaultBufferSize(w, h)
            updateTransform()
        }
        sessions.start(videoW, videoH)
        if (initial != null) sessions.submit(initial)
        if (looping) return
        looping = true
        Choreographer.getInstance().postFrameCallback(frameCb)
    }

    fun cancelPointer() = drag.cancel()

    fun stopLoop() {
        cancelPointer()
        looping = false
        Choreographer.getInstance().removeFrameCallback(frameCb)
        sessions.stop()
    }

    private fun pullFrame(): Boolean {
        val b = engine.takeFrame() ?: return false
        if (b.size < 40) return false
        val magic = ((b[0].toInt() and 0xFF) shl 24) or ((b[1].toInt() and 0xFF) shl 16) or
            ((b[2].toInt() and 0xFF) shl 8) or (b[3].toInt() and 0xFF)
        if (magic != 0x515A4652) return false
        fun u32(o: Int) = ((b[o].toInt() and 0xFF) shl 24) or ((b[o + 1].toInt() and 0xFF) shl 16) or
            ((b[o + 2].toInt() and 0xFF) shl 8) or (b[o + 3].toInt() and 0xFF)
        localCursor = b[32].toInt() and 2 == 0
        if ((b[33].toInt() and 0xFF) != 2) {
            onJpegDetected?.invoke(b)
            return false
        }
        val w = u32(24); val h = u32(28)
        if (w <= 0 || h <= 0) return false
        if (w != videoW || h != videoH) {
            videoW = w; videoH = h
            drag.cancel()
            pointer.reset(w, h)
            cursor.setPos(0f, 0f, false)
            // SurfaceTexture 的默认 buffer 尺寸是视图尺寸（竖屏约 720×1600），
            // 和解码输出 1280×720 不一致，MediaCodec 渲染上去也是黑的。
            texture.surfaceTexture?.setDefaultBufferSize(w, h)
            sessions.start(w, h)
            updateTransform()
        }
        sessions.submit(b.copyOfRange(34, b.size))
        return true
    }

    private fun decodeLoop(run: DecoderSessions.Run, surface: Surface) {
        val info = MediaCodec.BufferInfo()
        var pending: ByteArray? = null
        var codec: MediaCodec? = null
        try {
            while (run.active) {
                if (codec == null) {
                    codec = startDecoder(run.width, run.height, surface)
                    if (codec == null) {
                        Thread.sleep(50)
                        continue
                    }
                }
                val c = codec
                try {
                    val data = pending ?: run.nextFrame()
                    if (!run.active) break
                    if (data != null) {
                        val inIdx = c.dequeueInputBuffer(0)
                        if (inIdx < 0) {
                            pending = data
                        } else {
                            pending = null
                            val buf = checkNotNull(c.getInputBuffer(inIdx))
                            buf.clear()
                            buf.put(data)
                            c.queueInputBuffer(inIdx, 0, data.size, System.nanoTime() / 1000, 0)
                        }
                    }
                    // Only wait for output when input is backpressured. An idle queue
                    // still wakes periodically to render delayed output from the last input.
                    drainDecoderOutput(
                        if (pending != null) 5_000L else 0L,
                        { timeout -> c.dequeueOutputBuffer(info, timeout) },
                        { index -> c.releaseOutputBuffer(index, true) },
                    )
                } catch (e: Exception) {
                    if (e is InterruptedException) throw e
                    pending = null
                    android.util.Log.w("QZ-H264", "解码异常", e)
                    stopDecoder(c)
                    codec = null
                }
            }
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        } finally {
            codec?.let(::stopDecoder)
        }
    }

    private fun startDecoder(width: Int, height: Int, surface: Surface): MediaCodec? {
        var codec: MediaCodec? = null
        return try {
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
            codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            codec.configure(format, surface, null, 0)
            codec.start()
            codec
        } catch (e: Exception) {
            codec?.let(::stopDecoder)
            android.util.Log.w("QZ-H264", "解码器启动失败", e)
            null
        }
    }

    /** 从 Annex-B 里抠出 SPS(7) / PPS(8) 当 CSD */
    private fun extractCsd(d: ByteArray): Pair<ByteArray, ByteArray>? {
        var sps: ByteArray? = null
        var pps: ByteArray? = null
        var i = 0
        while (i + 4 < d.size) {
            val sc = when {
                d[i].toInt() == 0 && d[i + 1].toInt() == 0 && d[i + 2].toInt() == 0 && d[i + 3].toInt() == 1 -> 4
                d[i].toInt() == 0 && d[i + 1].toInt() == 0 && d[i + 2].toInt() == 1 -> 3
                else -> 0
            }
            if (sc == 0) { i++; continue }
            val start = i + sc
            if (start >= d.size) break
            val type = d[start].toInt() and 0x1F
            var j = start + 1
            while (j + 3 < d.size) {
                if (d[j].toInt() == 0 && d[j + 1].toInt() == 0 &&
                    (d[j + 2].toInt() == 1 || (d[j + 2].toInt() == 0 && d[j + 3].toInt() == 1))) break
                j++
            }
            val end = if (j + 3 < d.size) j else d.size
            if (type == 7 && sps == null) sps = d.copyOfRange(start, end)
            if (type == 8 && pps == null) pps = d.copyOfRange(start, end)
            i = j
        }
        return if (sps != null && pps != null) sps to pps else null
    }

    private fun stopDecoder(codec: MediaCodec) {
        try { codec.stop() } catch (_: Exception) {}
        try { codec.release() } catch (_: Exception) {}
    }

    private fun transform(): FloatArray {
        val vw = width.toFloat(); val vh = height.toFloat()
        if (videoW <= 0 || videoH <= 0 || vw <= 0 || vh <= 0) return floatArrayOf(1f, 0f, 0f, 0f, 0f)
        val base = if (fitMode == FitMode.FILL) max(vw / videoW, vh / videoH) else min(vw / videoW, vh / videoH)
        val sc = base * viewport.zoom
        val dw = videoW * sc; val dh = videoH * sc
        return floatArrayOf(sc, (vw - dw) / 2f + viewport.panX, (vh - dh) / 2f + viewport.panY, dw, dh)
    }

    private fun updateTransform() {
        if (videoW <= 0 || videoH <= 0 || texture.width <= 0 || texture.height <= 0) return
        val t = transform()
        texture.setTransform(Matrix().apply {
            // TextureView 先把视频铺到组件大小，矩阵再把它映射到目标矩形。
            setScale(t[3] / texture.width, t[4] / texture.height)
            postTranslate(t[1], t[2])
        })
        updateCursor()
    }

    private fun updateCursor() {
        if (videoW <= 0) return
        val t = transform()
        cursor.setPos(t[1] + pointer.x * t[0], t[2] + pointer.y * t[0], touchpadMode && localCursor)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        texture.layout(0, 0, r - l, b - t)
        cursor.layout(0, 0, r - l, b - t)
        updateTransform()
    }

    private val drag = RemoteDrag(pointer, ViewConfiguration.get(context).scaledTouchSlop.toFloat())
    var localCursor = false
        set(value) {
            if (field == value) return
            field = value
            updateCursor()
        }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (videoW <= 0 || videoH <= 0) return true
        if (viewport.handleTouch(e, width, height)) {
            drag.cancel()
            return true
        }
        val t = transform()
        val rx = (e.x - t[1]) / t[0]
        val ry = (e.y - t[2]) / t[0]
        val gain = (videoW / width.coerceAtLeast(1).toFloat()).coerceIn(0.5f, 6f) * 0.9f
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (touchpadMode || (rx >= 0 && ry >= 0 && rx < videoW && ry < videoH)) {
                    drag.down(e.x, e.y, rx, ry, e.eventTime, touchpadMode)
                }
            }
            MotionEvent.ACTION_MOVE -> drag.move(e.x, e.y, rx, ry, gain, e.eventTime)
            MotionEvent.ACTION_UP -> {
                drag.move(e.x, e.y, rx, ry, gain, e.eventTime)
                drag.up(e.eventTime)
            }
            MotionEvent.ACTION_CANCEL -> drag.cancel()
        }
        updateCursor()
        return true
    }

    private class CursorView(context: Context) : View(context) {
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xEEFFFFFF.toInt() }
        private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xCC000000.toInt(); style = Paint.Style.STROKE; strokeWidth = 1.4f }
        private var x = 0f; private var y = 0f; private var visible = false
        fun setPos(px: Float, py: Float, show: Boolean) { x = px; y = py; visible = show; invalidate() }
        override fun onDraw(c: Canvas) {
            if (!visible) return
            val p = Path().apply {
                moveTo(x, y); lineTo(x, y + 16f); lineTo(x + 4.5f, y + 12f)
                lineTo(x + 7.5f, y + 18f); lineTo(x + 10f, y + 16.8f)
                lineTo(x + 7f, y + 11f); lineTo(x + 12f, y + 10.5f); close()
            }
            c.drawPath(p, fill); c.drawPath(p, edge)
        }
    }
}
