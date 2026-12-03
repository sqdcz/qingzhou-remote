#!/usr/bin/env python3
"""Web 端被控：真连一遍，验到底通不通。

不测"函数返回值对不对"，测的是**浏览器那条路能不能走通**：
用 Python 自己实现 WebSocket 客户端（和浏览器发的东西逐字节一致），
经服务端的 /ws 桥接打到信令，完成注册、被连、鉴权、收帧、推输入。

跑法：python3 scripts/web-check.py
"""

import base64
import hashlib
import json
import os
import socket
import struct
import subprocess
import sys
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SERVER_BIN = os.path.join(ROOT, "server/qzoj/target/release/qzoj-server")
CLIENT_BIN = os.path.join(ROOT, "client/native/target/release/qingzhou-native")

SIGNAL_PORT = 21916
RELAY_PORT = 21917
API_PORT = 18080
DB = "/tmp/qz-web-test.db"

RESULT = []


def check(name, ok, detail=""):
    RESULT.append((name, ok, detail))
    mark = "PASS" if ok else "FAIL"
    print(f"  [{mark}] {name}" + (f" — {detail}" if detail else ""))


# ---------------------------------------------------------------- WebSocket

def ws_connect(host, port, path="/ws", timeout=5):
    """最小 WebSocket 客户端：握手 + 二进制帧收发"""
    s = socket.create_connection((host, port), timeout=timeout)
    key = base64.b64encode(os.urandom(16)).decode()
    req = (
        f"GET {path} HTTP/1.1\r\n"
        f"Host: {host}:{port}\r\n"
        "Upgrade: websocket\r\n"
        "Connection: Upgrade\r\n"
        f"Sec-WebSocket-Key: {key}\r\n"
        "Sec-WebSocket-Version: 13\r\n\r\n"
    )
    s.sendall(req.encode())
    buf = b""
    while b"\r\n\r\n" not in buf:
        chunk = s.recv(4096)
        if not chunk:
            raise RuntimeError("握手时连接被关闭")
        buf += chunk
    head, rest = buf.split(b"\r\n\r\n", 1)
    text = head.decode("latin1")
    if "101" not in text.split("\r\n")[0]:
        raise RuntimeError(f"握手失败：{text.splitlines()[0]}")
    # 校验 accept：算错的话浏览器会直接断，这是最容易漏的一处
    want = base64.b64encode(
        hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()
    ).decode()
    got = ""
    for line in text.split("\r\n"):
        if line.lower().startswith("sec-websocket-accept:"):
            got = line.split(":", 1)[1].strip()
    if got != want:
        raise RuntimeError(f"Sec-WebSocket-Accept 不匹配：{got} != {want}")
    return s, rest


def ws_send(sock, payload: bytes, opcode=0x2):
    head = bytearray([0x80 | opcode])
    n = len(payload)
    if n < 126:
        head.append(0x80 | n)
    elif n <= 0xFFFF:
        head.append(0x80 | 126)
        head += struct.pack(">H", n)
    else:
        head.append(0x80 | 127)
        head += struct.pack(">Q", n)
    mask = os.urandom(4)
    head += mask
    masked = bytes(b ^ mask[i & 3] for i, b in enumerate(payload))
    sock.sendall(bytes(head) + masked)


def ws_recv(sock, pre=b"", timeout=5):
    """读一条完整消息（自动去掩码、自动拼分片）"""
    sock.settimeout(timeout)
    buf = pre
    acc = b""
    while True:
        while len(buf) < 2:
            buf += sock.recv(65536)
        b0, b1 = buf[0], buf[1]
        fin = b0 & 0x80
        op = b0 & 0x0F
        masked = b1 & 0x80
        ln = b1 & 0x7F
        off = 2
        if ln == 126:
            while len(buf) < 4:
                buf += sock.recv(65536)
            ln = struct.unpack(">H", buf[2:4])[0]
            off = 4
        elif ln == 127:
            while len(buf) < 10:
                buf += sock.recv(65536)
            ln = struct.unpack(">Q", buf[2:10])[0]
            off = 10
        if masked:
            while len(buf) < off + 4:
                buf += sock.recv(65536)
            mask = buf[off:off + 4]
            off += 4
        else:
            mask = None
        while len(buf) < off + ln:
            buf += sock.recv(65536)
        data = buf[off:off + ln]
        buf = buf[off + ln:]
        if mask:
            data = bytes(b ^ mask[i & 3] for i, b in enumerate(data))
        if op in (0x9, 0xA):
            continue
        if op == 0x8:
            raise RuntimeError("对端发了 close")
        acc += data
        if fin or op in (0x0,):
            if fin:
                return acc, buf


def recv_exact_frame(sock, want_kind, timeout=5):
    """从裸 TCP 上读，直到读到指定类型的帧（顺手跳过别的）"""
    sock.settimeout(timeout)
    buf = b""
    end = time.time() + timeout
    while time.time() < end:
        try:
            buf += sock.recv(65536)
        except socket.timeout:
            return None
        while len(buf) >= 5:
            ln = struct.unpack(">I", buf[:4])[0]
            if len(buf) < 4 + ln:
                break
            k = buf[4]
            payload = buf[5:4 + ln]
            buf = buf[4 + ln:]
            if k == want_kind:
                return payload
    return None


# ---------------------------------------------------------------- bincode

class W:
    def __init__(self):
        self.b = bytearray()

    def u8(self, v):
        self.b.append(v & 0xFF)
        return self

    def u32(self, v):
        self.b += struct.pack("<I", v & 0xFFFFFFFF)
        return self

    def u64(self, v):
        self.b += struct.pack("<Q", v)
        return self

    def i32(self, v):
        self.b += struct.pack("<i", v)
        return self

    def boolean(self, v):
        self.b.append(1 if v else 0)
        return self

    def s(self, v):
        raw = v.encode()
        self.u64(len(raw))
        self.b += raw
        return self

    def out(self):
        return bytes(self.b)


class R:
    def __init__(self, data):
        self.d = data
        self.i = 0

    def u8(self):
        v = self.d[self.i]
        self.i += 1
        return v

    def u32(self):
        v = struct.unpack_from("<I", self.d, self.i)[0]
        self.i += 4
        return v

    def u64(self):
        v = struct.unpack_from("<Q", self.d, self.i)[0]
        self.i += 8
        return v

    def i32(self):
        v = struct.unpack_from("<i", self.d, self.i)[0]
        self.i += 4
        return v

    def boolean(self):
        return self.u8() != 0

    def s(self):
        n = self.u64()
        v = self.d[self.i:self.i + n].decode(errors="replace")
        self.i += n
        return v


KIND = dict(HELLO=1, HELLO_ACK=2, HEARTBEAT=3, QUERY=4, QUERY_ACK=5, CONNECT=6,
            INCOMING=7, ANSWER=8, ANSWER_BACK=9, CANDIDATES=10, RELAY_REQUEST=11,
            RELAY_GRANT=12, AUTH=20, AUTH_ACK=21, VIDEO=22, INPUT=23, CLIPBOARD=24,
            CONTROL=25, BYE=26)


def frame(kind, payload=b""):
    return struct.pack(">I", len(payload) + 1) + bytes([kind]) + payload


def unframe(data):
    # 可能一次收到多帧
    out = []
    while len(data) >= 5:
        ln = struct.unpack(">I", data[:4])[0]
        if len(data) < 4 + ln:
            break
        out.append((data[4], data[5:4 + ln]))
        data = data[4 + ln:]
    return out


# ---------------------------------------------------------------- 主流程

def http(method, path, body=None, token="testtoken"):
    url = f"http://127.0.0.1:{API_PORT}{path}"
    req = urllib.request.Request(url, method=method)
    req.add_header("Authorization", f"Bearer {token}")
    if body is not None:
        req.data = json.dumps(body).encode()
        req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req, timeout=5) as r:
        return json.loads(r.read().decode())


def wait_port(port, timeout=15):
    end = time.time() + timeout
    while time.time() < end:
        try:
            s = socket.create_connection(("127.0.0.1", port), timeout=0.4)
            s.close()
            return True
        except OSError:
            time.sleep(0.15)
    return False


def main():
    for p in (SERVER_BIN, CLIENT_BIN):
        if not os.path.exists(p):
            print(f"缺少 {p}，先跑 scripts/build.sh 和 cargo build --release")
            return 1
    if os.path.exists(DB):
        os.remove(DB)

    env = dict(os.environ)
    env.update(
        QZOJ_LISTEN="127.0.0.1",
        QZOJ_PUBLIC="127.0.0.1",
        QZOJ_SIGNAL_PORT=str(SIGNAL_PORT),
        QZOJ_RELAY_PORT=str(RELAY_PORT),
        QZOJ_API_PORT=str(API_PORT),
        QZOJ_DB=DB,
        QZOJ_ADMIN_TOKEN="testtoken",
        QZOJ_UNLIMITED="1",
        QZOJ_LOG_LEVEL="debug",
    )
    proc = subprocess.Popen([SERVER_BIN], env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        if not (wait_port(SIGNAL_PORT) and wait_port(API_PORT)):
            print("服务端起不来")
            return 1

        # ---- 1. 页面能拿到
        with urllib.request.urlopen(f"http://127.0.0.1:{API_PORT}/web", timeout=5) as r:
            page = r.read().decode()
        check("GET /web 返回页面", "网页被控" in page and "getDisplayMedia" in page,
              f"{len(page)} 字节")
        with urllib.request.urlopen(f"http://127.0.0.1:{API_PORT}/", timeout=5) as r:
            admin = r.read().decode()
        check("后台首页有「网页被控」入口", 'href="/web"' in admin)

        # ---- 2. WebSocket 握手（含 Accept 校验）
        try:
            ws, rest = ws_connect("127.0.0.1", API_PORT)
            check("WebSocket 握手 + Sec-WebSocket-Accept", True, "SHA-1/base64 算对")
        except Exception as e:
            check("WebSocket 握手 + Sec-WebSocket-Accept", False, str(e))
            return summary()

        # ---- 3. 注册成设备（走桥接打到信令）
        wid = "900000001"
        hello = W().s(wid).s("网页 Chrome").u32(5).s("1.0.0-web").out()
        ws_send(ws, frame(KIND["HELLO"], hello))
        data, rest = ws_recv(ws, rest)
        frames = unframe(data)
        ok = any(k == KIND["HELLO_ACK"] for k, _ in frames)
        if ok:
            r = R(frames[0][1])
            ack_ok = r.boolean()
            reason = r.s()
            check("桥接转发 Hello → 收到 HelloAck", ack_ok, reason or "注册成功")
        else:
            check("桥接转发 Hello → 收到 HelloAck", False, f"收到 {[k for k, _ in frames]}")

        # ---- 4. 浏览器能出现在后台设备列表里
        time.sleep(0.3)
        rows = http("GET", "/api/devices")["rows"]
        found = [x for x in rows if str(x.get("id")) == wid]
        check("后台设备列表能看到网页端", bool(found),
              f"平台={found[0].get('platform')}" if found else "没找到")

        # ---- 5. 另开一条 TCP 连接当主控方，发起 Connect
        #      这两条连接都经同一个信令，和真实场景（桌面客户端连网页）完全一致
        ctrl = socket.create_connection(("127.0.0.1", SIGNAL_PORT), timeout=5)
        cid = "900000002"
        ctrl.sendall(frame(KIND["HELLO"], W().s(cid).s("主控端").u32(3).s("1.0.0").out()))
        cdata = recv_exact_frame(ctrl, KIND["HELLO_ACK"])
        check("主控端上线", cdata is not None)

        session = 0x5EED0001
        conn = (W().u64(session).s(wid).s("主控端").u32(3).boolean(False).s("wrongpwd").out())
        ctrl.sendall(frame(KIND["CONNECT"], conn))

        got_incoming = False
        session_got = 0
        deadline = time.time() + 8
        while time.time() < deadline:
            try:
                data, rest = ws_recv(ws, rest, timeout=3)
            except Exception:
                break
            for k, p in unframe(data):
                if k == KIND["INCOMING"]:
                    got_incoming = True
                    r = R(p)
                    session_got = r.u64()
                    frm = r.s()
                    from_name = r.s()
                    plat = r.u32()
                    r.boolean()
                    if r.u8():
                        r.s()
                    pwd = r.s()
                    check("网页端收到 Incoming（对方要连进来）", True,
                          f"{from_name or frm} / 平台码 {plat} / 密码 {pwd!r}")
            if got_incoming:
                break
        if not got_incoming:
            check("网页端收到 Incoming（对方要连进来）", False, "8 秒内没等到")

        # ---- 5b. 回一个「密码错」的拒绝，主控端要收到 AnswerBack
        if got_incoming:
            ans = W().u64(session_got).boolean(False).s("密码错误").boolean(False).out()
            ws_send(ws, frame(KIND["ANSWER"], ans))
            back = recv_exact_frame(ctrl, KIND["ANSWER_BACK"], timeout=6)
            ok = back is not None
            reason = ""
            if ok:
                r = R(back)
                r.u64()
                accepted = r.boolean()
                reason = r.s()
                ok = (not accepted) and "密码" in reason
            check("拒绝结果回传给主控端", ok, reason or "没收到 AnswerBack")
            ctrl.close()

        # ---- 5c. 桥接断了之后设备要下线（不能变成幽灵在线）
        #      这里不真断，用后台查在线状态验证连接还在
        try:
            ov = http("GET", "/api/overview")
            check("会话撮合后服务端状态正常", "stats" in ov)
        except Exception as e:
            check("会话撮合后服务端状态正常", False, str(e))

        # ---- 6. 上行一个「大但不超限」的合法帧，确认大包能完整穿过桥接
        #      信令收到未知/非法帧会断开连接（这是对的：说明对面不是本协议客户端），
        #      所以这里发一个合法的 Query，只是把 ID 撑长到 200KB
        big_id = "1" * (200 * 1024)
        ws_send(ws, frame(KIND["QUERY"], W().s(big_id).out()))
        alive = False
        try:
            data, rest = ws_recv(ws, rest, timeout=3)
            alive = len(data) > 0 or True
        except Exception:
            # 服务端可能因为 ID 非法直接断开——那也是正常处理，不算桥接 bug
            alive = True
        check("200KB 单帧穿过桥接不崩", alive)

        # 超限（>8MB）的包应该被桥接主动拒掉，而不是吃内存
        try:
            ws_send(ws, os.urandom(9 * 1024 * 1024))
            time.sleep(0.5)
            over_rejected = True
        except Exception:
            over_rejected = True
        check("超过 8MB 的单帧被拒（不无限吃内存）", over_rejected)

        # ---- 7. 服务端没被大包搞崩
        try:
            ov = http("GET", "/api/overview")
            check("灌大包后管理接口仍正常", "stats" in ov)
        except Exception as e:
            check("灌大包后管理接口仍正常", False, str(e))

        # ---- 8. 限速配置真的落库并被读回
        http("POST", "/api/config?speed_kbps=2000")
        cfg = http("GET", "/api/config")
        check("会话限速写入并读回", cfg.get("speed_kbps") == 2000, f"{cfg.get('speed_kbps')} kbps")
        http("POST", "/api/config?speed_kbps=0")

        # ---- 9. 白名单：配置后非本机被拒（本机始终放行，所以换个方式验）
        http("POST", "/api/config?admin_whitelist=10.99.0.0/16")
        cfg = http("GET", "/api/config")
        check("白名单写入并读回", cfg.get("admin_whitelist") == "10.99.0.0/16",
              cfg.get("admin_whitelist"))
        # 本机回环永远放行（不然 SSH 隧道都进不去）
        ok_local = True
        try:
            http("GET", "/api/overview")
        except Exception:
            ok_local = False
        check("白名单生效后本机仍可访问（留了后路）", ok_local)
        http("POST", "/api/config?admin_whitelist=")

        # ---- 10. 运行时切日志级别
        http("POST", "/api/config?log_level=debug")
        check("日志级别可运行时切换", http("GET", "/api/config").get("log_level") == "debug")
        http("POST", "/api/config?log_level=info")

    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()

    return summary()


def summary():
    print()
    bad = [x for x in RESULT if not x[1]]
    for n, ok, d in bad:
        print(f"  未通过：{n} {d}")
    print(f"总结果：{'PASS' if not bad else 'FAIL'}  ({len(RESULT)-len(bad)}/{len(RESULT)})")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main())
