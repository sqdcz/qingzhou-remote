package com.qingzhou.remote.ui

import android.media.MediaCodec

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
