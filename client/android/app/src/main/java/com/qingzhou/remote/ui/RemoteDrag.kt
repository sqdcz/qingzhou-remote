package com.qingzhou.remote.ui

import kotlin.math.hypot

/** Single-finger gestures operate in displayed frame pixels for both decoders. */
internal class RemoteDrag(private val pointer: RemotePointerPosition, private val slop: Float) {
    private var active = false
    private var relative = false
    private var moved = false
    private var pressed = false
    private var downTime = 0L
    private var originX = 0f
    private var originY = 0f
    private var remoteX = 0f
    private var remoteY = 0f

    fun down(x: Float, y: Float, rx: Float, ry: Float, time: Long, touchpad: Boolean) {
        cancel()
        active = true
        relative = touchpad
        moved = false
        originX = x
        originY = y
        remoteX = if (touchpad) pointer.x.toFloat() else rx
        remoteY = if (touchpad) pointer.y.toFloat() else ry
        downTime = time
        if (!touchpad) pointer.sendAt(rx, ry, 0)
    }

    fun move(x: Float, y: Float, rx: Float, ry: Float, gain: Float, time: Long) {
        if (!active) return
        val dx = x - originX
        val dy = y - originY
        if (!moved) {
            if (hypot(dx, dy) <= slop) return
            moved = true
            if (!relative || time - downTime >= 420L) {
                pointer.sendAt(remoteX, remoteY, 1)
                pressed = true
            }
        }
        if (relative) pointer.sendAt(remoteX + dx * gain, remoteY + dy * gain, 0)
        else pointer.sendAt(rx, ry, 0)
    }

    fun up(time: Long) {
        if (active && !moved) pointer.clickButton(if (time - downTime >= 420L) 1 else 0)
        cancel()
    }

    fun cancel() {
        if (pressed) pointer.sendAt(pointer.x.toFloat(), pointer.y.toFloat(), 2)
        pressed = false
        active = false
    }
}
