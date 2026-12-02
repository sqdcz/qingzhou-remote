#!/usr/bin/env python3
"""在 X11 上合成鼠标/键盘事件并强制刷新（用于 Xvfb 下的 Flutter 客户端）。

为什么需要它：Xvfb 没有硬件光标，Flutter 的 GTK 后端会捕获指针，
只靠 xdotool 的 motion 事件不足以让 Flutter 命中控件，需要 XTest 注入。

用法:
  xclick.py :99 click X Y
  xclick.py :99 type TEXT
  xclick.py :99 key Return
  xclick.py :99 nudge WINDOW_ID
"""
import ctypes
import ctypes.util
import sys
import time

xlib = ctypes.CDLL(ctypes.util.find_library("X11"))
xtst = ctypes.CDLL(ctypes.util.find_library("Xtst") or "libXtst.so.6")

Display = ctypes.c_void_p

xlib.XOpenDisplay.restype = Display
xlib.XOpenDisplay.argtypes = [ctypes.c_char_p]
xlib.XFlush.argtypes = [Display]
xlib.XSync.argtypes = [Display, ctypes.c_int]
xlib.XCloseDisplay.argtypes = [Display]
xlib.XDefaultRootWindow.restype = ctypes.c_ulong
xlib.XDefaultRootWindow.argtypes = [Display]
xlib.XWarpPointer.argtypes = [
    Display, ctypes.c_ulong, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
    ctypes.c_uint, ctypes.c_uint, ctypes.c_int, ctypes.c_int,
]
xlib.XUngrabPointer.argtypes = [Display, ctypes.c_ulong]
xlib.XMoveWindow.argtypes = [Display, ctypes.c_ulong, ctypes.c_int, ctypes.c_int]
xlib.XStringToKeysym.restype = ctypes.c_ulong
xlib.XStringToKeysym.argtypes = [ctypes.c_char_p]
xlib.XKeysymToKeycode.restype = ctypes.c_ubyte
xlib.XKeysymToKeycode.argtypes = [Display, ctypes.c_ulong]

xtst.XTestFakeMotionEvent.argtypes = [
    Display, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong,
]
xtst.XTestFakeButtonEvent.argtypes = [
    Display, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong,
]
xtst.XTestFakeKeyEvent.argtypes = [
    Display, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong,
]


def flush(d, pause=0.15):
    xlib.XFlush(d)
    xlib.XSync(d, 0)
    time.sleep(pause)


def keycode(d, name):
    ks = xlib.XStringToKeysym(name.encode())
    if ks == 0:
        raise SystemExit(f"no keysym for {name}")
    return xlib.XKeysymToKeycode(d, ks)


def main():
    disp = (sys.argv[1] if len(sys.argv) > 1 else ":99").encode()
    action = sys.argv[2]
    d = xlib.XOpenDisplay(disp)
    if not d:
        raise SystemExit(f"cannot open display {disp}")
    root = xlib.XDefaultRootWindow(d)

    if action == "click":
        x, y = int(sys.argv[3]), int(sys.argv[4])
        xlib.XWarpPointer(d, 0, root, 0, 0, 0, 0, x, y)
        flush(d, 0.2)
        xtst.XTestFakeMotionEvent(d, -1, x, y, 0)
        flush(d, 0.2)
        xtst.XTestFakeButtonEvent(d, 1, 1, 0)
        flush(d, 0.15)
        xtst.XTestFakeButtonEvent(d, 1, 0, 0)
        flush(d, 0.2)
        xlib.XUngrabPointer(d, 0)
        flush(d, 0.3)
        print(f"clicked {x},{y}")

    elif action == "type":
        text = sys.argv[3]
        for ch in text:
            kc = keycode(d, ch)
            xtst.XTestFakeKeyEvent(d, kc, 1, 0)
            flush(d, 0.04)
            xtst.XTestFakeKeyEvent(d, kc, 0, 0)
            flush(d, 0.04)
        print(f"typed {text}")

    elif action == "key":
        for name in sys.argv[3:]:
            kc = keycode(d, name)
            xtst.XTestFakeKeyEvent(d, kc, 1, 0)
            flush(d, 0.06)
            xtst.XTestFakeKeyEvent(d, kc, 0, 0)
            flush(d, 0.06)
        print(f"key {' '.join(sys.argv[3:])}")

    elif action == "nudge":
        wid = int(sys.argv[3])
        for pos in ((0, 0), (1, 0), (0, 0)):
            xlib.XMoveWindow(d, wid, pos[0], pos[1])
            flush(d, 0.45)
        print("nudged")

    else:
        raise SystemExit(f"unknown action {action}")

    xlib.XCloseDisplay(d)


if __name__ == "__main__":
    main()
