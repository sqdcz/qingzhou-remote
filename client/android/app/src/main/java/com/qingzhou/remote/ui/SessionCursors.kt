package com.qingzhou.remote.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import java.nio.ByteBuffer

internal fun frameNumber(frame: ByteArray): Long = ByteBuffer.wrap(frame, 4, 4).int.toLong() and 0xffffffffL

/** Both coordinates use the video rectangle after local zoom and pan. */
internal class SessionCursors(private val density: Float, private val binding: SessionBinding) {
    private var sequence = 0L
    private var cleanFrame = 0L
    private var remoteX = 0
    private var remoteY = 0
    private var sourceW = 0
    private var sourceH = 0
    private var visible = false
    private var buttons = 0
    private var hotX = 0
    private var hotY = 0
    private var icon: Bitmap? = null
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val localArrow = Path().apply {
        moveTo(0f, 0f)
        lineTo(0f, 13f)
        lineTo(4f, 9f)
        lineTo(7f, 15f)
        lineTo(9f, 14f)
        lineTo(6f, 8f)
        lineTo(12f, 8f)
        close()
    }

    fun poll(): Boolean {
        val bytes = binding.cursorAfter(sequence) ?: return false
        val b = ByteBuffer.wrap(bytes)
        sequence = b.long
        cleanFrame = b.int.toLong() and 0xffffffffL
        remoteX = b.int
        remoteY = b.int
        sourceW = b.int
        sourceH = b.int
        visible = b.get().toInt() != 0
        buttons = b.get().toInt()
        if (b.hasRemaining()) {
            val w = b.short.toInt()
            val h = b.short.toInt()
            hotX = b.short.toInt()
            hotY = b.short.toInt()
            val pixels = IntArray(w * h) {
                val rgba = b.int
                (rgba ushr 8) or (rgba shl 24)
            }
            icon = Bitmap.createBitmap(pixels, w, h, Bitmap.Config.ARGB_8888)
        }
        return true
    }

    fun draw(canvas: Canvas, transform: FloatArray, pointer: RemotePointerPosition, presented: Long) {
        val left = transform[1]
        val top = transform[2]
        val width = transform[3]
        val height = transform[4]
        canvas.save()
        canvas.clipRect(left, top, left + width, top + height)
        if (visible && presented >= cleanFrame && presented > 0 && sourceW > 0 && sourceH > 0) {
            val sx = width / sourceW
            val sy = height / sourceH
            val x = left + remoteX * sx
            val y = top + remoteY * sy
            icon?.let { bmp ->
                val dx = x - hotX * sx
                val dy = y - hotY * sy
                paint.color = Color.WHITE
                canvas.drawBitmap(bmp, null, RectF(dx, dy, dx + bmp.width * sx, dy + bmp.height * sy), paint)
            }
            if (buttons != 0) {
                val pressed = buildString {
                    if (buttons and 1 != 0) append("左")
                    if (buttons and 2 != 0) append("中")
                    if (buttons and 4 != 0) append("右")
                }
                paint.textSize = 12 * density
                val labelWidth = paint.measureText(pressed)
                val dx = (x + 10 * density).coerceIn(left, (left + width - labelWidth - 6 * density).coerceAtLeast(left))
                val dy = (y - 6 * density).coerceIn((top + 15 * density).coerceAtMost(top + height), top + height)
                paint.color = 0xDD22334A.toInt()
                canvas.drawRoundRect(dx, dy - 14 * density, dx + labelWidth + 6 * density, dy + 2 * density, 3 * density, 3 * density, paint)
                paint.color = Color.WHITE
                canvas.drawText(pressed, dx + 3 * density, dy, paint)
            }
        }
        // Outline leaves the remote shape visible when both hotspots coincide.
        val x = left + pointer.x * transform[0]
        val y = top + pointer.y * transform[0]
        canvas.translate(x, y)
        canvas.scale(density, density)
        paint.style = Paint.Style.STROKE
        paint.color = Color.BLACK
        paint.strokeWidth = 2.8f
        canvas.drawPath(localArrow, paint)
        paint.color = 0xFF67E8F9.toInt()
        paint.strokeWidth = 1.4f
        canvas.drawPath(localArrow, paint)
        paint.style = Paint.Style.FILL
        canvas.restore()
    }
}
