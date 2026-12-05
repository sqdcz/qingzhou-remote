package com.qingzhou.remote.core

import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * 事件模型。Rust 侧发的是 JSON，这里只解析成 Kotlin 类型，不保留原始串。
 */
sealed class Event {
    data class Online(val server: String) : Event()
    data class Offline(val reason: String, val retry: Int) : Event()
    data class Ready(val rtt: Int, val observed: String) : Event()
    data class Connecting(val stage: String) : Event()
    data class Connected(val peer: String, val path: String, val w: Int, val h: Int) : Event()
    data class Failed(val reason: String) : Event()
    data class Ended(val reason: String) : Event()
    data class Stats(val fps: Float, val kbps: Int, val rtt: Int) : Event()
    data class LanDevice(val id: String, val name: String, val platform: String, val addr: String) : Event()
    data class Clipboard(val text: String) : Event()
    data class IncomingRejected(val from: String) : Event()
    data class FileBegin(val id: Long, val name: String, val total: Long, val dir: String) : Event()
    data class FileProgress(val id: Long, val name: String, val done: Long, val total: Long, val dir: String) : Event()
    data class FileDone(val id: Long, val name: String, val total: Long, val dir: String, val path: String) : Event()
    data class FileFailed(val id: Long, val reason: String) : Event()
}

/**
 * 核心的单例包装。
 *
 * 为什么不把句柄散在各个 Composable 里：Activity 重建（旋转、深色切换）时
 * Composable 会全部重组，但**连接不能断**。句柄必须活在一个比界面更久的地方，
 * 所以挂在 Application 作用域下的单例上。
 */
class Engine private constructor() {
    private var h: Long = 0
    var codecPreference: Int = 0
    private val main = Handler(Looper.getMainLooper())

    private val _events = MutableStateFlow<Event?>(null)
    val events: StateFlow<Event?> = _events

    private val _online = MutableStateFlow(false)
    val online: StateFlow<Boolean> = _online

    private val _inSession = MutableStateFlow(false)
    val inSession: StateFlow<Boolean> = _inSession

    private val _peer = MutableStateFlow("")
    val peer: StateFlow<String> = _peer

    private val _lanDevices = MutableStateFlow<List<Event.LanDevice>>(emptyList())
    val lanDevices: StateFlow<List<Event.LanDevice>> = _lanDevices

    private val _stats = MutableStateFlow(Triple(0f, 0, 0))
    val stats: StateFlow<Triple<Float, Int, Int>> = _stats

    private var poller: Thread? = null
    @Volatile private var running = false

    @Synchronized
    fun handle(): Long {
        if (h == 0L) h = NativeBridge.nativeCreate()
        return h
    }

    fun start(server: String, id: String, name: String) {
        // 允许空服务器：局域网发现与手动 IP 直连不依赖信令。
        NativeBridge.nativeSetCodecPref(handle(), codecPreference)
        NativeBridge.nativeStart(handle(), server, id, name)
        startPoller()
    }

    fun stop() {
        NativeBridge.nativeStop(handle())
        _online.value = false
        _inSession.value = false
        stopPoller()
    }

    fun connect(peerId: String, pwd: String): Long =
        NativeBridge.nativeConnect(handle(), peerId, pwd)

    fun disconnect() = NativeBridge.nativeDisconnect(handle())

    fun control(what: Int) = NativeBridge.nativeControl(handle(), what)

    /** 下发画质与目标帧率（被控端据此调编码参数与采集节奏） */
    fun videoPref(quality: Int, fps: Int) = NativeBridge.nativeVideoPref(handle(), quality, fps)

    fun setCodecPref(pref: Int) = NativeBridge.nativeSetCodecPref(handle(), pref)

    fun text(t: String) = NativeBridge.nativeText(handle(), t)

    fun clipboard(t: String) = NativeBridge.nativeClipboard(handle(), t)

    /** 接收文件的保存目录 */
    fun setDownloadDir(dir: String) = NativeBridge.nativeSetDownloadDir(handle(), dir)

    /** 发送文件（路径必须是 App 能直接读的普通文件） */
    fun sendFile(path: String): Long = NativeBridge.nativeSendFile(handle(), path)

    /** 副屏：x < 0 恢复整屏 */
    fun secondary(x: Int, y: Int, w: Int, h: Int) =
        NativeBridge.nativeSecondary(handle(), x, y, w, h)

    /** 直接给绘制层用：拿最新一帧，没新帧返回 null */
    fun takeFrame(): ByteArray? = NativeBridge.nativeTakeFrame(handle())

    /**
     * 事件轮询。
     *
     * 用独立线程而不是 Handler.postDelayed：轮询间隔只有 16ms，
     * 放在主线程消息队列里会被触摸事件插队，抖动很明显。
     */
    private fun startPoller() {
        if (running) return
        running = true
        poller = Thread({
            while (running) {
                val json = try {
                    NativeBridge.nativePoll(handle())
                } catch (t: Throwable) {
                    null
                }
                if (!json.isNullOrEmpty()) {
                    val list = Json.parseEvents(json)
                    if (list.isNotEmpty()) {
                        main.post { list.forEach(::apply) }
                    }
                }
                // 16ms 对事件够用；真正的画面帧不在这里取
                try {
                    Thread.sleep(16)
                } catch (_: InterruptedException) {
                    return@Thread
                }
            }
        }, "qz-poll").apply { isDaemon = true }
        poller?.start()
    }

    private fun stopPoller() {
        running = false
        poller?.interrupt()
        poller = null
    }

    private fun apply(e: Event) {
        _events.value = e
        when (e) {
            is Event.Online -> _online.value = true
            is Event.Offline -> {
                _online.value = false
                _inSession.value = false
            }
            is Event.Connected -> {
                _inSession.value = true
                _peer.value = e.peer
            }
            is Event.Ended, is Event.Failed -> {
                _inSession.value = false
            }
            is Event.Stats -> _stats.value = Triple(e.fps, e.kbps, e.rtt)
            is Event.LanDevice -> {
                val list = _lanDevices.value.filterNot { it.id == e.id || it.addr == e.addr }.toMutableList()
                list.add(e)
                _lanDevices.value = list
            }
            else -> {}
        }
    }

    companion object {
        val instance: Engine by lazy { Engine() }
    }
}
