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
class RemoteView(context: Context) : View(context) {

    private val engine = Engine.instance

    /** 整屏画布。尺寸变化（切分辨率、开副屏）时重建 */
    private var screen: Bitmap? = null
    private var sw = 0
    private var sh = 0

    private val paint = Paint(Paint.FILTER_BITMAP_FLAG or Paint.DITHER_FLAG)

    /** 本地缩放：1 = 铺满（fit） */
    private var zoom = 1f
    private var panX = 0f
    private var panY = 0f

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

    fun resetView() {
        zoom = 1f
        panX = 0f
        panY = 0f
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
        if (w == 0 || h == 0 || nsw == 0 || nsh == 0) return false

        val jpeg = try {
            BitmapFactory.decodeByteArray(b, 33, b.size - 33)
        } catch (_: Throwable) {
            null
        } ?: return false

        // 画布尺寸变了（切分辨率 / 开副屏）：重建，旧内容作废
        if (screen == null || sw != nsw || sh != nsh) {
            screen?.recycle()
            screen = Bitmap.createBitmap(nsw, nsh, Bitmap.Config.ARGB_8888)
            Canvas(screen!!).drawColor(Color.BLACK)
            sw = nsw
            sh = nsh
            zoom = 1f
            panX = 0f
            panY = 0f
        }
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
        val vw = width.toFloat()
        val vh = height.toFloat()
        if (vw <= 0f || vh <= 0f) return

        // fit：等比缩放到刚好装下
        val base = min(vw / bmp.width, vh / bmp.height)
        val s = base * zoom
        val dw = bmp.width * s
        val dh = bmp.height * s
        val left = (vw - dw) / 2f + panX
        val top = (vh - dh) / 2f + panY

        canvas.drawColor(Color.BLACK)
        canvas.drawBitmap(bmp, null, RectF(left, top, left + dw, top + dh), paint)
    }

    /* ---------------- 触摸 ---------------- */

    private var downAt = 0L
    private var downX = 0f
    private var downY = 0f
    private var sentDown = false

    // 双指缩放
    private var pinchDist = 0f
    private var pinchCx = 0f
    private var pinchCy = 0f
    private var zoomStart = 1f

    private fun toRemote(x: Float, y: Float): Pair<Int, Int> {
        val bmp = screen ?: return 0 to 0
        val vw = width.toFloat()
        val vh = height.toFloat()
        val base = min(vw / bmp.width, vh / bmp.height)
        val s = base * zoom
        val dw = bmp.width * s
        val dh = bmp.height * s
        val left = (vw - dw) / 2f + panX
        val top = (vh - dh) / 2f + panY
        val rx = ((x - left) / s).coerceIn(0f, bmp.width - 1f)
        val ry = ((y - top) / s).coerceIn(0f, bmp.height - 1f)
        return rx.toInt() to ry.toInt()
    }

    private fun send(kind: Int, button: Int = 0, arg: Int = 0) {
        val (rx, ry) = toRemote(lastX, lastY)
        try {
            NativeBridge.nativePointer(engine.handle(), rx, ry, kind, button, arg)
        } catch (_: Throwable) {
        }
    }

    private var lastX = 0f
    private var lastY = 0f

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val pointers = e.pointerCount

        if (pointers >= 2) {
            // 双指：本地缩放 + 平移。若之前单指按下过，先补一个抬起，避免远端卡在按下状态
            if (sentDown) {
                send(2)
                sentDown = false
            }
            when (e.actionMasked) {
                MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_MOVE -> {
                    val d = hypot(
                        e.getX(0) - e.getX(1),
                        e.getY(0) - e.getY(1)
                    )
                    val cx = (e.getX(0) + e.getX(1)) / 2f
                    val cy = (e.getY(0) + e.getY(1)) / 2f
                    if (e.actionMasked == MotionEvent.ACTION_POINTER_DOWN || pinchDist == 0f) {
                        pinchDist = d
                        pinchCx = cx
                        pinchCy = cy
                        zoomStart = zoom
                    } else {
                        if (pinchDist > 1f) {
                            zoom = (zoomStart * (d / pinchDist)).coerceIn(0.5f, 6f)
                        }
                        panX += cx - pinchCx
                        panY += cy - pinchCy
                        pinchCx = cx
                        pinchCy = cy
                    }
                    invalidate()
                }
                MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    pinchDist = 0f
                }
            }
            return true
        }

        lastX = e.x
        lastY = e.y
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downAt = SystemClock.uptimeMillis()
                downX = e.x
                downY = e.y
                send(0)          // Move
                send(1)          // Down
                sentDown = true
            }
            MotionEvent.ACTION_MOVE -> {
                if (sentDown) send(0)
            }
            MotionEvent.ACTION_UP -> {
                if (sentDown) {
                    send(2)      // Up
                    sentDown = false
                    // 长按 = 右键：按住超过 500ms 且几乎没移动
                    val held = SystemClock.uptimeMillis() - downAt
                    val moved = abs(e.x - downX) + abs(e.y - downY)
                    if (held >= 500 && moved < 20f) {
                        send(1, 1)   // 右键 Down
                        send(2, 1)   // 右键 Up
                    }
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                if (sentDown) {
                    send(2)
                    sentDown = false
                }
            }
        }
        return true
    }

    private fun hypot(dx: Float, dy: Float): Float {
        val a = max(abs(dx), abs(dy))
        if (a == 0f) return 0f
        val b = min(abs(dx), abs(dy))
        val r = b / a
        return a * kotlin.math.sqrt(1f + r * r)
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
        val base = min(vw / bmp.width, vh / bmp.height)
        val s = base * zoom
        val dw = bmp.width * s
        val dh = bmp.height * s
        val left = (vw - dw) / 2f + panX
        val top = (vh - dh) / 2f + panY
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
