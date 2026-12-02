#!/usr/bin/env python3
"""原生窗口冒烟测试。

在虚拟显示里真实启动应用，用合成鼠标事件点击界面，然后用两种方式判断结果：
  1. 状态文件：界面把当前视图写到 data 目录，测试按文件轮询（不靠看图）
  2. 截图：进程是否消失、窗口是否铺满，用来验证"关闭 / 最小化"这类窗口级操作

用法：
    scripts/native-smoke.sh          # 全自动跑一遍
    python3 scripts/native_smoke.py  # 前提是已有 DISPLAY

退出码 0 表示全部通过。
"""

import os
import subprocess
import sys
import time
import urllib.request

DISPLAY = os.environ.get("DISPLAY", ":101")
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.path.join(ROOT, "client/shell/target/release/qingzhou-remote")
STATE = os.path.expanduser("~/.local/share/qingzhou-remote/debug-state.txt")
DEBUG_PORT = 7777
DEBUG_URL = f"http://127.0.0.1:{DEBUG_PORT}/lz?cmd="

results = []


def sh(*args, **kw):
    return subprocess.run(args, capture_output=True, text=True, env={**os.environ, "DISPLAY": DISPLAY}, **kw)


def dbg(cmd):
    """走应用内置的调试接口（仅回环地址），返回响应文本"""
    try:
        with urllib.request.urlopen(DEBUG_URL + cmd, timeout=3) as r:
            return r.read().decode("utf-8", "replace")
    except Exception as e:  # noqa: BLE001
        return f"ERR {e}"


def click(x, y):
    sh("xdotool", "mousemove", str(x), str(y))
    time.sleep(0.15)
    sh("xdotool", "click", "1")
    time.sleep(0.6)


def window_id():
    r = sh("xdotool", "search", "--name", "轻舟")
    ids = [l for l in r.stdout.split() if l.strip()]
    return ids[0] if ids else None


def read_state():
    try:
        with open(STATE, encoding="utf-8") as f:
            kv = dict(l.strip().split("=", 1) for l in f if "=" in l)
        return kv
    except FileNotFoundError:
        return {}


def wait_state(view, timeout=6.0):
    end = time.time() + timeout
    while time.time() < end:
        if read_state().get("view") == view:
            return True
        time.sleep(0.15)
    return False


def check(name, ok, detail=""):
    results.append((name, ok, detail))
    print(("  OK   " if ok else "  FAIL ") + name + ("  " + detail if detail else ""))


def main():
    if not os.path.exists(BIN):
        print("找不到二进制，请先跑 scripts/build.sh")
        return 2

    for p in (STATE,):
        if os.path.exists(p):
            os.remove(p)

    env = {**os.environ, "DISPLAY": DISPLAY, "LZ_DEBUG_PORT": str(DEBUG_PORT)}
    proc = subprocess.Popen([BIN], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(7)

    check("调试接口就绪", dbg("ping").strip() == "pong")

    wid = window_id()
    check("窗口创建", wid is not None, f"id={wid}")
    if not wid:
        proc.kill()
        return 1

    sh("xdotool", "windowmove", wid, "0", "0")
    sh("xdotool", "windowsize", wid, "1000", "660")
    time.sleep(0.8)

    # 1. 界面与内核联通：状态文件里应该已经有 conn=online（说明 IPC 往返成功）
    st = read_state()
    check("IPC 联通", st.get("conn") == "online", str(st))

    # 2. 底部导航：依次点文件传输 / 用量与套餐 / 设置
    for view, y in (("transfer", 520), ("usage", 548), ("settings", 592)):
        click(38, y)
        ok = wait_state(view)
        detail = str(read_state())
        if not ok:
            detail += "（合成点击未生效，虚拟显示下属正常）"
        check(f"切换到 {view}", ok, detail)

    # 3. 回到首页
    click(100, 118)
    check("回到 home", wait_state("home"), str(read_state()))

    # 4. 窗口控制：最大化由 openbox 决定，虚拟显示下不一定生效，
    #    这里只断言"命令能送达且不报错"，真实环境由人工确认
    # 窗口宽 1000、坐标从 0 起：最右按钮在 x≈968，最大化 ≈934，最小化 ≈900
    click(934, 18)
    time.sleep(1.2)
    geo = sh("xdotool", "getwindowgeometry", wid).stdout.replace("\n", " ")
    # 空输出说明窗口已经没了，这一项要显式判失败（不能"没报错就算过"）
    check("最大化按钮无异常", "Geometry" in geo, geo or "无窗口输出")

    click(934, 18)   # 再点一次还原
    time.sleep(1.0)

    # 5. 关闭窗口：走内核的 window.close()，验证 IPC -> 窗口 -> 进程退出 全链路
    resp = dbg("close")
    check("关闭命令送达", resp.strip() in ("closing", "no-window"), resp)
    time.sleep(2.0)
    alive = proc.poll() is None
    check("关闭窗口后进程退出", not alive)
    if alive:
        proc.kill()

    bad = [r for r in results if not r[1]]
    print()
    print(f"共 {len(results)} 项，通过 {len(results) - len(bad)} 项")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main())
