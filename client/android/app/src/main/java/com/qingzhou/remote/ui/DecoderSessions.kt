package com.qingzhou.remote.ui

import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** UI-thread controller. Each decoder run owns its frame queue and dimensions. */
internal class DecoderSessions {
    class Run(val width: Int, val height: Int) {
        @Volatile var active = true
            internal set
        private val frames = ArrayBlockingQueue<ByteArray>(16)

        internal fun hasCapacity() = frames.remainingCapacity() > 0

        internal fun offer(frame: ByteArray) { frames.add(frame) }

        fun nextFrame(): ByteArray? = frames.poll(16, TimeUnit.MILLISECONDS)

        fun hasQueuedInput() = frames.isNotEmpty()
    }

    // Teardown, surface release and subsequent opens execute in submission order.
    // The idle worker expires even if the view is discarded without another start.
    private val worker = ThreadPoolExecutor(0, 1, 1L, TimeUnit.SECONDS,
        LinkedBlockingQueue<Runnable>(), { job -> Thread(job, "qz-h264-surface") })
    private var run: Run? = null
    private var decode: ((Run) -> Unit)? = null

    fun start(width: Int, height: Int) {
        if (width <= 0 || height <= 0) return
        val current = run
        if (current?.width == width && current.height == height) return
        stop()
        val next = Run(width, height)
        run = next
        schedule(next)
    }

    fun hasCapacity() = run?.hasCapacity() == true

    fun submit(frame: ByteArray) { run?.offer(frame) }

    fun stop() {
        run?.active = false
        run = null
    }

    fun attach(decode: (Run) -> Unit) {
        this.decode = decode
        run?.let(::schedule)
    }

    fun detach(release: () -> Unit) {
        val previous = run
        stop()
        decode = null
        worker.execute(release)
        // Collect incoming frames while waiting for the next surface.
        if (previous != null) start(previous.width, previous.height)
    }

    private fun schedule(next: Run) {
        val consume = decode ?: return
        worker.execute { if (next.active) consume(next) }
    }
}
