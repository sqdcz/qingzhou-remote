package com.qingzhou.remote.ui

internal fun interface PointerSink {
    fun send(x: Int, y: Int, kind: Int, button: Int, arg: Int)
}

/** Toolbar actions and gestures target the same pixel in remote screen coordinates. */
internal class RemotePointerPosition(private val sink: PointerSink) {
    var x = 0
        private set
    var y = 0
        private set
    private var width = 0
    private var height = 0
    private val ready get() = width > 0 && height > 0

    private fun source(pixel: Int, encoded: Int, captured: Int): Int = if (encoded <= 1) 0 else
        ((pixel.toLong() * (captured - 1) + (encoded - 1) / 2) / (encoded - 1)).toInt()

    fun sourceX(sourceWidth: Int) = source(x, width, sourceWidth)
    fun sourceY(sourceHeight: Int) = source(y, height, sourceHeight)

    fun reset(width: Int, height: Int) {
        this.width = width
        this.height = height
        x = width / 2
        y = height / 2
    }

    fun sendAt(rx: Float, ry: Float, kind: Int, button: Int = 0, arg: Int = 0) {
        if (!ready) return
        x = rx.toInt().coerceIn(0, width - 1)
        y = ry.toInt().coerceIn(0, height - 1)
        sink.send(x, y, kind, button, arg)
    }

    fun clickButton(button: Int) {
        if (!ready) return
        sink.send(x, y, 1, button, 0)
        sink.send(x, y, 2, button, 0)
    }

    fun scroll(dir: Int) {
        if (ready) sink.send(x, y, 3, 0, dir)
    }
}
