package com.qingzhou.remote.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.BlendMode
import android.os.Build
import android.graphics.Paint
import android.graphics.RectF
import java.nio.ByteBuffer

internal fun frameNumber(frame: ByteArray): Long = ByteBuffer.wrap(frame, 4, 4).int.toLong() and 0xffffffffL

/** Both coordinates use the video rectangle after local zoom and pan. */
internal class SessionCursors(private val cursorAfter: (Long) -> ByteArray?) {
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
    private var inverse: Bitmap? = null
    private var masks = IntArray(0)
    private var maskIndices = IntArray(0)
    private val paint = Paint().apply { isFilterBitmap = false }
    fun ready(frame: Long) = sequence > 0 && frame > 0 && frame >= cleanFrame

    fun poll(): Boolean {
        val bytes = cursorAfter(sequence) ?: return false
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
            masks = pixels
            maskIndices = pixels.indices.filter { pixels[it] ushr 24 == 0 && pixels[it] != 0 }.toIntArray()
            inverse = if (Build.VERSION.SDK_INT >= 29 && maskIndices.isNotEmpty() && maskIndices.all { pixels[it] == 0xffffff }) {
                Bitmap.createBitmap(IntArray(w * h).apply { for (i in maskIndices) this[i] = -1 }, w, h, Bitmap.Config.ARGB_8888)
            } else null
        }
        return true
    }

    fun draw(canvas: Canvas, t: FloatArray, pointer: RemotePointerPosition, presented: Long,
             background: (Float, Float) -> Int) {
        val bmp = icon ?: return
        if (!visible || !ready(presented)) return
        val sx = t[3] / sourceW
        val sy = t[4] / sourceH
        canvas.save()
        canvas.clipRect(t[1], t[2], t[1] + t[3], t[2] + t[4])
        fun drawAt(x: Int, y: Int) {
            val dx = t[1] + (x - hotX) * sx
            val dy = t[2] + (y - hotY) * sy
            val rect = RectF(dx, dy, dx + bmp.width * sx, dy + bmp.height * sy)
            val mask = inverse
            if (mask != null && Build.VERSION.SDK_INT >= 29) {
                canvas.drawBitmap(bmp, null, rect, paint)
                paint.blendMode = BlendMode.DIFFERENCE
                canvas.drawBitmap(mask, null, rect, paint)
                paint.blendMode = null
            } else if (maskIndices.isNotEmpty()) {
                val resolved = masks.copyOf()
                for (i in maskIndices) {
                    val color = background(dx + (i % bmp.width + .5f) * sx, dy + (i / bmp.width + .5f) * sy)
                    resolved[i] = (color xor masks[i]) or 0xff000000.toInt()
                }
                canvas.drawBitmap(Bitmap.createBitmap(resolved, bmp.width, bmp.height, Bitmap.Config.ARGB_8888), null, rect, paint)
            } else canvas.drawBitmap(bmp, null, rect, paint)
        }
        drawAt(remoteX, remoteY)
        val localX = pointer.sourceX(sourceW)
        val localY = pointer.sourceY(sourceH)
        if (localX != remoteX || localY != remoteY) drawAt(localX, localY)
        if (buttons != 0) {
            val label = listOf("左", "中", "右").filterIndexed { i, _ -> buttons and (1 shl i) != 0 }.joinToString("+")
            val clip = canvas.clipBounds
            paint.color = -1
            paint.textSize = 14f * canvas.density.coerceAtLeast(160) / 160f
            canvas.drawText(label, clip.right - paint.measureText(label) - 4, clip.top + paint.textSize, paint)
        }
        canvas.restore()
    }
}
