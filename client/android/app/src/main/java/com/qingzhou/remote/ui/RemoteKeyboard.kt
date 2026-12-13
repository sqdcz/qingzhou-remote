package com.qingzhou.remote.ui

import android.view.KeyEvent

internal class RemoteKeyboard(private val key: (Int, Boolean) -> Unit, private val sendText: (String) -> Unit) {
    private val physical = mutableSetOf<Int>()
    var modifiers: Set<Int> = emptySet()

    fun commit(text: String) {
        if (text.isEmpty()) return
        val ch = text.singleOrNull()
        when {
            ch == '\n' -> tap(0x0D)
            modifiers.isNotEmpty() && ch != null && ch.uppercaseChar() in 'A'..'Z' -> tap(ch.uppercaseChar().code)
            else -> sendText(text)
        }
    }

    fun tap(code: Int) {
        val chord = modifiers.filter { it != code && it !in physical }
        chord.forEach { key(it, true) }
        key(code, true)
        key(code, false)
        chord.asReversed().forEach { key(it, false) }
    }

    fun shortcut(sequence: IntArray) {
        sequence.forEach { event ->
            val code = kotlin.math.abs(event)
            if (code != 0 && code !in physical) key(code, event > 0)
        }
    }

    fun handle(keyCode: Int, action: Int): Boolean {
        val code = when (val key = keyCode) {
            in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> 0x41 + key - KeyEvent.KEYCODE_A
            in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 -> 0x30 + key - KeyEvent.KEYCODE_0
            in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> 0x70 + key - KeyEvent.KEYCODE_F1
            KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT -> 0x11
            KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT -> 0x10
            KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT -> 0x12
            KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT -> 0x5B
            KeyEvent.KEYCODE_TAB -> 0x09
            KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> 0x0D
            KeyEvent.KEYCODE_ESCAPE -> 0x1B
            KeyEvent.KEYCODE_DEL -> 0x08
            KeyEvent.KEYCODE_FORWARD_DEL -> 0x2E
            KeyEvent.KEYCODE_MOVE_HOME -> 0x24
            KeyEvent.KEYCODE_MOVE_END -> 0x23
            KeyEvent.KEYCODE_PAGE_UP -> 0x21
            KeyEvent.KEYCODE_PAGE_DOWN -> 0x22
            KeyEvent.KEYCODE_INSERT -> 0x2D
            KeyEvent.KEYCODE_DPAD_LEFT -> 0x25
            KeyEvent.KEYCODE_DPAD_UP -> 0x26
            KeyEvent.KEYCODE_DPAD_RIGHT -> 0x27
            KeyEvent.KEYCODE_DPAD_DOWN -> 0x28
            KeyEvent.KEYCODE_SPACE -> 0x20
            KeyEvent.KEYCODE_COMMA -> 0xBC
            KeyEvent.KEYCODE_PERIOD -> 0xBE
            KeyEvent.KEYCODE_SLASH -> 0xBF
            KeyEvent.KEYCODE_SEMICOLON -> 0xBA
            KeyEvent.KEYCODE_APOSTROPHE -> 0xDE
            KeyEvent.KEYCODE_MINUS -> 0xBD
            KeyEvent.KEYCODE_EQUALS -> 0xBB
            KeyEvent.KEYCODE_LEFT_BRACKET -> 0xDB
            KeyEvent.KEYCODE_RIGHT_BRACKET -> 0xDD
            KeyEvent.KEYCODE_BACKSLASH -> 0xDC
            KeyEvent.KEYCODE_GRAVE -> 0xC0
            else -> return false
        }
        when (action) {
            KeyEvent.ACTION_DOWN -> { physical.add(code); key(code, true) }
            KeyEvent.ACTION_UP -> if (physical.remove(code)) key(code, false)
            else -> return false
        }
        return true
    }

    fun release() {
        physical.forEach { key(it, false) }
        physical.clear()
    }
}
