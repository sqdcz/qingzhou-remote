package com.qingzhou.remote.ui

/** The same remote view can detach and reattach without Compose recreating it. */
internal class RendererLifecycle(private val resume: () -> Unit, private val pause: () -> Unit) {
    private var running = false
    private var released = false

    fun update(attached: Boolean, visible: Boolean) {
        val shouldRun = attached && visible && !released
        if (running == shouldRun) return
        running = shouldRun
        if (running) resume() else pause()
    }

    fun release() {
        released = true
        update(false, false)
    }
}
