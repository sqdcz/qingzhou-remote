package com.qingzhou.remote.core

import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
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
    data class Failed(val reason: String, val routeStage: String? = null) : Event()
    data class Ended(val reason: String) : Event()
    data class Stats(val fps: Float?, val kbps: Int?, val rtt: Int?, val w: Int, val h: Int) : Event()
    data class LanDevice(val id: String, val name: String, val platform: String, val addr: String) : Event()
    data class Permissions(val grants: Map<String, Boolean>) : Event()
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

    private val _events = MutableSharedFlow<Event>(extraBufferCapacity = 128, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val events: SharedFlow<Event> = _events

    private val _online = MutableStateFlow(false)
    val online: StateFlow<Boolean> = _online
    private val _onlineServer = MutableStateFlow("")
    val onlineServer: StateFlow<String> = _onlineServer

    private val _inSession = MutableStateFlow(false)
    val inSession: StateFlow<Boolean> = _inSession

    private val _peer = MutableStateFlow("")
    val peer: StateFlow<String> = _peer

    private val _lanDevices = MutableStateFlow<List<Event.LanDevice>>(emptyList())
    val lanDevices: StateFlow<List<Event.LanDevice>> = _lanDevices
    private val lanDiscoveries = LanDiscoveries()
    private val expireLanDevices = Runnable { refreshLanDevices() }

    internal fun refreshLanDevices() {
        val now = SystemClock.elapsedRealtime()
        _lanDevices.value = lanDiscoveries.current(now)
        main.removeCallbacks(expireLanDevices)
        lanDiscoveries.nextExpiry()?.let { expiry -> main.postDelayed(expireLanDevices, expiry - now) }
    }

    private val _permissions = MutableStateFlow<Map<String, Boolean>?>(null)
    val permissions: StateFlow<Map<String, Boolean>?> = _permissions

    private val _stats = MutableStateFlow<Event.Stats?>(null)
    val stats: StateFlow<Event.Stats?> = _stats

    private val _sessionId = MutableStateFlow(0L)
    val sessionId: StateFlow<Long> = _sessionId

    private data class Registration(val server: String, val id: String, val name: String, val filesDir: String, val noBackupDir: String, val lockedSignal: String, val forcedRelay: String, val automatic: Boolean)
    private val worker = Handler(HandlerThread("qz-engine").apply { start() }.looper)
    // Only the worker changes the native registration or polls it.
    // Posted events are delivered only for the same registration generation.
    @Volatile private var generation = 0L
    @Volatile private var requestedAttempt = 0L
    private var workerAttempt = 0L
    private var registration: Registration? = null
    @Volatile private var desired: Registration? = null
    private val _startedServer = MutableStateFlow<String?>(null)
    val startedServer: StateFlow<String?> = _startedServer

    @Synchronized
    fun handle(): Long {
        if (h == 0L) h = NativeBridge.nativeCreate()
        return h
    }

    // Both callers (Activity and foreground service) request registration on main.
    fun start(server: String, id: String, name: String, filesDir: String, noBackupDir: String, lockedSignal: String = "", forcedRelay: String = "", automatic: Boolean = true) {
        NativeBridge.nativeSetCodecPref(handle(), codecPreference)
        val requested = Registration(server, id, name, filesDir, noBackupDir, lockedSignal, forcedRelay, automatic)
        if (desired == requested) return
        desired = requested
        lanDiscoveries.clear()
        refreshLanDevices()
        _startedServer.value = null
        worker.removeCallbacks(reconfigure)
        worker.post(reconfigure)
    }

    private val reconfigure = Runnable {
        val requested = desired ?: return@Runnable
        if (registration != requested) {
            if (registration != null) stopRegistration()
            NativeBridge.nativeSetRoutePolicy(handle(), requested.lockedSignal, requested.forcedRelay, requested.automatic)
            val seed = deviceSigningSeed(requested.noBackupDir)
            try {
                NativeBridge.nativeStart(handle(), requested.server, requested.id, requested.name, requested.filesDir, seed)
            } finally {
                seed.fill(0)
            }
            registration = requested
            poll.run()
        }
        main.post { if (desired == requested) _startedServer.value = requested.server }
    }

    // Only the engine worker touches this file. Device identity is excluded from OS backups.
    private fun deviceSigningSeed(directory: String): ByteArray {
        val file = android.util.AtomicFile(java.io.File(directory, "device-signing-key"))
        return try {
            try {
                file.readFully().takeIf { it.size == 32 } ?: byteArrayOf()
            } catch (_: java.io.FileNotFoundException) {
                val seed = ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }
                val output = file.startWrite()
                try {
                    output.write(seed)
                    file.finishWrite(output)
                } catch (error: java.io.IOException) {
                    file.failWrite(output)
                    throw error
                }
                seed
            }
        } catch (_: java.io.IOException) {
            // The host can still authorize this session manually.
            byteArrayOf()
        }
    }

    private fun stopRegistration() {
        generation++
        worker.removeCallbacks(poll)
        NativeBridge.nativeStop(handle())
        registration = null
        _permissions.value = null
        _stats.value = null
        _online.value = false
        _inSession.value = false
    }

    var connectionTarget = ""
        private set

    fun connect(peerId: String, pwd: String) {
        connectionTarget = peerId
        val attempt = ++requestedAttempt
        worker.post {
            if (attempt != requestedAttempt) return@post
            workerAttempt = attempt
            NativeBridge.nativeConnect(handle(), peerId, pwd)
        }
    }

    fun disconnect() {
        val attempt = ++requestedAttempt
        worker.post {
            workerAttempt = attempt
            NativeBridge.nativeDisconnect(handle())
        }
    }

    fun control(what: Int) = NativeBridge.nativeControl(handle(), what)

    /** 下发画质与目标帧率（被控端据此调编码参数与采集节奏） */
    fun videoPref(quality: Int, fps: Int) = NativeBridge.nativeVideoPref(handle(), quality, fps)

    fun videoMode(mode: Int) = NativeBridge.nativeVideoMode(handle(), mode)

    fun videoCustom(edge: Int, kbps: Int, fps: Int) = NativeBridge.nativeVideoCustom(handle(), edge, kbps, fps)

    fun key(code: Int, down: Boolean) = NativeBridge.nativeKey(handle(), code, down)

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
     * 同一个后台 Handler 负责注册和轮询，避免切换服务器时两者重叠。
     */
    private val poll = object : Runnable {
        override fun run() {
            val token = generation
            val source = registration
            val attempt = workerAttempt
            val json = runCatching { NativeBridge.nativePoll(handle()) }.getOrNull()
            if (!json.isNullOrEmpty()) {
                val list = Json.parseEvents(json).map { event ->
                    if (event is Event.Failed) {
                        // Capture on the polling worker before another connection attempt can change the report.
                        val stage = runCatching {
                            Json.routeFailureStage(NativeBridge.nativeRouteDiagnostics(handle()))
                        }.getOrNull()
                        event.copy(routeStage = stage)
                    } else event
                }
                if (list.isNotEmpty()) main.post {
                    if (token == generation && source == desired) list.forEach { event ->
                        val registrationEvent = event is Event.Online || event is Event.Offline ||
                            event is Event.Ready || event is Event.LanDevice || event is Event.IncomingRejected
                        if (registrationEvent || attempt == requestedAttempt) apply(event)
                    }
                }
            }
            worker.postDelayed(this, 16)
        }
    }

    private fun apply(e: Event) {
        when (e) {
            is Event.Online -> {
                _onlineServer.value = e.server
                _online.value = true
            }
            is Event.Offline -> _online.value = false
            is Event.Connecting -> if (e.stage == "原会话恢复") {
                // Keep the foreground service alive while replacing the transport.
                _permissions.value = null
            }
            is Event.Connected -> {
                _sessionId.value++
                _permissions.value = null
                _stats.value = null
                _inSession.value = true
                _peer.value = e.peer
            }
            is Event.Ended, is Event.Failed -> {
                _peer.value = ""
                _permissions.value = null
                _stats.value = null
                _inSession.value = false
            }
            is Event.Permissions -> if (_inSession.value) _permissions.value = e.grants
            is Event.Stats -> if (_inSession.value) _stats.value = e
            is Event.LanDevice -> {
                lanDiscoveries.observe(e, SystemClock.elapsedRealtime())
                refreshLanDevices()
            }
            else -> {}
        }
        _events.tryEmit(e)
    }

    companion object {
        val instance: Engine by lazy { Engine() }
    }
}
