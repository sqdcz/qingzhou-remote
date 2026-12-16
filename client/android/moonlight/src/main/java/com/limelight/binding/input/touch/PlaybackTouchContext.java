package com.limelight.binding.input.touch;

import com.limelight.nvstream.input.MouseButtonPacket;

/** Finger gestures for the embedded player. Coordinates are relative to the stream view. */
public final class PlaybackTouchContext implements TouchContext {
    public interface Output {
        int width();
        void position(int x, int y);
        void move(short dx, short dy);
        void button(byte button, boolean down);
        void scroll(short amount);
    }

    private static final int HOLD_MS = 420;
    private final int index;
    private final Output output;
    private final int slop;
    private final boolean trackpad;
    private final int streamWidth;
    private final float speed;
    private int viewWidth;
    private int startX, startY, sentX, sentY;
    private long startTime;
    private boolean active, moved, dragging;

    public PlaybackTouchContext(int index, Output output, int slop, boolean trackpad, int streamWidth, float speed) {
        this.index = index;
        this.output = output;
        this.slop = slop;
        this.trackpad = trackpad;
        this.streamWidth = streamWidth;
        this.speed = speed;
    }

    @Override public int getActionIndex() { return index; }
    @Override public boolean isCancelled() { return !active; }

    @Override public void setPointerCount(int count) {
        // A second finger takes over scrolling. Never turn the remaining finger into a click.
        if (count != index + 1) cancelTouch();
    }

    @Override public boolean touchDownEvent(int x, int y, long time, boolean newFinger) {
        cancelTouch();
        if (!newFinger) return true;
        viewWidth = Math.max(1, output.width());
        active = true;
        moved = false;
        startX = x;
        startY = y;
        sentX = sentY = 0;
        startTime = time;
        if (index == 0 && !trackpad) output.position(x, y);
        return true;
    }

    @Override public boolean touchMoveEvent(int x, int y, long time) {
        if (!active) return true;
        int dx = x - startX, dy = y - startY;
        if (!moved) {
            if (Math.hypot(dx, dy) <= slop) return true;
            moved = true;
            if (index == 0 && (!trackpad || time - startTime >= HOLD_MS)) {
                dragging = true;
                output.button(MouseButtonPacket.BUTTON_LEFT, true);
            }
        }
        if (index == 1) {
            if (dy != sentY) output.scroll((short) ((dy - sentY) * 3));
            sentY = dy;
        } else if (trackpad) {
            // Match RemoteDrag. Round the cumulative displacement so small moves are never lost.
            float gain = Math.max(0.5f, Math.min(6f, (float) streamWidth / viewWidth)) * 0.9f * speed;
            int targetX = Math.round(dx * gain), targetY = Math.round(dy * gain);
            if (targetX != sentX || targetY != sentY) {
                output.move(delta(targetX - sentX), delta(targetY - sentY));
                sentX = targetX;
                sentY = targetY;
            }
        } else {
            output.position(x, y);
        }
        return true;
    }

    private static short delta(int value) {
        return (short) Math.max(Short.MIN_VALUE, Math.min(Short.MAX_VALUE, value));
    }

    @Override public void touchUpEvent(int x, int y, long time) {
        if (!active) return;
        touchMoveEvent(x, y, time);
        if (!moved) {
            byte button = index == 1 || time - startTime >= HOLD_MS ?
                    MouseButtonPacket.BUTTON_RIGHT : MouseButtonPacket.BUTTON_LEFT;
            output.button(button, true);
            output.button(button, false);
        }
        cancelTouch();
    }

    @Override public void cancelTouch() {
        if (dragging) output.button(MouseButtonPacket.BUTTON_LEFT, false);
        dragging = active = false;
    }
}
