package com.qingzhou.remote.ui

import android.media.MediaCodec

/** Allow a skipped vsync to catch up while leaving time for other UI work. */
internal inline fun pullAvailableFrames(nowNs: () -> Long, pull: () -> Boolean): Int {
    val started = nowNs()
    var count = 0
    while (count < 3 && (count == 0 || nowNs() - started < 2_000_000L) && pull()) {
        count++
    }
    return count
}

internal inline fun drainDecoderOutput(
    initialWaitUs: Long,
    dequeue: (Long) -> Int,
    render: (Int) -> Unit,
) {
    var waitUs = initialWaitUs
    while (true) {
        val index = dequeue(waitUs)
        waitUs = 0
        when {
            index >= 0 -> render(index)
            index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> continue
            index == MediaCodec.INFO_OUTPUT_BUFFERS_CHANGED -> continue
            else -> return
        }
    }
}
