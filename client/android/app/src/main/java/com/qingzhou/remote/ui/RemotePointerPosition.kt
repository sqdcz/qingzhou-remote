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
    private var ready = false

    fun reset(width: Int, height: Int) {
        ready = width > 0 && height > 0
        x = width / 2
        y = height / 2
    }

    fun sendAt(rx: Float, ry: Float, kind: Int, button: Int = 0, arg: Int = 0) {
        if (!ready) return
        x = rx.toInt()
        y = ry.toInt()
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
