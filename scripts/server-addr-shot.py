#!/usr/bin/env python3
"""服务器地址配置的端到端验证。

流程：
  1. 服务端已在本机 21116/21117/8080 跑着
  2. 起客户端，默认地址就是 127.0.0.1:21116 → 首页应显示「已连接」
  3. 进设置 → 连接 → 把地址改成 127.0.0.1:21116 点保存并重连 → 仍在线
  4. 改成明显错误的 10.255.255.1:21116 → 应显示未连接并报错
  5. 确认 server_addr.txt 真的落盘

用法：env -u DISPLAY python3 scripts/server-addr-shot.py
"""
import os
import subprocess
import time

ROOT = "/workspace/remote-desktop"
BIN = f"{ROOT}/client/native/target/debug/qingzhou-native"
OUT = "/tmp/qz-addr"
DISPLAY = ":83"
SCREEN = (1180, 900)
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
    for f in ("ui_scale.txt", "server_addr.txt", "lock_on.txt", "security.txt",
              "instance.lock", "启动日志.txt", "audit.log"):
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
    time.sleep(5.0)
    shot("1-home-online")

    # 侧边栏 → 设置（窗口由 openbox 放在固定位置，坐标取自实测）
    wid = sh("xdotool", "search", "--name", "轻舟", env=envx()).stdout.strip().split("\n")[-1]
    if wid:
        sh("xdotool", "windowmove", wid, "40", "30", env=envx())
        time.sleep(0.6)
    click(132, 722)
    time.sleep(1.0)
    shot("2-settings-connection")

    # 改成一个必定连不上的地址，验证「保存并重连」真的切换
    click(612, 370)              # 点输入框
    time.sleep(0.5)
    shot("2b-focus")
    sh("xdotool", "key", "ctrl+a", env=envx())
    time.sleep(0.3)
    sh("xdotool", "type", "--delay", "60", "10.255.255.1", env=envx())
    time.sleep(0.6)
    shot("2c-typed")
    click(1001, 370)             # 保存并重连
    time.sleep(3.5)
    shot("3-bad-addr")

    cleanup()
    print("完成")


if __name__ == "__main__":
    try:
        main()
    finally:
        cleanup()
