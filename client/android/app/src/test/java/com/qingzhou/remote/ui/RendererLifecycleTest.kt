package com.qingzhou.remote.ui

import android.view.KeyEvent
import org.junit.Assert.assertEquals
import org.junit.Test

class RendererLifecycleTest {
    @Test fun switchAppsAndReattachReleaseInputAndRestartRendering() {
        val keys = mutableListOf<Pair<Int, Boolean>>()
        val keyboard = RemoteKeyboard({ key, down -> keys += key to down }, {})
        val transitions = mutableListOf<String>()
        val rendering = RendererLifecycle(
            resume = { transitions += "start" },
            pause = { keyboard.release(); transitions += "stop" },
        )
        rendering.update(false, true)
        rendering.update(true, true)
        keyboard.handle(KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.ACTION_DOWN)
        rendering.update(true, false)
        rendering.update(false, false)
        rendering.update(true, false)
        rendering.update(true, true)
        rendering.update(true, true)
        keyboard.handle(KeyEvent.KEYCODE_A, KeyEvent.ACTION_DOWN)
        keyboard.handle(KeyEvent.KEYCODE_A, KeyEvent.ACTION_UP)
        rendering.release()
        rendering.update(true, true)
        assertEquals(listOf("start", "stop", "start", "stop"), transitions)
        assertEquals(listOf(17 to true, 17 to false, 65 to true, 65 to false), keys)
    }
}
