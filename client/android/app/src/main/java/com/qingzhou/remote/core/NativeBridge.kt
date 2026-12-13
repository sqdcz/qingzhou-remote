package com.qingzhou.remote.core

/**
 * Rust 核心的 JNI 入口。
 *
 * 所有函数都是**非阻塞**的：它们在 UI 线程上被调用，最坏情况是几微秒。
 * 网络动作全在 Rust 侧的后台线程里，这里只负责收发。
 *
 * 约定：出错不抛异常，返回 0/null，具体原因从 [poll] 的事件里读。
 */
object NativeBridge {
    init {
        System.loadLibrary("qz_android_core")
    }

    /** 创建核心实例，返回句柄（0 表示失败） */
    external fun nativeCreate(): Long

    external fun nativeDestroy(h: Long)

    /** Current nine-digit ID and Ed25519 public key only. */
    external fun nativeDeviceRegistration(h: Long): String

    /** 连接服务器并保持在线。返回 false 表示参数不合法 */
    external fun nativeStart(h: Long, server: String, id: String, name: String, filesDir: String, signingSeed: ByteArray): Boolean

    /** 工作线程调用，探测指定 Sunshine 主机或选择同一主机的可达地址。 */
    external fun nativeSunshineProbe(host: String): String
    external fun nativeSunshineDirect(hostsJson: String, policy: String, identity: String): String

    external fun nativeImportProfile(text: String): String
    external fun nativeSetRoutePolicy(h: Long, lockedSignal: String, forcedRelay: String, automatic: Boolean)
    external fun nativeRouteDiagnostics(h: Long): String

    external fun nativeStop(h: Long)

    /** 发起连接，返回会话号（0 = 没发出去） */
    external fun nativeConnect(h: Long, peer: String, pwd: String): Long

    /** 工作线程调用，等待远端确认。空串表示已就绪。 */
    external fun nativeStartSunshineStream(h: Long): String

    /** Blocking. Wait for the approved host to authorize this app-mediated pairing request. */
    external fun nativeRequestStreamPairing(h: Long): String
    external fun nativeSupportsStreamPairing(h: Long): Boolean
    external fun nativeCancelStreamPairing(h: Long, token: String)

    external fun nativeDisconnect(h: Long)

    /** 取事件，JSON 数组字符串；null 表示没有新事件 */
    external fun nativePoll(h: Long): String?

    /** 取最新一帧（33 字节头 + JPEG），null 表示没有新帧 */
    external fun nativeTakeFrame(h: Long): ByteArray?

    external fun nativeCursorAfter(h: Long, sequence: Long): ByteArray?

    /** action: 0=移动 1=按下 2=抬起 3=滚动；button: 0=左 1=右 2=中 */
    external fun nativePointer(h: Long, x: Int, y: Int, action: Int, button: Int, arg: Int)

    external fun nativeKey(h: Long, code: Int, down: Boolean)

    external fun nativeText(h: Long, text: String)

    /** Toolbar shortcut. Positive virtual keys press and negative virtual keys release. */
    external fun nativeShortcutKeys(command: Int): IntArray?

    /** 0=关键帧 1=断开 2=隐私开 3=隐私关 */
    external fun nativeControl(h: Long, what: Int)

    /** 画面偏好：画质 0/1/2、目标帧率 10~60 */
    external fun nativeVideoPref(h: Long, quality: Int, fps: Int)

    external fun nativeVideoMode(h: Long, mode: Int)

    external fun nativeVideoCustom(h: Long, edge: Int, kbps: Int, fps: Int)

    /** 编码偏好：0=自动，1=H.264，2=JPEG */
    external fun nativeSetCodecPref(h: Long, pref: Int)

    external fun nativeClipboard(h: Long, text: String)

    /** 设置接收文件的保存目录 */
    external fun nativeSetDownloadDir(handle: Long, dir: String)

    /** 发送文件，返回文件 id（0 = 没发出去） */
    external fun nativeSendFile(handle: Long, path: String): Long

    /** 副屏：把远端一块矩形作为独立屏投送；x < 0 表示恢复整屏 */
    external fun nativeSecondary(handle: Long, x: Int, y: Int, w: Int, height: Int)

    /** "fps,kbps,rtt,seconds,sent,recv" */
    external fun nativeStats(h: Long): String?
}
