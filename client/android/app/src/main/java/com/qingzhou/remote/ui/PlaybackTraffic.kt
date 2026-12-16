package com.qingzhou.remote.ui

import android.net.TrafficStats
import android.os.Process
import android.os.SystemClock
import com.qingzhou.remote.core.Engine
import com.qingzhou.remote.core.NativeBridge
import java.util.Locale

// Game invokes the sampler on the main thread only. Never retain a raw JNI pointer.
private var channelSession: Long? = null
private var meter = PlaybackMeter()

internal fun selectPlaybackTraffic(bridge: Boolean) {
    channelSession = if (bridge) Engine.instance.sessionId.value else null
}

internal fun beginPlaybackTraffic() {
    meter = PlaybackMeter()
    playbackTrafficLabel()
}

internal fun playbackTrafficLabel(): String? {
    val channel = channelSession
    val now = SystemClock.elapsedRealtime()
    if (channel == null) {
        val uid = Process.myUid()
        val up = TrafficStats.getUidTxBytes(uid)
        val down = TrafficStats.getUidRxBytes(uid)
        return meter.sample(now, up, down, null, "本应用")
    }
    val engine = Engine.instance
    if (!engine.inSession.value || channel != engine.sessionId.value) return null
    val fields = NativeBridge.nativeStats(engine.handle())?.split(',') ?: return null
    if (fields.size != 6) return null
    return meter.sample(now, fields[4].toLongOrNull() ?: return null,
        fields[5].toLongOrNull() ?: return null, fields[2].toIntOrNull(), "轻舟通道")
}

internal class PlaybackMeter {
    private var firstSent = -1L
    private var firstReceived = -1L
    private var sent = 0L
    private var received = 0L
    private var at = 0L
    private var rates = "测速中…"

    fun sample(now: Long, up: Long, down: Long, rtt: Int?, scope: String): String? {
        if (up < 0 || down < 0) return null
        if (firstSent < 0 || up < sent || down < received || now < at) {
            firstSent = up
            firstReceived = down
            sent = up
            received = down
            at = now
            rates = "测速中…"
        } else if (now - at >= 500) {
            val scale = 1000.0 / (now - at)
            rates = "↓ ${bytes((down - received) * scale)}/s  ↑ ${bytes((up - sent) * scale)}/s"
            sent = up
            received = down
            at = now
        }
        val latency = if (rtt != null && rtt > 0) " · $rtt ms" else ""
        val total = (up - firstSent).toDouble() + (down - firstReceived)
        return "$rates\n$scope ${bytes(total)}$latency"
    }

    private fun bytes(n: Double): String = when {
        n >= 1073741824 -> String.format(Locale.ROOT, "%.2f GB", n / 1073741824)
        n >= 1048576 -> String.format(Locale.ROOT, "%.1f MB", n / 1048576)
        n >= 1024 -> String.format(Locale.ROOT, "%.0f KB", n / 1024)
        else -> "${n.toLong()} B"
    }
}
