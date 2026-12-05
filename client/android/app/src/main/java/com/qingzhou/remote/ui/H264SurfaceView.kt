package com.qingzhou.remote.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.SurfaceTexture
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.SystemClock
import android.view.Choreographer
import android.view.MotionEvent
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.NativeBridge
import java.nio.ByteBuffer
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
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
    private val queue = ArrayBlockingQueue<ByteArray>(16)
    @Volatile private var running = false
    @Volatile private var surfaceReady = false
    /** UI 线程检测到分辨率变化时只置标志，重建由解码线程自己做——
     *  跨线程 stop() 正在使用的 MediaCodec 会抛 IllegalStateException。 */
    @Volatile private var needReset = false
    private var surface: Surface? = null
    private var decoder: Thread? = null
    private var codec: MediaCodec? = null
    private var videoW = 0
    private var videoH = 0
    private var looping = false
    private val frameCb = object : Choreographer.FrameCallback {
        override fun doFrame(t: Long) {
            if (!looping) return
            val got = pullFrame()
            if (got) invalidate()
            Choreographer.getInstance().postFrameCallback(this)
        }
    }

    var fitMode = FitMode.FIT
        private set
    var touchpadMode = true
        private set

    private var zoom = 1f
    private var panX = 0f
    private var panY = 0f
    private var padRx = 0f
    private var padRy = 0f
    private var padInit = false
    private var touching = false
    private var moved = false
    private var downAt = 0L
    private var downX = 0f
    private var downY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var pinchDist = 0f
    private var pinchCx = 0f
    private var pinchCy = 0f
    private var zoomStart = 1f
    private var scrollStartY = 0f
    private var scrollAcc = 0

    init {
        setBackgroundColor(0xFF000000.toInt())
        addView(texture, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(cursor, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        texture.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) {
                surface = Surface(st)
                surfaceReady = true
            }
            override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) {}
            override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean {
                surfaceReady = false
                surface?.release()
                surface = null
                stopDecoder()
                return true
            }
            override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
        }
    }

    fun setTouchpad(on: Boolean) {
        touchpadMode = on
        padInit = false
        cursor.invalidate()
    }

    fun cycleFitMode(): FitMode {
        fitMode = if (fitMode == FitMode.FILL) FitMode.FIT else FitMode.FILL
        zoom = 1f; panX = 0f; panY = 0f
        updateTransform()
        return fitMode
    }

    fun resetView() {
        zoom = 1f; panX = 0f; panY = 0f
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

    fun clickButton(button: Int) {
        sendAbs(padRx, padRy, 1, button)
        sendAbs(padRx, padRy, 2, button)
    }

    fun scroll(dir: Int) = sendAbs(padRx, padRy, 3, 0, dir)

    fun startLoop(initial: ByteArray? = null, w: Int = 0, h: Int = 0) {
        if (w > 0 && h > 0) {
            videoW = w; videoH = h
            texture.surfaceTexture?.setDefaultBufferSize(w, h)
            updateTransform()
        }
        if (initial != null) submit(initial)
        if (looping) return
        looping = true
        running = true
        if (decoder == null) decoder = Thread({ decodeLoop() }, "qz-h264-surface").also { it.start() }
        Choreographer.getInstance().postFrameCallback(frameCb)
    }

    fun stopLoop() {
        looping = false
        running = false
        stopDecoder()
        queue.clear()
    }

    private fun submit(payload: ByteArray) {
        if (!queue.offer(payload)) {
            queue.poll()
            queue.offer(payload)
        }
    }

    private fun pullFrame(): Boolean {
        val b = engine.takeFrame() ?: return false
        if (b.size < 40) return false
        val magic = ((b[0].toInt() and 0xFF) shl 24) or ((b[1].toInt() and 0xFF) shl 16) or
            ((b[2].toInt() and 0xFF) shl 8) or (b[3].toInt() and 0xFF)
        if (magic != 0x515A4652) return false
        fun u32(o: Int) = ((b[o].toInt() and 0xFF) shl 24) or ((b[o + 1].toInt() and 0xFF) shl 16) or
            ((b[o + 2].toInt() and 0xFF) shl 8) or (b[o + 3].toInt() and 0xFF)
        if ((b[33].toInt() and 0xFF) != 2) return false
        val w = u32(24); val h = u32(28)
        if (w <= 0 || h <= 0) return false
        if (w != videoW || h != videoH) {
            videoW = w; videoH = h
            padInit = false
            // SurfaceTexture 的默认 buffer 尺寸是视图尺寸（竖屏约 720×1600），
            // 和解码输出 1280×720 不一致，MediaCodec 渲染上去也是黑的。
            texture.surfaceTexture?.setDefaultBufferSize(w, h)
            // 只置标志：不能从 UI 线程 stop 解码线程正在用的 codec。
            needReset = true
            updateTransform()
        }
        submit(b.copyOfRange(34, b.size))
        return true
    }

    private fun decodeLoop() {
        val info = MediaCodec.BufferInfo()
        while (running) {
            if (!surfaceReady || surface == null) {
                try { Thread.sleep(20) } catch (_: InterruptedException) { break }
                continue
            }
            if (needReset) {
                needReset = false
                stopDecoder()
                queue.clear()
                continue
            }
            if (codec == null && !startDecoder()) {
                try { Thread.sleep(50) } catch (_: InterruptedException) { break }
                continue
            }
            val c = codec ?: break
            val data = try { queue.poll(100, TimeUnit.MILLISECONDS) } catch (_: InterruptedException) { null } ?: continue
            try {
                val inIdx = c.dequeueInputBuffer(10_000)
                if (inIdx >= 0) {
                    val buf = c.getInputBuffer(inIdx)
                    if (buf != null && buf.capacity() >= data.size) {
                        buf.clear(); buf.put(data)
                        c.queueInputBuffer(inIdx, 0, data.size, System.nanoTime() / 1000, 0)
                    }
                }
                var idle = 0
                while (running && idle < 12) {
                    val out = c.dequeueOutputBuffer(info, 5_000)
                    when {
                        out == MediaCodec.INFO_TRY_AGAIN_LATER -> idle++
                        out == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> idle = 0
                        out < 0 -> break
                        else -> {
                            idle = 0
                            c.releaseOutputBuffer(out, true)
                        }
                    }
                }
            } catch (e: Throwable) {
                android.util.Log.w("QZ-H264", "解码异常 ${e.javaClass.simpleName}: ${e.message}")
                stopDecoder()
            }
        }
        stopDecoder()
    }

    private fun startDecoder(): Boolean {
        val s = surface ?: return false
        return try {
            val fmt = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, videoW.coerceAtLeast(2), videoH.coerceAtLeast(2))
            val c = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            c.configure(fmt, s, null, 0)
            c.start()
            codec = c
            true
        } catch (e: Throwable) {
            android.util.Log.w("QZ-H264", "解码器启动失败: ${e.message}")
            false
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

    private fun stopDecoder() {
        try { codec?.stop() } catch (_: Throwable) {}
        try { codec?.release() } catch (_: Throwable) {}
        codec = null
    }

    private fun transform(): FloatArray {
        val vw = width.toFloat(); val vh = height.toFloat()
        if (videoW <= 0 || videoH <= 0 || vw <= 0 || vh <= 0) return floatArrayOf(1f, 0f, 0f, 0f, 0f)
        val base = if (fitMode == FitMode.FILL) max(vw / videoW, vh / videoH) else min(vw / videoW, vh / videoH)
        val sc = base * zoom
        val dw = videoW * sc; val dh = videoH * sc
        return floatArrayOf(sc, (vw - dw) / 2f + panX, (vh - dh) / 2f + panY, dw, dh)
    }

    private fun updateTransform() {
        val t = transform()
        texture.setTransform(Matrix().apply {
            setScale(t[0], t[0])
            postTranslate(t[1], t[2])
        })
        updateCursor()
    }

    private fun updateCursor() {
        if (!padInit || videoW <= 0) return
        val t = transform()
        cursor.setPos(t[1] + padRx * t[0], t[2] + padRy * t[0], touchpadMode)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        texture.layout(0, 0, r - l, b - t)
        cursor.layout(0, 0, r - l, b - t)
        updateTransform()
    }

    private fun sendAbs(rx: Float, ry: Float, kind: Int, button: Int = 0, arg: Int = 0) {
        RemoteCanvasView.sentEvents.incrementAndGet()
        try { NativeBridge.nativePointer(engine.handle(), rx.toInt(), ry.toInt(), kind, button, arg) } catch (_: Throwable) {}
    }

    private fun initPad() {
        if (!padInit) {
            padRx = videoW / 2f; padRy = videoH / 2f; padInit = true
        }
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (e.pointerCount >= 2) {
            if (touching) { touching = false; moved = false }
            when (e.actionMasked) {
                MotionEvent.ACTION_POINTER_DOWN -> {
                    pinchDist = hypot(e.getX(0) - e.getX(1), e.getY(0) - e.getY(1))
                    pinchCx = (e.getX(0) + e.getX(1)) / 2f; pinchCy = (e.getY(0) + e.getY(1)) / 2f
                    zoomStart = zoom; scrollStartY = pinchCy; scrollAcc = 0
                }
                MotionEvent.ACTION_MOVE -> {
                    val d = hypot(e.getX(0) - e.getX(1), e.getY(0) - e.getY(1))
                    val cx = (e.getX(0) + e.getX(1)) / 2f; val cy = (e.getY(0) + e.getY(1)) / 2f
                    if (abs(d - pinchDist) > 12f) {
                        if (pinchDist > 1f) zoom = (zoomStart * d / pinchDist).coerceIn(0.8f, 4f)
                        panX += cx - pinchCx; panY += cy - pinchCy
                        pinchCx = cx; pinchCy = cy; pinchDist = d
                        updateTransform()
                    } else {
                        val step = ((cy - scrollStartY) / 24f).toInt()
                        if (step != scrollAcc) { sendAbs(padRx, padRy, 3, 0, -(step - scrollAcc)); scrollAcc = step }
                    }
                }
                MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> pinchDist = 0f
            }
            return true
        }

        lastX = e.x; lastY = e.y
        if (touchpadMode) {
            initPad()
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downAt = SystemClock.uptimeMillis(); downX = e.x; downY = e.y
                    moveX = e.x; moveY = e.y
                    touching = true; moved = false
                }
                MotionEvent.ACTION_MOVE -> {
                    if (abs(e.x - downX) + abs(e.y - downY) > 6f) moved = true
                    if (moved) {
                        val k = (videoW.toFloat() / width.coerceAtLeast(1)).coerceIn(0.5f, 6f) * 0.9f
                        padRx = (padRx + (e.x - moveX) * k).coerceIn(0f, (videoW - 1).toFloat())
                        padRy = (padRy + (e.y - moveY) * k).coerceIn(0f, (videoH - 1).toFloat())
                        moveX = e.x; moveY = e.y
                        sendAbs(padRx, padRy, 0); updateCursor()
                    }
                }
                MotionEvent.ACTION_UP -> {
                    if (touching && !moved) {
                        sendAbs(padRx, padRy, 0)
                        val b = if (SystemClock.uptimeMillis() - downAt >= 420L) 1 else 0
                        sendAbs(padRx, padRy, 1, b); sendAbs(padRx, padRy, 2, b)
                    }
                    touching = false; moved = false
                }
                MotionEvent.ACTION_CANCEL -> { touching = false; moved = false }
            }
            return true
        }

        val t = transform()
        fun rx(x: Float) = ((x - t[1]) / t[0]).coerceIn(0f, (videoW - 1).toFloat())
        fun ry(y: Float) = ((y - t[2]) / t[0]).coerceIn(0f, (videoH - 1).toFloat())
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downAt = SystemClock.uptimeMillis(); downX = e.x; downY = e.y
                touching = true; moved = false
                sendAbs(rx(e.x), ry(e.y), 0)
            }
            MotionEvent.ACTION_MOVE -> {
                if (abs(e.x - downX) + abs(e.y - downY) > 8f) moved = true
                if (touching && moved) sendAbs(rx(e.x), ry(e.y), 0)
            }
            MotionEvent.ACTION_UP -> {
                if (touching && !moved) {
                    sendAbs(rx(e.x), ry(e.y), 0)
                    val b = if (SystemClock.uptimeMillis() - downAt >= 420L) 1 else 0
                    sendAbs(rx(e.x), ry(e.y), 1, b); sendAbs(rx(e.x), ry(e.y), 2, b)
                }
                touching = false
            }
            MotionEvent.ACTION_CANCEL -> touching = false
        }
        return true
    }

    private var moveX = 0f
    private var moveY = 0f

    private fun hypot(dx: Float, dy: Float): Float {
        val a = max(abs(dx), abs(dy)); if (a == 0f) return 0f
        val b = min(abs(dx), abs(dy)); val r = b / a
        return a * kotlin.math.sqrt(1f + r * r)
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
