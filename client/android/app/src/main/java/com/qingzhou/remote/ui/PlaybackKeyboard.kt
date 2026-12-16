package com.qingzhou.remote.ui

internal val playbackModifiers = listOf("Ctrl" to 0x11, "Alt" to 0x12, "Shift" to 0x10, "Win" to 0x5B)

internal val playbackKeyGroups = listOf(
    "功能键" to (1..12).map { "F$it" to 0x6F + it },
    "编辑与导航" to listOf(
        "Esc" to 0x1B, "Tab" to 0x09, "Enter" to 0x0D, "空格" to 0x20, "退格" to 0x08, "Del" to 0x2E,
        "←" to 0x25, "↑" to 0x26, "↓" to 0x28, "→" to 0x27, "Home" to 0x24, "End" to 0x23,
        "PgUp" to 0x21, "PgDn" to 0x22, "Ins" to 0x2D, "Caps" to 0x14, "菜单" to 0x5D,
        "PrtSc" to 0x2C, "ScrLk" to 0x91, "Pause" to 0x13,
    ),
    "数字与字母" to "1234567890QWERTYUIOPASDFGHJKLZXCVBNM".map { it.toString() to it.code },
    "符号" to listOf(
        "`" to 0xC0, "-" to 0xBD, "=" to 0xBB, "[" to 0xDB, "]" to 0xDD, "\\" to 0xDC,
        ";" to 0xBA, "'" to 0xDE, "," to 0xBC, "." to 0xBE, "/" to 0xBF,
    ),
    "数字小键盘" to (0..9).map { "Num$it" to 0x60 + it } + listOf(
        "Num" to 0x90, "÷" to 0x6F, "×" to 0x6A, "−" to 0x6D, "+" to 0x6B, "小数点" to 0x6E,
    ),
)

internal val playbackSpeeds = listOf(0.5f, 0.75f, 1f, 1.5f, 2f)
internal const val StandardSpeedIndex = 2
