package com.qingzhou.remote.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import android.view.ViewConfiguration
import android.view.Choreographer
import android.view.MotionEvent
import android.view.View
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.NativeBridge
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/**
 * 远程画面视图。
 *
 * 为什么不用 Compose 的 Canvas：Compose 每帧要走组合 + 布局 + 绘制，
 * 而这里每秒要贴 30 张图。走自定义 View + Choreographer 直接 drawBitmap，
 * 少两层抽象，低端机上差别很明显。
 *
 * ## 差分帧怎么处理
 *
 * 被控端发来的是"变化的那块矩形 + JPEG"，不是整屏。所以这里维护一张
 * 整屏 Bitmap 当画布：每来一块就贴到对应位置。关键帧且覆盖整屏时直接重建，
 * 省掉一次全屏绘制。
 *
 * ## 触摸映射
 *
 * 单指 = 远端鼠标（按下/移动/抬起），双指 = 本地缩放平移。
 * 这是远程桌面在手机上的通行动作，用户不用学。
 */
@SuppressLint("ViewConstructor")
class RemoteCanvasView(context: Context) : View(context) {

    companion object {
        /** 已发出的指针事件数。用于区分"没发出去"和"发了没生效" */
        val sentEvents = java.util.concurrent.atomic.AtomicLong()
    }

    /** 第一个 H.264 帧到达时通知外层切换 Surface 渲染；payload 不含 34 字节帧头。 */
    var onH264Detected: ((ByteArray, Int, Int) -> Unit)? = null

    private val engine = Engine.instance

    /** 整屏画布。尺寸变化（切分辨率、开副屏）时重建 */
    private var screen: Bitmap? = null
    private var jpegSample = 1
    private var sw = 0
    private var sh = 0

    private val paint = Paint(Paint.FILTER_BITMAP_FLAG or Paint.DITHER_FLAG)

    /** 显示模式：FILL=按宽度铺满（默认，消除大黑边），FIT=整屏装下（可能留黑边） */
    enum class FitMode { FILL, FIT }
    var fitMode = FitMode.FIT
        private set

    fun cycleFitMode(): FitMode {
        fitMode = if (fitMode == FitMode.FILL) FitMode.FIT else FitMode.FILL
        viewport.recenter()
        invalidate()
        return fitMode
    }

    /** 供控制板按钮调用：在当前指针位置发一次鼠标按键。button: 0=左 1=右 2=中 */
    fun clickButton(button: Int) = pointer.clickButton(button)

    fun scroll(dir: Int) = pointer.scroll(dir)

    private val pointer = RemotePointerPosition { x, y, kind, button, arg ->
        sentEvents.incrementAndGet()
        try {
            NativeBridge.nativePointer(engine.handle(), x, y, kind, button, arg)
        } catch (_: Throwable) {
        }
    }

    private val viewport = RemoteViewport(::invalidate) { scroll(it) }

    /**
     * 画面变换参数。FILL 用 max(宽比, 高比) 保证铺满（多余部分裁掉，可双指平移看）；
     * FIT 用 min 保证整屏可见（可能留黑边）。触摸映射必须和绘制用同一套参数。
     */
    private fun transform(bmp: Bitmap): FloatArray {
        val vw = width.toFloat()
        val vh = height.toFloat()
        val bw = sw.toFloat()
        val bh = sh.toFloat()
        val base = if (fitMode == FitMode.FILL) max(vw / bw, vh / bh) else min(vw / bw, vh / bh)
        val s = base * viewport.zoom
        val dw = bw * s
        val dh = bh * s
        val left = (vw - dw) / 2f + viewport.panX
        val top = (vh - dh) / 2f + viewport.panY
        return floatArrayOf(s, left, top, dw, dh)
    }

    private var looping = false
    private val frameCb = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            if (!looping) return
            // A capture can produce up to four separate JPEG rectangles.
            val deadline = System.nanoTime() + 4_000_000L
            var painted = 0
            while (painted < 4 && looping && pullFrame()) {
                painted++
                if (System.nanoTime() >= deadline) break
            }
            if (painted > 0) invalidate()
            if (looping) Choreographer.getInstance().postFrameCallback(this)
        }
    }

    fun startLoop() {
        if (looping) return
        looping = true
        Choreographer.getInstance().postFrameCallback(frameCb)
    }

    fun cancelPointer() = drag.cancel()

    fun stopLoop() {
        cancelPointer()
        looping = false
        Choreographer.getInstance().removeFrameCallback(frameCb)
    }

    /** 远端分辨率，给侧边面板显示用 */
    fun remoteSize(): Pair<Int, Int> = sw to sh

    fun resetView() {
        viewport.reset()
        invalidate()
    }

    /** 取一帧并贴到画布上。返回是否真的更新了。 */
    private fun pullFrame(): Boolean {
        val b = try {
            engine.takeFrame()
        } catch (_: Throwable) {
            null
        } ?: return false
        return paintFrame(b)
    }

    internal fun paintFrame(b: ByteArray): Boolean {
        if (b.size < 40) return false
        localCursor = b[32].toInt() and 2 == 0

        // 头 33 字节，大端
        val magic = ((b[0].toInt() and 0xFF) shl 24) or ((b[1].toInt() and 0xFF) shl 16) or
            ((b[2].toInt() and 0xFF) shl 8) or (b[3].toInt() and 0xFF)
        if (magic != 0x515A4652) return false
        fun u32(o: Int) = ((b[o].toInt() and 0xFF) shl 24) or ((b[o + 1].toInt() and 0xFF) shl 16) or
            ((b[o + 2].toInt() and 0xFF) shl 8) or (b[o + 3].toInt() and 0xFF)

        val x = u32(8)
        val y = u32(12)
        val w = u32(16)
        val h = u32(20)
        val nsw = u32(24)
        val nsh = u32(28)
        val key = b[32].toInt() and 1 == 1
        // 33 是编码标记，34 起才是码流。两种编码的头一样长
        val codec = b[33].toInt() and 0xFF
        val payload = 34
        if (w == 0 || h == 0 || nsw == 0 || nsh == 0) return false

        // H.264 不走 Bitmap：交给外层 TextureView + MediaCodec Surface。
        if (codec == 2) {
            screen = null
            val payload = b.copyOfRange(payload, b.size)
            onH264Detected?.invoke(payload, nsw, nsh)
            return false
        }

        // 画布尺寸变了（切分辨率 / 开副屏）：重建，旧内容作废
        if (screen == null || sw != nsw || sh != nsh) {
            // 不 recycle：H.264 路径下 screen 可能是解码器的双缓冲位图，回收了会把解码线程写崩
            var sample = 1
            val budget = Runtime.getRuntime().maxMemory() / 6
            while (nsw.toLong() * nsh * 4 / (sample * sample) > budget) sample *= 2
            jpegSample = sample
            screen = Bitmap.createBitmap((nsw + sample - 1) / sample, (nsh + sample - 1) / sample, Bitmap.Config.ARGB_8888)
            Canvas(screen!!).drawColor(Color.BLACK)
            sw = nsw
            sh = nsh
            drag.cancel()
            pointer.reset(sw, sh)
            viewport.reset()
        }

        val jpeg = try {
            BitmapFactory.decodeByteArray(b, payload, b.size - payload, BitmapFactory.Options().apply { inSampleSize = jpegSample })
        } catch (_: Throwable) {
            null
        } ?: return false

        val c = Canvas(screen!!)
        c.scale(screen!!.width.toFloat() / sw, screen!!.height.toFloat() / sh)
        if (key && x == 0 && y == 0 && w == nsw && h == nsh) {
            // 整屏关键帧：直接盖掉，不用按矩形贴
            c.drawBitmap(jpeg, null, Rect(0, 0, nsw, nsh), paint)
        } else {
            c.drawBitmap(jpeg, null, Rect(x.toInt(), y.toInt(), (x + w).toInt(), (y + h).toInt()), paint)
        }
        jpeg.recycle()
        return true
    }

    override fun onDraw(canvas: Canvas) {
        val bmp = screen ?: run {
            canvas.drawColor(Color.BLACK)
            return
        }
        if (width <= 0 || height <= 0) return

        // 绘制和触摸映射共用 transform，绝不各算一套（否则点了偏）
        val t = transform(bmp)
        val left = t[1]
        val top = t[2]
        val dw = t[3]
        val dh = t[4]

        canvas.drawColor(Color.BLACK)
        canvas.drawBitmap(bmp, null, RectF(left, top, left + dw, top + dh), paint)
        if (touchpadMode && localCursor) drawPadCursor(canvas, bmp)
    }

    /* ---------------- 触摸 ---------------- */

    private val drag = RemoteDrag(pointer, ViewConfiguration.get(context).scaledTouchSlop.toFloat())
    var localCursor = false
        set(value) {
            if (field == value) return
            field = value
            invalidate()
        }

    var touchpadMode = false
        private set

    fun setTouchpad(on: Boolean) {
        if (on != touchpadMode) drag.cancel()
        touchpadMode = on
        invalidate()
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val bmp = screen ?: return true
        if (viewport.handleTouch(e, width, height)) {
            drag.cancel()
            return true
        }
        val t = transform(bmp)
        val rx = (e.x - t[1]) / t[0]
        val ry = (e.y - t[2]) / t[0]
        val gain = (sw / width.coerceAtLeast(1).toFloat()).coerceIn(0.5f, 6f) * 0.9f
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (touchpadMode || (rx >= 0 && ry >= 0 && rx < sw && ry < sh)) {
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
        invalidate()
        return true
    }

    /**
     * 触控板模式的本地光标指示。
     *
     * 之前画了个大白圆，用户直接问"你操控个光圈干什么"——确实蠢。
     * 改成指针形状的小箭头：它只是"告诉你现在指在哪"，不该抢画面。
     */
    private fun drawPadCursor(canvas: Canvas, bmp: Bitmap) {
        val t = transform(bmp)
        val x = t[1] + pointer.x * t[0]
        val y = t[2] + pointer.y * t[0]
        val path = android.graphics.Path().apply {
            moveTo(x, y)
            lineTo(x, y + 16f)
            lineTo(x + 4.5f, y + 12f)
            lineTo(x + 7.5f, y + 18f)
            lineTo(x + 10f, y + 16.8f)
            lineTo(x + 7f, y + 11f)
            lineTo(x + 12f, y + 10.5f)
            close()
        }
        canvas.drawPath(path, Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xEEFFFFFF.toInt() })
        canvas.drawPath(
            path,
            Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = 0xCC000000.toInt(); style = Paint.Style.STROKE; strokeWidth = 1.4f
            },
        )
    }

    /**
     * 当前可见的远端矩形（像素）。给「设为副屏」用：
     * 用户双指放大到想看的区域，点一下副屏，就把这块单独投送。
     */
    fun visibleRemoteRect(): IntArray? {
        val bmp = screen ?: return null
        val vw = width.toFloat()
        val vh = height.toFloat()
        if (vw <= 0f || vh <= 0f) return null
        val t = transform(bmp)
        val s = t[0]
        val left = t[1]
        val top = t[2]
        val x0 = ((0f - left) / s).coerceIn(0f, sw - 1f)
        val y0 = ((0f - top) / s).coerceIn(0f, sh - 1f)
        val x1 = ((vw - left) / s).coerceIn(0f, sw.toFloat())
        val y1 = ((vh - top) / s).coerceIn(0f, sh.toFloat())
        val w = (x1 - x0).toInt()
        val h = (y1 - y0).toInt()
        if (w < 160 || h < 120) return null
        return intArrayOf(x0.toInt(), y0.toInt(), w, h)
    }

    override fun onDetachedFromWindow() {
        stopLoop()
        screen?.recycle()
        screen = null
        super.onDetachedFromWindow()
    }
}

/** JPEG 和 H.264 共用的本地视口与双指手势。 */
internal class RemoteViewport(
    private val onTransformChanged: () -> Unit,
    private val onScroll: (Int) -> Unit,
) {
    var zoom = 1f
        private set
    var panX = 0f
        private set
    var panY = 0f
        private set

    private var multiTouch = false
    private var pinching = false
    private var span = 0f
    private var focusX = 0f
    private var focusY = 0f
    private var scrollSteps = 0

    fun recenter() {
        panX = 0f
        panY = 0f
    }

    fun reset() {
        zoom = 1f
        recenter()
    }

    /** 从第二根手指按下起，消费整段触摸序列，包括最后一根手指的抬起。 */
    fun handleTouch(event: MotionEvent, width: Int, height: Int): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                multiTouch = false
                pinching = false
                return false
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                val consumed = multiTouch
                multiTouch = false
                return consumed
            }
        }
        if (event.pointerCount < 2) return multiTouch
        multiTouch = true

        // POINTER_UP 仍包含正在抬起的手指。用剩余手指重设基准，避免画面跳动。
        val lifted = if (event.actionMasked == MotionEvent.ACTION_POINTER_UP) event.actionIndex else -1
        if (lifted >= 0 && event.pointerCount == 2) return true
        val first = if (lifted == 0) 1 else 0
        val next = first + 1
        val second = if (lifted == next) next + 1 else next
        val x0 = event.getX(first)
        val y0 = event.getY(first)
        val x1 = event.getX(second)
        val y1 = event.getY(second)
        val currentSpan = kotlin.math.hypot(x0 - x1, y0 - y1)
        val currentX = (x0 + x1) / 2f
        val currentY = (y0 + y1) / 2f

        when (event.actionMasked) {
            MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_POINTER_UP -> {
                span = currentSpan
                focusX = currentX
                focusY = currentY
                scrollSteps = 0
            }
            MotionEvent.ACTION_MOVE -> {
                if (pinching || abs(currentSpan - span) > 12f) {
                    pinching = true
                    val nextZoom = if (span > 1f) (zoom * (currentSpan / span)).coerceIn(0.8f, 4f) else zoom
                    val scale = nextZoom / zoom
                    val centerX = width / 2f
                    val centerY = height / 2f
                    // 旧焦点下的内容在缩放后跟随新焦点。使用实际应用的缩放比，触及边界时仍可平移。
                    panX = currentX - centerX - (focusX - centerX - panX) * scale
                    panY = currentY - centerY - (focusY - centerY - panY) * scale
                    zoom = nextZoom
                    span = currentSpan
                    focusX = currentX
                    focusY = currentY
                    onTransformChanged()
                } else {
                    val steps = ((currentY - focusY) / 24f).toInt()
                    if (steps != scrollSteps) {
                        onScroll(-(steps - scrollSteps))
                        scrollSteps = steps
                    }
                }
            }
        }
        return true
    }
}
