#!/usr/bin/env python3
"""锁屏 / 设置页视觉验证脚本。

专门用来证明用户反馈的「让输密码却没有输入框」已经修好：
  1. 开锁定开关（没密码）→ 应弹出「设置锁定密码」卡片，两个输入框可见
  2. 设置密码 1234 + 确认 → 应进入「客户端已锁定」，解锁输入框可见
  3. 输错密码 → 应出现红色错误提示
  4. 输对密码 → 解锁回到主界面
  5. 设置页「安全」组截图，看客户端锁定总开关与三个子项

用法：env -u DISPLAY python3 scripts/lock-shot.py
"""
import os
import subprocess
import sys
import time

ROOT = "/workspace/remote-desktop"
BIN = f"{ROOT}/client/native/target/debug/qingzhou-native"
OUT = "/tmp/qz-lock"
DISPLAY = ":81"
SCREEN = (1200, 800)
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
    time.sleep(0.5)


def type_text(s):
    sh("xdotool", "type", "--delay", "60", s, env=envx())
    time.sleep(0.35)


def key(k):
    sh("xdotool", "key", k, env=envx())
    time.sleep(0.4)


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
    # 干净环境：无密码、标准缩放、锁定默认关
    for f in ("ui_scale.txt", "security.txt", "lock_on.txt", "audit.log"):
        p = os.path.join(cfg, f)
        if os.path.exists(p):
            os.remove(p)
    with open(os.path.join(cfg, "ui_scale.txt"), "w") as fp:
        fp.write("1.00")
    with open(os.path.join(cfg, "lock_on.txt"), "w") as fp:
        fp.write("1")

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
    shot("1-guide")          # lock_on=1 且无密码 → 应弹设置密码引导

    # 输入空格后再测（此时光标应已在第一个框）
    type_text("1234")
    key("Tab")
    type_text("1234")
    shot("2-guide-filled")
    key("Return")
    time.sleep(1.0)
    shot("3-locked")         # 应进入已锁定态

    type_text("0000")
    key("Return")
    time.sleep(0.8)
    shot("4-wrong-pwd")      # 应有红色错误提示

    # 清空重输：全选后覆盖
    key("ctrl+a")
    type_text("1234")
    key("Return")
    time.sleep(1.0)
    shot("5-unlocked")       # 应解锁回主界面

    cleanup()
    print("完成")


if __name__ == "__main__":
    try:
        main()
    finally:
        cleanup()
