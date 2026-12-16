package com.qingzhou.remote.ui

import com.limelight.binding.input.touch.PlaybackTouchContext
import org.junit.Assert.assertEquals
import org.junit.Test

class PlaybackKeyboardTest {
    @Test fun pcLayoutAndChordsUseWindowsVirtualKeys() {
        val rows = playbackKeyGroups.flatMap { it.second }
        val keys = rows.toMap()
        assertEquals(rows.size, keys.size)
        assertEquals((0x70..0x7B).toList(), (1..12).map { keys["F$it"] })
        assertEquals(0x2E, keys["Del"])
        assertEquals(0xBE, keys["."])
        assertEquals(0x60, keys["Num0"])
        val events = mutableListOf<Int>()
        val text = mutableListOf<String>()
        val keyboard = RemoteKeyboard({ key, down -> events += if (down) key else -key }, { text += it })
        keyboard.modifiers = setOf(0x11, 0x10)
        keyboard.tap(keys.getValue("F12"))
        assertEquals(listOf(0x11, 0x10, 0x7B, -0x7B, -0x10, -0x11), events)
        keyboard.modifiers = emptySet()
        keyboard.commit("轻舟输入测试")
        assertEquals(listOf("轻舟输入测试"), text)
    }

    private class Pointer : PlaybackTouchContext.Output {
        val buttons = mutableListOf<Int>()
        val positions = mutableListOf<Pair<Int, Int>>()
        var moved = 0
        var scroll = 0
        override fun width() = 1000
        override fun position(x: Int, y: Int) { positions += x to y }
        override fun move(dx: Short, dy: Short) { moved += dx }
        override fun button(button: Byte, down: Boolean) { buttons += if (down) button.toInt() else -button }
        override fun scroll(amount: Short) { scroll += amount }
        fun context(speed: Float = 1f, pad: Boolean = true, index: Int = 0) =
            PlaybackTouchContext(index, this, 5, pad, 2000, speed)
    }

    @Test fun speedTiersScaleRelativeMotionWithoutLosingFractionalEvents() {
        assertEquals(1f, playbackSpeeds[StandardSpeedIndex])
        val distances = playbackSpeeds.map { speed ->
            val pointer = Pointer()
            val pad = pointer.context(speed)
            pad.touchDownEvent(0, 0, 0, true)
            for (x in 1..100) pad.touchMoveEvent(x, 0, x.toLong())
            pad.touchUpEvent(100, 0, 110)
            assertEquals(emptyList<Int>(), pointer.buttons)
            pointer.moved
        }
        assertEquals(listOf(90, 135, 180, 270, 360), distances)
    }

    @Test fun longPressIsRightClickAndDragCancelReleasesOnce() {
        val pointer = Pointer()
        val pad = pointer.context()
        pad.touchDownEvent(0, 0, 0, true)
        pad.touchUpEvent(0, 0, 419)
        pad.touchDownEvent(0, 0, 500, true)
        pad.touchUpEvent(0, 0, 920)
        pad.touchDownEvent(0, 0, 1000, true)
        pad.touchMoveEvent(30, 20, 1420)
        pad.cancelTouch()
        pad.cancelTouch()
        pad.touchUpEvent(30, 20, 1500)
        assertEquals(listOf(1, -1, 3, -3, 1, -1), pointer.buttons)
    }

    @Test fun directTouchIgnoresGainAndSecondFingerScrollCancelsDrag() {
        val pointer = Pointer()
        val primary = pointer.context(speed = 2f, pad = false)
        val second = pointer.context(index = 1)
        primary.touchDownEvent(10, 20, 0, true)
        primary.touchMoveEvent(20, 40, 30)
        primary.setPointerCount(2)
        second.touchDownEvent(40, 40, 50, true)
        second.touchUpEvent(40, 70, 80)
        primary.touchUpEvent(20, 40, 100)
        assertEquals(listOf(10 to 20, 20 to 40), pointer.positions)
        assertEquals(listOf(1, -1), pointer.buttons)
        assertEquals(90, pointer.scroll)
        assertEquals(0, pointer.moved)
    }
}
