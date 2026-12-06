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
import android.os.SystemClock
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
    fun clickButton(button: Int) {
        try {
            val (rx, ry) = toRemote(lastX, lastY)
            NativeBridge.nativePointer(engine.handle(), rx, ry, 1, button, 0)  // Down
            NativeBridge.nativePointer(engine.handle(), rx, ry, 2, button, 0)  // Up
        } catch (_: Throwable) {
        }
    }

    /** 供控制板滚轮按钮调用：滚动一格。dir: 1=向上 -1=向下 */
    fun scroll(dir: Int) {
        try {
            val (rx, ry) = toRemote(lastX, lastY)
            NativeBridge.nativePointer(engine.handle(), rx, ry, 3, 0, dir)
        } catch (_: Throwable) {
        }
    }

    private val viewport = RemoteViewport(::invalidate) { send(3, 0, it) }

    /**
     * 画面变换参数。FILL 用 max(宽比, 高比) 保证铺满（多余部分裁掉，可双指平移看）；
     * FIT 用 min 保证整屏可见（可能留黑边）。触摸映射必须和绘制用同一套参数。
     */
    private fun transform(bmp: Bitmap): FloatArray {
        val vw = width.toFloat()
        val vh = height.toFloat()
        val bw = bmp.width.toFloat()
        val bh = bmp.height.toFloat()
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
            val got = pullFrame()
            if (got) invalidate()
            Choreographer.getInstance().postFrameCallback(this)
        }
    }

    fun startLoop() {
        if (looping) return
        looping = true
        Choreographer.getInstance().postFrameCallback(frameCb)
    }

    fun stopLoop() {
        looping = false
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
        if (b.size < 40) return false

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

        // 画布尺寸变了（切分辨率 / 开副屏）：重建，旧内容作废
        if (screen == null || sw != nsw || sh != nsh) {
            // 不 recycle：H.264 路径下 screen 可能是解码器的双缓冲位图，回收了会把解码线程写崩
            screen = Bitmap.createBitmap(nsw, nsh, Bitmap.Config.ARGB_8888)
            Canvas(screen!!).drawColor(Color.BLACK)
            sw = nsw
            sh = nsh
            viewport.reset()
        }

        // H.264 不走 Bitmap：交给外层 TextureView + MediaCodec Surface。
        if (codec == 2) {
            val payload = b.copyOfRange(payload, b.size)
            onH264Detected?.invoke(payload, nsw, nsh)
            return false
        }

        val jpeg = try {
            BitmapFactory.decodeByteArray(b, payload, b.size - payload)
        } catch (_: Throwable) {
            null
        } ?: return false

        val c = Canvas(screen!!)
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
        if (touchpadMode && padInit) drawPadCursor(canvas, bmp)
    }

    /* ---------------- 触摸 ---------------- */

    private var downAt = 0L
    private var downX = 0f
    private var downY = 0f

    private fun toRemote(x: Float, y: Float): Pair<Int, Int> {
        val bmp = screen ?: return 0 to 0
        val t = transform(bmp)
        val s = t[0]
        val left = t[1]
        val top = t[2]
        val rx = ((x - left) / s).coerceIn(0f, bmp.width - 1f)
        val ry = ((y - top) / s).coerceIn(0f, bmp.height - 1f)
        return rx.toInt() to ry.toInt()
    }

    private fun send(kind: Int, button: Int = 0, arg: Int = 0) {
        val (rx, ry) = toRemote(lastX, lastY)
        sendAbs(rx.toFloat(), ry.toFloat(), kind, button, arg)
    }

    /** 直接按远端坐标发事件（触控板模式用它，不经过视图坐标换算） */
    private fun sendAbs(rx: Float, ry: Float, kind: Int, button: Int = 0, arg: Int = 0) {
        sentEvents.incrementAndGet()
        try {
            NativeBridge.nativePointer(engine.handle(), rx.toInt(), ry.toInt(), kind, button, arg)
        } catch (_: Throwable) {
        }
    }

    private var lastX = 0f
    private var lastY = 0f

    /**
     * 触控板语义（这是手机上远控的正确手感）：
     *   · 单指滑动 = 移动鼠标，不按任何键
     *   · 轻点（短、不动）= 左键单击
     *   · 长按（≥420ms、不动）= 右键单击
     *   · 双指上下滑 = 滚轮（不是缩放！滚轮在远控里比缩放常用得多）
     *   · 双指捏合 = 缩放画面，双指平移 = 移动画面
     *
     * 之前的问题：ACTION_DOWN 就发左键 Down，导致想移动鼠标时
     * 一按下去就点了左键，拖选、移动全乱——用户觉得"控制不了"。
     */
    /**
     * 操作模式。
     * - false = 直接点击：手指点哪儿，电脑光标就去哪儿（整屏适应时很难点准）
     * - true  = 触控板：滑动是相对移动，轻点是左键，长按右键，手机上还有个可见光标
     */
    var touchpadMode = false
        private set

    fun setTouchpad(on: Boolean) {
        touchpadMode = on
        padInit = false
        invalidate()
    }

    /** 触控板模式维护的远端光标位置（远端坐标系） */
    private var padRx = 0f
    private var padRy = 0f
    private var padInit = false
    private var padLastX = 0f
    private var padLastY = 0f

    private var touching = false
    private var moved = false          // 本次触摸是否已经移动（区分点击与滑动）

    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (viewport.handleTouch(e, width, height)) {
            touching = false
            moved = false
            return true
        }

        if (touchpadMode) {
            handleTouchpad(e)
            return true
        }

        lastX = e.x
        lastY = e.y
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downAt = SystemClock.uptimeMillis()
                downX = e.x
                downY = e.y
                touching = true
                moved = false
                // 关键：按下时只移动鼠标，绝不发按键
                send(0)
            }
            MotionEvent.ACTION_MOVE -> {
                if (touching) {
                    if (abs(e.x - downX) + abs(e.y - downY) > 8f) moved = true
                    if (moved) send(0)   // 滑动=移动鼠标，不按键
                }
            }
            MotionEvent.ACTION_UP -> {
                if (touching) {
                    touching = false
                    val held = SystemClock.uptimeMillis() - downAt
                    if (!moved) {
                        // 没移动：按停留时长区分左键 / 右键
                        send(0)   // 先把指针放到点击位置
                        if (held >= 420L) {
                            send(1, 1)   // 右键 Down
                            send(2, 1)   // 右键 Up
                        } else {
                            send(1)      // 左键 Down
                            send(2)      // 左键 Up
                        }
                    }
                    // 移动过的话，鼠标已经在 MOVE 里到位了，这里不按键
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                touching = false
                moved = false
            }
        }
        return true
    }

    /**
     * 触控板模式：手指在屏幕上滑动 = 相对移动远端光标。
     *
     * 为什么需要它：整屏适应后电脑画面只占屏幕中间一条，直接点按几乎不可能
     * 点准目标，手感完全失控。触控板模式不要求点准——滑动靠近，轻点确认。
     */
    private fun handleTouchpad(e: MotionEvent) {
        lastX = e.x
        lastY = e.y
        if (!padInit) {
            val m = screen
            if (m != null) {
                padRx = m.width / 2f
                padRy = m.height / 2f
            }
            padInit = true
        }
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downAt = SystemClock.uptimeMillis()
                downX = e.x
                downY = e.y
                padLastX = e.x
                padLastY = e.y
                touching = true
                moved = false
            }
            MotionEvent.ACTION_MOVE -> {
                if (!touching) return
                val dx = e.x - padLastX
                val dy = e.y - padLastY
                padLastX = e.x
                padLastY = e.y
                if (abs(e.x - downX) + abs(e.y - downY) > 6f) moved = true
                if (!moved) return
                // 换算倍率只跟"远端宽 / 视图宽"有关，**刻意不含缩放**：
                // 早先按画面缩放算，一放大光标就飞，手感完全没法用。
                // 0.9 让一整屏宽度的滑动大约走完 90% 桌面，正好够用又不飘。
                val m = screen ?: return
                if (width <= 0) return
                val k = (m.width / width.toFloat()).coerceIn(0.5f, 6f) * 0.9f
                padRx = (padRx + dx * k).coerceIn(0f, (m.width - 1).toFloat())
                padRy = (padRy + dy * k).coerceIn(0f, (m.height - 1).toFloat())
                sendAbs(padRx, padRy, 0)
                invalidate()
            }
            MotionEvent.ACTION_UP -> {
                if (touching && !moved) {
                    val held = SystemClock.uptimeMillis() - downAt
                    sendAbs(padRx, padRy, 0)
                    if (held >= 420L) {
                        sendAbs(padRx, padRy, 1, 1)
                        sendAbs(padRx, padRy, 2, 1)
                    } else {
                        sendAbs(padRx, padRy, 1, 0)
                        sendAbs(padRx, padRy, 2, 0)
                    }
                }
                touching = false
                moved = false
            }
            MotionEvent.ACTION_CANCEL -> {
                touching = false
                moved = false
            }
        }
    }

    /**
     * 触控板模式的本地光标指示。
     *
     * 之前画了个大白圆，用户直接问"你操控个光圈干什么"——确实蠢。
     * 改成指针形状的小箭头：它只是"告诉你现在指在哪"，不该抢画面。
     */
    private fun drawPadCursor(canvas: Canvas, bmp: Bitmap) {
        val t = transform(bmp)
        val x = t[1] + padRx * t[0]
        val y = t[2] + padRy * t[0]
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
        val x0 = ((0f - left) / s).coerceIn(0f, bmp.width - 1f)
        val y0 = ((0f - top) / s).coerceIn(0f, bmp.height - 1f)
        val x1 = ((vw - left) / s).coerceIn(0f, bmp.width.toFloat())
        val y1 = ((vh - top) / s).coerceIn(0f, bmp.height.toFloat())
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
