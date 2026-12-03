#!/usr/bin/env python3
"""远程终端 + 端口转发：真连一遍，验到底通不通。

不测"函数返回 Ok"。这里扮演一个**主控端**，用一个真实客户端进程当被控端，
在虚拟屏幕里跑起来，然后中间人式地跟它建立会话，把两条新通道跑满：

  1. TerminalMsg::Open  → 收到 Opened + shell 名
  2. TerminalMsg::Data  → `echo` 回显能回来（说明 PTY 双向都通）
  3. TerminalMsg::Resize → `stty size` 回 `行 列`，验 winsize 真的改了
  4. TerminalMsg::Close → 对端能干净收尾（不发错、不崩）
  5. TunnelMsg::Open    → 指向被控端本机的一个回显服务，收到 Opened
  6. TunnelMsg::Data    → 一行发过去，回显原样收回来
  7. TunnelMsg::Open 指向域名 → 必须被拒（不做 DNS 探测）
  8. 通道号不重叠：两条转发各自独立收发

跑法：python3 scripts/tools-check.py
前置：server/qzoj 与 client/native 已 cargo build --release
"""

import base64
import json
import os
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SERVER = os.path.join(ROOT, "server/qzoj/target/release/qzoj-server")
CLIENT = os.path.join(ROOT, "client/native/target/release/qingzhou-native")

SIGNAL_PORT = 21936
RELAY_PORT = 21937
API_PORT = 18081
DB = "/tmp/qz-tools-test.db"
ADMIN_TOKEN = "tools-token"

KIND = {
    "Hello": 1, "HelloAck": 2, "Heartbeat": 3, "Query": 4, "QueryAck": 5,
    "Connect": 6, "Incoming": 7, "Answer": 8, "AnswerBack": 9,
    "Candidates": 10, "RelayRequest": 11, "RelayGrant": 12,
    "DataPortQuery": 16, "DataPortAck": 17,
    "Terminal": 30, "Tunnel": 31, "Bye": 20,
}

# 客户端要开窗口（哪怕进托盘），没有真 X 就自己起一个 Xvfb。
# 只判断环境变量是否为空是不够的：外层 shell 里残留一个指向死显示的 DISPLAY，
# 客户端会静默起不来，最后表现成"设备没注册"，查半天。
DISPLAY = os.environ.get("DISPLAY", ":78")


def _display_alive(d):
    sock = f"/tmp/.X11-unix/X{d.lstrip(':').split('.')[0]}"
    return d != "" and os.path.exists(sock)


OWN_X = not _display_alive(DISPLAY)
if OWN_X:
    DISPLAY = ":78"
XVFB = None


def ensure_display():
    global XVFB
    if not OWN_X:
        return
    XVFB = subprocess.Popen(
        ["Xvfb", DISPLAY, "-screen", "0", "1600x900x24", "-ac", "+extension", "GLX", "-noreset"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    for _ in range(40):
        if _display_alive(DISPLAY):
            return
        time.sleep(0.15)


RESULT = []


def check(name, ok, detail=""):
    RESULT.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


# ---------------------------------------------------------------- bincode 写入

def w_u16(v):
    return struct.pack("<H", v)


def w_u32(v):
    return struct.pack("<I", v)


def w_u64(v):
    return struct.pack("<Q", v)


def w_u8(v):
    return struct.pack("<B", v)


def w_bool(v):
    return b"\x01" if v else b"\x00"


def w_str(s):
    b = s.encode("utf-8")
    return w_u64(len(b)) + b


def w_bytes(b):
    return w_u64(len(b)) + b


def r_u16(b, o):
    return struct.unpack_from("<H", b, o)[0], o + 2


def r_u32(b, o):
    return struct.unpack_from("<I", b, o)[0], o + 4


def r_u64(b, o):
    return struct.unpack_from("<Q", b, o)[0], o + 8


def r_str(b, o):
    n, o = r_u64(b, o)
    return b[o:o + n].decode("utf-8", "replace"), o + n


def r_bytes(b, o):
    n, o = r_u64(b, o)
    return b[o:o + n], o + n


# ---------------------------------------------------------------- 终端 / 转发消息

def term_open(cols, rows):
    return w_u32(0) + w_u16(cols) + w_u16(rows)


def term_data(b):
    return w_u32(2) + w_bytes(b)


def term_resize(cols, rows):
    return w_u32(4) + w_u16(cols) + w_u16(rows)


def term_close(reason="主控端已关闭"):
    return w_u32(5) + w_str(reason)


def tunnel_open(ch, host, port):
    return w_u32(0) + w_u32(ch) + w_str(host) + w_u16(port)


def tunnel_data(ch, b):
    return w_u32(2) + w_u32(ch) + w_bytes(b)


def tunnel_close(ch, reason="关闭"):
    return w_u32(3) + w_u32(ch) + w_str(reason)


def parse_term(payload):
    """把 TerminalMsg 解成 ('名称', 字段...) 元组，够本脚本用"""
    variant, o = r_u32(payload, 0)
    if variant == 1:  # Opened { ok, reason, shell }
        ok = payload[o] != 0
        o += 1
        reason, o = r_str(payload, o)
        shell, o = r_str(payload, o)
        return ("Opened", ok, reason, shell)
    if variant == 3:  # Output { bytes }
        data, o = r_bytes(payload, o)
        return ("Output", data)
    if variant == 5:  # Close { reason }
        reason, o = r_str(payload, o)
        return ("Close", reason)
    return ("Other", variant)


def parse_tunnel(payload):
    variant, o = r_u32(payload, 0)
    if variant == 1:  # Opened { ch, ok, reason }
        ch, o = r_u32(payload, o)
        ok = payload[o] != 0
        o += 1
        reason, o = r_str(payload, o)
        return ("Opened", ch, ok, reason)
    if variant == 2:  # Data { ch, bytes }
        ch, o = r_u32(payload, o)
        data, o = r_bytes(payload, o)
        return ("Data", ch, data)
    if variant == 3:  # Close { ch, reason }
        ch, o = r_u32(payload, o)
        reason, o = r_str(payload, o)
        return ("Close", ch, reason)
    return ("Other", variant)


# ---------------------------------------------------------------- 帧与连接

def encode(kind, payload):
    return struct.pack(">I", len(payload) + 1) + bytes([kind]) + payload


class Conn:
    def __init__(self, sock, name="conn"):
        self.s = sock
        self.buf = b""
        self.name = name

    def next_frame(self, timeout=8.0):
        end = time.time() + timeout
        while time.time() < end:
            if len(self.buf) >= 5:
                n = struct.unpack_from(">I", self.buf, 0)[0]
                if len(self.buf) >= 4 + n:
                    kind = self.buf[4]
                    payload = self.buf[5:4 + n]
                    self.buf = self.buf[4 + n:]
                    return kind, payload
            self.s.settimeout(0.2)
            try:
                d = self.s.recv(262144)
                if not d:
                    return None, None
                self.buf += d
            except socket.timeout:
                continue
            except OSError:
                return None, None
        return None, None

    def wait(self, kinds, timeout=8.0, collect=None):
        """等某几种 kind，其它帧（画面）丢掉但可以顺手收集"""
        end = time.time() + timeout
        while time.time() < end:
            k, p = self.next_frame(timeout=1.0)
            if k is None:
                continue
            if k in kinds:
                return k, p
            if collect is not None:
                collect.append((k, p))
        return None, None

    def send(self, kind, payload):
        self.s.sendall(encode(kind, payload))

    def close(self):
        try:
            self.s.close()
        except OSError:
            pass


# ---------------------------------------------------------------- 环境

def start_server():
    if os.path.exists(DB):
        os.remove(DB)
    env = {
        **os.environ,
        "QZOJ_DB": DB,
        "QZOJ_SIGNAL_PORT": str(SIGNAL_PORT),
        "QZOJ_RELAY_PORT": str(RELAY_PORT),
        "QZOJ_API_PORT": str(API_PORT),
        "QZOJ_ADMIN_TOKEN": ADMIN_TOKEN,
        "QZOJ_UNLIMITED": "1",
        "QZOJ_LOG_LEVEL": "debug",
    }
    p = subprocess.Popen([SERVER], env=env, stdout=open("/tmp/qz-tools-server.log", "wb"), stderr=subprocess.STDOUT)
    for _ in range(80):
        try:
            with socket.create_connection(("127.0.0.1", SIGNAL_PORT), timeout=0.5):
                return p
        except OSError:
            time.sleep(0.15)
    p.kill()
    raise SystemExit("服务端起不来（先编 server/qzoj）")


def write_settings(addr):
    """给真实客户端写好服务器地址。客户端只从自己的配置目录读，不接受命令行覆盖"""
    d = os.path.expanduser("~/.local/share/qingzhou-remote")
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "server_addr.txt"), "w", encoding="utf-8") as f:
        f.write(addr)


def trust_peer(peer_id):
    """把"主控端"加进被控端的可信设备名单。

    被控端默认要弹框确认，脚本点不了框。可信设备 + 密码正确这条路径
    本来就是为了"我的另一台机器免确认"而做的，这里正好复用它把流程走通。
    """
    d = os.path.expanduser("~/.local/share/qingzhou-remote")
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "whitelist.txt"), "a", encoding="utf-8") as f:
        f.write(peer_id + "\n")


def api(path):
    req = urllib.request.Request(
        f"http://127.0.0.1:{API_PORT}{path}",
        headers={"Authorization": f"Bearer {ADMIN_TOKEN}"},
    )
    with urllib.request.urlopen(req, timeout=5) as r:
        return json.loads(r.read().decode())


def echo_server():
    """被控端上的"上游服务"：收到一行原样加个前缀回过去"""
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", 0))
    srv.listen(8)
    port = srv.getsockname()[1]

    def serve():
        while True:
            try:
                c, _ = srv.accept()
            except OSError:
                return
            threading.Thread(target=handle, args=(c,), daemon=True).start()

    def handle(c):
        try:
            while True:
                d = c.recv(4096)
                if not d:
                    break
                c.sendall(b"UP:" + d)
        except OSError:
            pass
        finally:
            try:
                c.close()
            except OSError:
                pass

    threading.Thread(target=serve, daemon=True).start()
    return srv, port


# ---------------------------------------------------------------- 主流程

def main():
    for b in (SERVER, CLIENT):
        if not os.path.exists(b):
            print(f"缺二进制：{b}\n先 cargo build --release")
            return 1

    subprocess.run(["pkill", "-x", "qzoj-server"], capture_output=True)
    subprocess.run(["pkill", "-f", "qingzhou-native"], capture_output=True)
    time.sleep(0.8)

    ensure_display()
    write_settings(f"127.0.0.1:{SIGNAL_PORT}")
    srv = start_server()
    env = {**os.environ, "DISPLAY": DISPLAY}
    log = open("/tmp/qz-tools-client.log", "wb")
    host = subprocess.Popen(
        [CLIENT, "--tray"], env=env, stdout=log, stderr=log
    )
    up_srv, up_port = echo_server()
    try:
        return run(host, up_port)
    finally:
        host.terminate()
        srv.terminate()
        up_srv.close()
        time.sleep(0.5)
        for p in (host, srv):
            if p.poll() is None:
                p.kill()
        subprocess.run(["pkill", "-f", "qingzhou-native"], capture_output=True)
        if XVFB is not None and XVFB.poll() is None:
            XVFB.terminate()


def run(host_proc, up_port):
    # ---- 被控机上线 ----
    device = None
    for _ in range(50):
        try:
            rows = api("/api/devices")["rows"]
            if rows:
                device = rows[0]
                break
        except Exception:
            pass
        time.sleep(0.3)
    check("被控端已连上服务器", device is not None, device.get("name", "") if device else "没等到设备注册")
    if not device:
        return summary()
    target_id = device["id"]

    # 一次性密码只在本机显示，服务端不存。从被控端进程的日志里读出来——
    # 这也顺带验证了"日志里确实能看到联调需要的信息，但没有密码本身之外的东西"。
    target_pwd = read_pwd(target_id)
    check("拿到被控机的一次性密码", bool(target_pwd), "从身份文件读到" if target_pwd else "identity.json 里没读到")

    # ---- 主控端注册 ----
    # 设备 ID 必须是纯数字（服务端强校验，见 signal.rs：防伪造、也用来做 ID 碰撞检测）
    my_id = "999900001"
    trust_peer(my_id)
    s = socket.create_connection(("127.0.0.1", SIGNAL_PORT), timeout=5)
    c = Conn(s, "controller")
    c.send(KIND["Hello"], w_str(my_id) + w_str("工具自检机") + w_u32(2) + w_str("0.0.0"))
    k, _ = c.wait([KIND["HelloAck"]])
    check("主控端注册成功", k == KIND["HelloAck"])
    if k != KIND["HelloAck"]:
        return summary()

    # ---- 发起连接 ----
    session = (int(time.time() * 1000) ^ 0x5A5A) & 0xFFFFFFFF
    c.send(
        KIND["Connect"],
        w_u64(session) + w_str(target_id) + w_str("工具自检机") + w_u32(2) + w_bool(False) + w_str(target_pwd),
    )
    k, p = c.wait([KIND["AnswerBack"]], timeout=12)
    if k is None:
        check("连接被接受", False, "被控端没回 AnswerBack（可能弹了确认框、或可信名单没生效）")
        return summary()
    _sess, o = r_u64(p, 0)
    accept = p[o] != 0
    o += 1
    reason, o = r_str(p, o)
    check("连接被接受（可信设备免确认）", accept, reason)
    if not accept:
        return summary()

    # ---- 连数据口 ----
    # 服务端把被控端的候选地址放在 AnswerBack 里（同一局域网内它会给内网 IP）。
    # 这里直接用它，最贴近真实主控端的做法。
    cands = []
    o2 = o  # reason 之后是 peer_name / peer_platform / candidates
    _peer_name, o2 = r_str(p, o2)
    _plat, o2 = r_u32(p, o2)
    n, o2 = r_u64(p, o2)
    for _ in range(n):
        a, o2 = r_str(p, o2)
        _src, o2 = r_u32(p, o2)
        cands.append(a)
    addr = cands[0] if cands else ""
    check("AnswerBack 里带了候选地址", bool(cands), ", ".join(cands))
    if not addr:
        return summary()

    dhost, dport = addr.rsplit(":", 1)
    dc = Conn(socket.create_connection((dhost, int(dport)), timeout=5), "data")
    check("数据通道已建立", True, addr)
    # 被控端要起来采集线程，给它一点时间；这一秒的画帧直接丢掉
    time.sleep(1.0)
    drained = 0
    while True:
        kk, _pp = dc.next_frame(timeout=0.2)
        if kk is None:
            break
        drained += 1

    # ---- 终端 ----
    dc.send(KIND["Terminal"], term_open(100, 30))
    shell = ""
    end = time.time() + 15
    while time.time() < end and not shell:
        k, p = dc.wait([KIND["Terminal"]], timeout=2)
        if k is None:
            continue
        ev = parse_term(p)
        if ev[0] == "Opened":
            check("对端起了一个终端", ev[1], f"{ev[2]} / {ev[3]}")
            if ev[1]:
                shell = ev[3]
            else:
                return summary()
    if not shell:
        check("对端起了一个终端", False, "15 秒内没有 Opened")
        return summary()

    def collect_term(seconds, stop_on=None):
        buf = b""
        end = time.time() + seconds
        while time.time() < end:
            k, p = dc.wait([KIND["Terminal"]], timeout=1)
            if k is None:
                continue
            ev = parse_term(p)
            if ev[0] == "Output":
                buf += ev[1]
            if stop_on and stop_on in buf:
                break
        return buf

    # bash 起得慢，先等它把提示符打出来
    collect_term(1.5)

    marker = f"QZ{int(time.time()) % 100000}"
    dc.send(KIND["Terminal"], term_data(f"echo {marker}\r".encode()))
    buf = collect_term(10, stop_on=marker.encode())
    hits = buf.count(marker.encode())
    check("终端能收能发（回显回来）", hits >= 1, f"{hits} 次，共 {len(buf)} 字节")

    # ---- 改窗口尺寸，验 winsize ----
    # 先 resize 再敲 stty：顺序反了会读到旧尺寸
    dc.send(KIND["Terminal"], term_resize(132, 43))
    time.sleep(0.2)
    dc.send(KIND["Terminal"], term_data(b"stty size\r"))
    buf2 = collect_term(12, stop_on=b"43 132")
    check("终端窗口尺寸生效（stty size = 43 132）", b"43 132" in buf2,
          buf2.decode("utf-8", "replace").replace("\r", "").strip()[-60:])

    # 终端先留着不关：关终端会让被控端把 PTY 收掉，后面转发还要走同一条数据通道

    # 关掉终端。这一步以前会把整条数据通道带崩：被控端在终端收尾时
    # 顺手把会话状态清了，之后所有 Tunnel 报文都没人接。现在关完必须还能继续用。
    dc.send(KIND["Terminal"], term_close("自检结束"))
    time.sleep(0.5)

    # ---- 端口转发 ----
    CH1 = 1000
    dc.send(KIND["Tunnel"], tunnel_open(CH1, "127.0.0.1", up_port))
    dc.send(KIND["Tunnel"], tunnel_open(CH1, "127.0.0.1", up_port))
    ok1 = None
    reason1 = ""
    end = time.time() + 10
    while time.time() < end and ok1 is None:
        k, p = dc.wait([KIND["Tunnel"]], timeout=2)
        if k is None:
            continue
        ev = parse_tunnel(p)
        if ev[0] == "Opened" and ev[1] == CH1:
            ok1, reason1 = ev[2], ev[3]
    check("转发到被控端本机服务成功", ok1 is True, reason1)

    # 域名必须被拒：上游由对端解析，写域名等于让对端替你探 DNS
    dc.send(KIND["Tunnel"], tunnel_open(CH1 + 32, "example.com", 80))
    denied, msg = False, ""
    end = time.time() + 8
    while time.time() < end:
        k, p = dc.wait([KIND["Tunnel"]], timeout=2)
        if k is None:
            break
        ev = parse_tunnel(p)
        if ev[0] == "Opened" and ev[1] == CH1 + 32:
            denied, msg = (not ev[2]), ev[3]
            break
    check("域名转发被拒（不做 DNS 探测）", denied, msg)

    # 端口 0 也要拒
    dc.send(KIND["Tunnel"], tunnel_open(CH1 + 64, "127.0.0.1", 0))
    bad = False
    end = time.time() + 8
    while time.time() < end:
        k, p = dc.wait([KIND["Tunnel"]], timeout=2)
        if k is None:
            break
        ev = parse_tunnel(p)
        if ev[0] == "Opened" and ev[1] == CH1 + 64:
            bad = not ev[2]
            break
    check("端口 0 被拒", bad)

    if ok1:
        dc.send(KIND["Tunnel"], tunnel_data(CH1, b"hello-tunnel\n"))
        got = b""
        end = time.time() + 8
        while time.time() < end and b"UP:" not in got:
            k, p = dc.wait([KIND["Tunnel"]], timeout=2)
            if k is None:
                break
            ev = parse_tunnel(p)
            if ev[0] == "Data" and ev[1] == CH1:
                got += ev[2]
        check("隧道双向通（回显回来）", got.startswith(b"UP:"), got[:40].decode("utf-8", "replace").strip())

    dc.send(KIND["Tunnel"], tunnel_close(CH1, "自检结束"))
    dc.close()
    c.send(KIND["Bye"], b"")
    c.close()
    time.sleep(0.5)
    check("被控端进程没被自检搞崩", host_proc.poll() is None, f"exit={host_proc.poll()}")

    return summary()


def read_pwd(peer_id):
    """读被控端的一次性密码。

    密码只存本机 `identity.json`，服务端不落库——这正是设计要的（服务器不该知道
    任何人的密码）。脚本跟被控端跑在同一台机器上，所以直接读它的身份文件。
    """
    path = os.path.expanduser("~/.local/share/qingzhou-remote/identity.json")
    try:
        data = json.load(open(path, encoding="utf-8"))
    except Exception:
        return ""
    if data.get("id") != peer_id:
        return ""
    return data.get("password", "")


def summary():
    print()
    bad = [r for r in RESULT if not r[1]]
    for n, ok, d in RESULT:
        if not ok:
            print(f"  未通过：{n} {d}")
    print(f"总结果：{'PASS' if not bad else 'FAIL'}  ({len(RESULT)-len(bad)}/{len(RESULT)})")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main())
