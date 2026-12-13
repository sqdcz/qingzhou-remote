package com.qingzhou.remote.ui

import com.qingzhou.remote.core.NativeBridge

internal enum class PlaybackShortcut(
    private val command: Int,
    val label: String,
    val keys: String,
    private vararg val chord: Int,
) {
    Copy(0, "复制", "Ctrl+C", 0x11, 0x43),
    Paste(1, "粘贴", "Ctrl+V", 0x11, 0x56),
    Cut(2, "剪切", "Ctrl+X", 0x11, 0x58),
    Undo(3, "撤销", "Ctrl+Z", 0x11, 0x5A),
    SelectAll(4, "全选", "Ctrl+A", 0x11, 0x41),
    SwitchWindow(5, "切换窗口", "Alt+Tab", 0x12, 0x09),
    ShowDesktop(6, "显示桌面", "Win+D", 0x5B, 0x44),
    OpenFiles(7, "文件资源管理器", "Win+E", 0x5B, 0x45),
    TaskManager(8, "任务管理器", "Ctrl+Shift+Esc", 0x11, 0x10, 0x1B);

    fun send(keyboard: RemoteKeyboard) {
        val sequence = try {
            NativeBridge.nativeShortcutKeys(command)
        } catch (_: UnsatisfiedLinkError) {
            null
        }
        keyboard.shortcut(sequence ?: (chord + chord.reversed().map { -it }.toIntArray()))
    }
}
