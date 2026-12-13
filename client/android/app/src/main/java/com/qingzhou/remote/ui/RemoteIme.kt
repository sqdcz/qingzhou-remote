package com.qingzhou.remote.ui

import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo

/** The remote display itself is the editor. Only composing text stays on the phone. */
internal class RemoteIme(private val view: View, val keyboard: RemoteKeyboard) {
    constructor(view: View, binding: SessionBinding) : this(view, RemoteKeyboard(binding::key, binding::text))

    private var connection: Connection? = null

    fun connect(info: EditorInfo): BaseInputConnection {
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        info.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN
        info.initialSelStart = 0
        info.initialSelEnd = 0
        connection?.closeConnection()
        return Connection().also { connection = it }
    }

    private inner class Connection : BaseInputConnection(view, true) {
        private var open = true
        private var committing = false

        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            if (!open) return false
            committing = true
            try { super.commitText(text, newCursorPosition) } finally { committing = false }
            flush()
            return true
        }

        override fun finishComposingText(): Boolean {
            if (!open) return false
            super.finishComposingText()
            if (!committing) flush()
            return true
        }

        private fun flush() {
            val buffer = editable ?: return
            val text = buffer.toString()
            buffer.clear()
            keyboard.commit(text)
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            if (!open) return false
            if (!editable.isNullOrEmpty()) return super.deleteSurroundingText(beforeLength, afterLength)
            repeat(beforeLength.coerceIn(0, 256)) { keyboard.tap(0x08) }
            repeat(afterLength.coerceIn(0, 256)) { keyboard.tap(0x2E) }
            return true
        }

        override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean =
            if (editable.isNullOrEmpty()) deleteSurroundingText(beforeLength, afterLength)
            else super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)

        override fun performEditorAction(actionCode: Int): Boolean {
            if (!open) return false
            finishComposingText()
            keyboard.tap(0x0D)
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean = open && handle(event)

        override fun closeConnection() {
            open = false
            super.closeConnection()
        }
    }

    fun handle(event: KeyEvent) = keyboard.handle(event.keyCode, event.action)

    fun release() {
        connection?.closeConnection()
        connection = null
        keyboard.release()
    }
}
