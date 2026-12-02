#!/usr/bin/env python3
"""轻舟远程 · 双客户端端到端回归套件（带断言）。

在独立 Xvfb 上开两个客户端（各自独立数据目录），用 xdotool 模拟
「A 被控 / B 主控」，覆盖三个场景：
  happy      密码正确 + 点接受 → 应出图
  deny       密码正确 + 点拒绝 → 应提示"对方拒绝"
  wrongpwd   密码错误 → A 不弹框，B 应提示"密码不正确"

每一步截图存到 /tmp/qz-e2e/<场景>/。

用法：
    python3 scripts/e2e-ui.py              # 跑全部三个场景
    python3 scripts/e2e-ui.py happy        # 只跑一个
    DISPLAY=:99 python3 scripts/e2e-ui.py  # 用现成 display
"""
import atexit
import json
import os
import shutil
import socket
import subprocess
import sys
import time

ROOT = "/workspace/remote-desktop"
BIN = f"{ROOT}/client/native/target/debug/qingzhou-native"
if not os.path.exists(BIN):
    BIN = f"{ROOT}/client/native/target/release/qingzhou-native"
SERVER_BIN = f"{ROOT}/server/qzoj/target/release/qzoj-server"
OUT = "/tmp/qz-e2e"
# 只有「DISPLAY 指向一个真的能连上的 X」时才复用它。
# 之前只判断环境变量是否为空：外层 shell 里残留一个 DISPLAY=:0（实际没有 X），
# 脚本就会误以为有现成显示，跳过 Xvfb，然后所有窗口都起不来——
# 表现成「三个场景全 FAIL 在第一步」，极难排查。
DISPLAY = os.environ.get("DISPLAY", ":78")


def _display_alive(d):
    sock = f"/tmp/.X11-unix/X{d.lstrip(':').split('.')[0]}"
    return d != "" and os.path.exists(sock)


OWN_X = not _display_alive(DISPLAY)
if OWN_X:
    DISPLAY = ":78"
SCREEN = (2200, 900)

UI_INPUT = (286, 338)
UI_CONNECT = (893, 338)
UI_ACCEPT = (618, 401)
UI_REJECT = (382, 401)

PROCS = []
ALL_SCENARIOS = ["happy", "deny", "wrongpwd"]

# 正常结束或异常退出时，把起的 Xvfb/服务端收干净
atexit.register(lambda: cleanup(kill_display=True))


def sh(*args, **kw):
    return subprocess.run(args, capture_output=True, text=True, **kw)


def envx(**kw):
    e = dict(os.environ)
    e["DISPLAY"] = DISPLAY
    e.update(kw)
    return e


def cleanup(kill_display=False):
    sh("pkill", "-f", "qingzhou-native")
    sh("pkill", "-f", "qzoj-server")
    if kill_display:
        for p in PROCS:
            try:
                p.terminate()
                p.wait(timeout=3)
            except Exception:
                pass
        PROCS.clear()


def wait_port(port, timeout=8):
    end = time.time() + timeout
    while time.time() < end:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                return True
        except OSError:
            time.sleep(0.2)
    return False


def port_busy(port):
    """端口是否已被别的进程占着（不区分是谁）。"""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=0.3):
            return True
    except OSError:
        return False


def start_server():
    if not os.path.exists(SERVER_BIN):
        print(f"找不到服务端：{SERVER_BIN}", file=sys.stderr)
        return False
    # 先确认端口是干净的。
    # 如果 21116 已被别的服务端（比如手动起的线上实例）占着，wait_port 会立刻成功，
    # 脚本以为自己的服务端起来了，其实两个客户端注册到了别人的库里，
    # 断言全对不上，最后跑出一堆假 FAIL —— 这种坑必须提前拦住。
    for p in (21116, 21117, 8080):
        if port_busy(p):
            print(
                f"端口 {p} 已被占用，e2e 需要独占的服务端。\n"
                f"  先清理：pkill -x qzoj-server && sleep 1\n"
                f"  或改端口：QZOJ_SIGNAL_PORT=... 与客户端一起调",
                file=sys.stderr,
            )
            return False
    log = open(f"{OUT}/server.log", "w")
    p = subprocess.Popen([SERVER_BIN, "all"], stdout=log, stderr=log,
                         stdin=subprocess.DEVNULL, start_new_session=True,
                         cwd=f"{ROOT}/server/qzoj")
    PROCS.append(p)
    ok = wait_port(21116) and wait_port(21117) and wait_port(8080)
    # 进程活着才算真的起来了（配置错误时会秒退）
    if ok and p.poll() is not None:
        print(f"服务端启动后立刻退出，看 {OUT}/server.log", file=sys.stderr)
        return False
    return ok


def start_display():
    if not OWN_X:
        return
    # 上一次的 Xvfb 可能还没退干净（它由 atexit 收拾，进程被杀时不一定跑到），
    # 直接再起同一个 :N 会静默失败，之后所有客户端都报
    # 「Failed to open connection to X server」——表现为三个场景全 FAIL 在第一步。
    sock = f"/tmp/.X11-unix/X{DISPLAY.lstrip(':')}"
    sh("pkill", "-f", f"Xvfb {DISPLAY} ")
    for _ in range(20):
        if not os.path.exists(sock):
            break
        time.sleep(0.1)
    if os.path.exists(sock):
        try:
            os.unlink(sock)
        except OSError:
            pass

    x = subprocess.Popen(
        ["Xvfb", DISPLAY, "-screen", "0", f"{SCREEN[0]}x{SCREEN[1]}x24", "-nolisten", "tcp"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
    )
    PROCS.append(x)
    # 等到 socket 真的出现再往下走，别用固定 sleep 赌时序
    ready = False
    for _ in range(60):
        if os.path.exists(sock):
            ready = True
            break
        if x.poll() is not None:
            break
        time.sleep(0.1)
    if not ready:
        raise RuntimeError(
            f"Xvfb 没能在 {DISPLAY} 上启动（端口被占用或 Xvfb 缺失）"
        )
    p = subprocess.Popen(["openbox", "--sm-disable"], env=envx(),
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         start_new_session=True)
    PROCS.append(p)
    time.sleep(0.8)


def shot(sub, name):
    d = f"{OUT}/{sub}"
    os.makedirs(d, exist_ok=True)
    sh("import", "-window", "root", f"{d}/{name}.png", env=envx())


def click(x, y, pre=0.3):
    sh("xdotool", "mousemove", str(x), str(y), env=envx())
    time.sleep(pre)
    sh("xdotool", "mousedown", "1", env=envx())
    time.sleep(0.12)
    sh("xdotool", "mouseup", "1", env=envx())
    time.sleep(0.5)


def type_text(s):
    sh("xdotool", "type", "--delay", "60", s, env=envx())
    time.sleep(0.4)


def start_client(name, data_home, sub):
    os.makedirs(data_home, exist_ok=True)
    # 锁定标准缩放，避免默认 1.15 改变 UI 布局导致硬编码坐标失效
    cfg = os.path.join(data_home, "qingzhou-remote")
    os.makedirs(cfg, exist_ok=True)
    with open(os.path.join(cfg, "ui_scale.txt"), "w") as f:
        f.write("1.00")
    log = open(f"{OUT}/{sub}/{name}.log", "w")
    p = subprocess.Popen([BIN], stdout=log, stderr=log, stdin=subprocess.DEVNULL,
                         env=envx(XDG_DATA_HOME=data_home), start_new_session=True)
    return p


def wait_window(pid, timeout=12):
    end = time.time() + timeout
    while time.time() < end:
        out = sh("xdotool", "search", "--pid", str(pid), env=envx()).stdout.split()
        for w in out:
            g = sh("xdotool", "getwindowgeometry", w, env=envx()).stdout
            if "1000x660" in g:
                return w
        time.sleep(0.3)
    return None


def win_pos(wid):
    g = sh("xdotool", "getwindowgeometry", "--shell", wid, env=envx()).stdout
    d = dict(line.split("=", 1) for line in g.strip().splitlines() if "=" in line)
    return int(d.get("X", 0)), int(d.get("Y", 0))


def place(wid, x, y, tries=4):
    """把窗口挪到指定位置并**校验**。
    openbox 的自动摆放会跟 windowmove 抢，不校验就会以为自己挪好了，
    实际两个窗口叠在一起，后面按相对坐标点按钮全落空，跑出一堆假 FAIL。"""
    for _ in range(tries):
        sh("xdotool", "windowmove", "--sync", wid, str(x), str(y), env=envx())
        time.sleep(0.25)
        wx, wy = win_pos(wid)
        if abs(wx - x) <= 4 and abs(wy - y) <= 4:
            return True
    return False


def read_identity(data_home):
    with open(f"{data_home}/qingzhou-remote/identity.json") as f:
        return json.load(f)


def tail_log(sub, name, n=6000):
    with open(f"{OUT}/{sub}/{name}.log") as f:
        return f.read()[-n:]


def screen_has_content(sub, shot_name="04-final-B"):
    """看 B 窗口会话区是否画出了远程画面（颜色多样性），防止黑屏假阳性"""
    from PIL import Image
    path = f"{OUT}/{sub}/{shot_name}.png"
    if not os.path.exists(path):
        return False
    im = Image.open(path).convert("RGB")
    # B 窗口会话画面区：x 1150+200..2150, y 60..600
    colors = set()
    for y in range(80, 560, 8):
        for x in range(1380, 2120, 8):
            colors.add(im.getpixel((x, y)))
    return len(colors) > 20


def wait_no_client(timeout=6.0):
    """等所有客户端进程真的退出。
    pkill 是异步的：发完信号就返回，进程可能还在写 identity.json。
    这时立刻删目录重启，新客户端会读到上一轮残留的 ID，
    于是 B 拿旧 ID 去连 A，服务器回"对方不在线"——整套断言全错。"""
    end = time.time() + timeout
    while time.time() < end:
        r = sh("pgrep", "-f", "qingzhou-native")
        if not r.stdout.strip():
            return True
        time.sleep(0.2)
    return False


def run_scenario(sc):
    """跑一个场景，返回 (通过?, 断言列表)"""
    sub = sc
    da, db = f"/tmp/qz-A-{sc}", f"/tmp/qz-B-{sc}"
    os.makedirs(f"{OUT}/{sub}", exist_ok=True)
    # 只清客户端，服务端和 Xvfb 在整个套件期间保持运行
    sh("pkill", "-f", "qingzhou-native")
    wait_no_client()
    shutil.rmtree(da, ignore_errors=True)
    shutil.rmtree(db, ignore_errors=True)

    pa = start_client("A", da, sub)
    wa = wait_window(pa.pid)
    pb = start_client("B", db, sub)
    wb = wait_window(pb.pid)
    if not wa or not wb:
        return False, [(f"窗口启动 A={wa} B={wb}", False)]
    time.sleep(2.5)

    ida = read_identity(da)["id"]
    pwd_a = read_identity(da)["password"]
    pwd_use = "wrongpass" if sc == "wrongpwd" else pwd_a
    print(f"  [{sc}] A id={ida} pwd={pwd_a} 使用={pwd_use}")

    if not place(wa, 0, 0):
        print(f"  [警告] A 窗口没能摆到 (0,0)，实际 {win_pos(wa)}", file=sys.stderr)
    if not place(wb, 1150, 0):
        print(f"  [警告] B 窗口没能摆到 (1150,0)，实际 {win_pos(wb)}", file=sys.stderr)
    sh("xdotool", "windowraise", wb, env=envx())
    time.sleep(0.8)
    shot(sub, "01-boot")

    # B：填 ID → 连接 → 输密码 → 回车
    bx, by = win_pos(wb)
    click(bx + UI_INPUT[0], by + UI_INPUT[1])
    type_text(ida)
    click(bx + UI_CONNECT[0], by + UI_CONNECT[1])
    shot(sub, "02-dialog")
    type_text(pwd_use)
    sh("xdotool", "key", "Return", env=envx())
    time.sleep(2.0)

    # A：错误密码场景不弹框；其余点对应按钮
    ax, ay = win_pos(wa)
    sh("xdotool", "windowraise", wa, env=envx())
    time.sleep(0.6)
    shot(sub, "03-incoming")
    if sc == "happy":
        click(ax + UI_ACCEPT[0], ay + UI_ACCEPT[1])
    elif sc == "deny":
        click(ax + UI_REJECT[0], ay + UI_REJECT[1])
    time.sleep(4.0)
    shot(sub, "04-final-B")
    shot(sub, "05-final-A")

    la, lb = tail_log(sub, "A"), tail_log(sub, "B")
    if sc == "happy":
        checks = [
            ("A 收到连接请求", "请求连接本机" in la),
            ("A 密码校验通过", "密码 正确" in la),
            ("A 接受并起 Host", "接受一个直连请求" in la),
            ("B P2P 直连成功", "P2P 直连成功" in lb),
            ("B 进入 viewer", "远程画面接收启动" in lb),
            ("B 画面确实出图", screen_has_content(sub)),
        ]
    elif sc == "deny":
        checks = [
            ("A 收到连接请求", "请求连接本机" in la),
            ("A 点了拒绝", "已拒绝连接请求" in la),
            ("B 收到拒绝结果", "对方拒绝了连接" in lb),
            ("B 未进入画面", "远程画面接收启动" not in lb),
        ]
    else:  # wrongpwd
        checks = [
            ("A 校验出密码错误", "密码 不正确" in la or "密码不正确" in la),
            ("A 不弹确认框", "请求连接本机" not in la or "不正确" in la),
            ("B 收到密码错误", "密码不正确" in lb or "连接未建立：密码不正确" in lb),
            ("B 未建立会话", "远程画面接收启动" not in lb),
        ]
    return all(v for _, v in checks), checks


def main():
    if not os.path.exists(BIN):
        print(f"找不到客户端二进制：{BIN}", file=sys.stderr)
        return 2
    scenarios = sys.argv[1:] or ALL_SCENARIOS
    bad = [s for s in scenarios if s not in ALL_SCENARIOS]
    if bad:
        print(f"未知场景：{bad}，可选：{ALL_SCENARIOS}", file=sys.stderr)
        return 2

    shutil.rmtree(OUT, ignore_errors=True)
    os.makedirs(OUT, exist_ok=True)
    cleanup()
    start_display()
    if not start_server():
        print("服务端启动失败", file=sys.stderr)
        cleanup()
        return 1
    print(f"Xvfb: {DISPLAY}  二进制: {BIN}  场景: {scenarios}")

    results = []
    for sc in scenarios:
        print(f"\n== 场景 {sc} ==")
        try:
            ok, checks = run_scenario(sc)
        except Exception as e:
            print(f"  异常：{e}")
            ok, checks = False, [(f"异常 {e}", False)]
        for name, passed in checks:
            print(f"  [{'PASS' if passed else 'FAIL'}] {name}")
        print(f"  → {'PASS' if ok else 'FAIL'}")
        results.append((sc, ok))

    print("\n=== 汇总 ===")
    for sc, ok in results:
        print(f"  {sc:10s} {'PASS' if ok else 'FAIL'}")
    all_ok = all(ok for _, ok in results)
    print(f"\n总结果：{'PASS' if all_ok else 'FAIL'}   截图：{OUT}")
    cleanup()
    return 0 if all_ok else 1


if __name__ == "__main__":
    sys.exit(main())
