#!/usr/bin/env python3
"""设置页截图脚本：点开「设置 → 安全」，验证客户端锁定分组与内联密码编辑器。

用法：env -u DISPLAY python3 scripts/settings-shot.py
"""
import os
import subprocess
import sys
import time

ROOT = "/workspace/remote-desktop"
BIN = f"{ROOT}/client/native/target/debug/qingzhou-native"
OUT = "/tmp/qz-set"
DISPLAY = ":82"
WIN_OFF = (72, 64)   # openbox 装饰偏移
SCREEN = (1100, 1000)
PROCS = []


def sh(*a, **kw):
    return subprocess.run(a, capture_output=True, text=True, **kw)


def envx(**kw):
    e = dict(os.environ)
    e["DISPLAY"] = DISPLAY
    e.update(kw)
    return e


def shot(name):
    os.makedirs(OUT, exist_ok=True)
    sh("import", "-window", "root", f"{OUT}/{name}.png", env=envx())
    print(f"  截图 {OUT}/{name}.png")


def click(x, y, pre=0.35):
    sh("xdotool", "mousemove", str(x), str(y), env=envx())
    time.sleep(pre)
    sh("xdotool", "mousedown", "1", env=envx())
    time.sleep(0.12)
    sh("xdotool", "mouseup", "1", env=envx())
    time.sleep(0.6)


def cleanup():
    sh("pkill", "-f", "qingzhou-native")
    for p in PROCS:
        try:
            p.terminate()
            p.wait(timeout=3)
        except Exception:
            pass


def main():
    home = f"{OUT}/home"
    cfg = os.path.join(home, "qingzhou-remote")
    os.makedirs(cfg, exist_ok=True)
    for f in ("ui_scale.txt", "security.txt", "lock_on.txt"):
        p = os.path.join(cfg, f)
        if os.path.exists(p):
            os.remove(p)
    with open(os.path.join(cfg, "ui_scale.txt"), "w") as fp:
        fp.write("1.00")

    PROCS.append(subprocess.Popen(
        ["Xvfb", DISPLAY, "-screen", "0", f"{SCREEN[0]}x{SCREEN[1]}x24", "-nolisten", "tcp"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True))
    time.sleep(1.0)
    PROCS.append(subprocess.Popen(["openbox", "--sm-disable"], env=envx(),
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                  start_new_session=True))
    time.sleep(0.8)

    os.makedirs(OUT, exist_ok=True)
    log = open(f"{OUT}/client.log", "w")
    PROCS.append(subprocess.Popen([BIN], stdout=log, stderr=log, stdin=subprocess.DEVNULL,
                                  env=envx(XDG_DATA_HOME=home), start_new_session=True))
    time.sleep(4.0)

    # 侧边栏「设置」（主界面坐标 + 窗口偏移）
    # 窗口位置不固定，先把它挪到固定位置再按固定坐标点
    wid = sh("xdotool", "search", "--name", "轻舟", env=envx()).stdout.strip().split("\n")[-1]
    if wid:
        sh("xdotool", "windowmove", wid, "50", "40", env=envx())
        time.sleep(0.5)
    click(119, 759)   # 侧边栏「设置」
    time.sleep(0.8)
    shot("1-settings-top")

    # 往下滚到「安全」组
    sh("xdotool", "mousemove", "620", "560", env=envx())
    for _ in range(8):
        sh("xdotool", "click", "5", env=envx())  # 滚轮下滚
        time.sleep(0.1)
    time.sleep(0.8)
    shot("2-settings-security")

    # 打开「客户端锁定」总开关 → 应立即弹设置密码引导
    click(980, 340)
    time.sleep(1.0)
    shot("3-lock-guide")
    sh("xdotool", "type", "--delay", "70", "abcd1234", env=envx())
    time.sleep(0.3)
    sh("xdotool", "key", "Tab", env=envx())
    time.sleep(0.3)
    sh("xdotool", "type", "--delay", "70", "abcd1234", env=envx())
    time.sleep(0.3)
    sh("xdotool", "key", "Return", env=envx())
    time.sleep(1.2)
    shot("4-locked-after-set")
    sh("xdotool", "type", "--delay", "70", "abcd1234", env=envx())
    time.sleep(0.3)
    sh("xdotool", "key", "Return", env=envx())
    time.sleep(1.2)
    shot("5-security-on")

    cleanup()
    print("完成")


if __name__ == "__main__":
    try:
        main()
    finally:
        cleanup()
