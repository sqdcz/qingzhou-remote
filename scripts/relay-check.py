#!/usr/bin/env python3
"""跨网中继：真连一遍，验证「手机在外网连家里电脑」这条唯一没测过的路。

之前所有测试主控和被控都在同一台机器，走 127.0.0.1 直连就成功了，
完全没覆盖「直连失败 → 双方经中继配对」这段——而这正是安卓主控连
Windows 被控、两边不在同一局域网时的实际路径。

这个脚本扮演信令的两个客户端 + 中继的两个对端，验证：

  1. 主控发 RelayRequest 后，服务端给【主控和被控都】发了 RelayGrant
     （修之前只发主控，被控根本不知道要来配对 → 主控一直转圈）
  2. 两份 grant 的 session / token 一致，as_host 标志正确
  3. 双方拿 token 进中继，一个 initiator=true、一个 false，能配对成功
  4. 两边都收到 waiting=false，且能通过中继双向传数据

跑法：python3 scripts/relay-check.py
前置：server/qzoj 已 cargo build --release（必须含中继双发的修复）
"""

import os
import socket
import struct
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SERVER = os.path.join(ROOT, "server/qzoj/target/release/qzoj-server")

SIGNAL_PORT = 21946
RELAY_PORT = 21947
API_PORT = 18091
DB = "/tmp/qz-relay-test.db"
ADMIN_TOKEN = "relay-token"

KIND = {
    "Hello": 1, "HelloAck": 2, "Heartbeat": 3, "Query": 4, "QueryAck": 5,
    "Connect": 6, "Incoming": 7, "Answer": 8, "AnswerBack": 9,
    "Candidates": 10, "RelayRequest": 11, "RelayGrant": 12,
    "RelayUsage": 13, "RelayAuth": 14, "DataPortQuery": 15, "DataPortAck": 16,
}

RESULT = []


def check(name, ok, detail=""):
    RESULT.append((name, bool(ok)))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def w_u16(v):
    return struct.pack("<H", v)


def w_u32(v):
    return struct.pack("<I", v)


def w_u64(v):
    return struct.pack("<Q", v)


def w_u8(v):
    return b"\x01" if v else b"\x00"


def w_str(s):
    b = s.encode("utf-8")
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
                if n > 32 * 1024 * 1024:
                    raise RuntimeError("坏帧长度")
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

    def wait(self, kinds, timeout=8.0):
        end = time.time() + timeout
        while time.time() < end:
            k, p = self.next_frame(timeout=1.0)
            if k is None:
                continue
            if k in kinds:
                return k, p
        return None, None

    def send(self, kind, payload):
        self.s.sendall(encode(kind, payload))

    def close(self):
        try:
            self.s.close()
        except OSError:
            pass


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
    p = subprocess.Popen(
        [SERVER], env=env,
        stdout=open("/tmp/qz-relay-server.log", "wb"), stderr=subprocess.STDOUT,
    )
    for _ in range(80):
        try:
            with socket.create_connection(("127.0.0.1", SIGNAL_PORT), timeout=0.5):
                return p
        except OSError:
            time.sleep(0.15)
    p.kill()
    raise SystemExit("服务端起不来（先编 server/qzoj）")


def hello(dev_id, platform=3):
    """注册一个客户端，返回 (Conn, 自己的 id)"""
    s = socket.create_connection(("127.0.0.1", SIGNAL_PORT), timeout=5)
    c = Conn(s, dev_id)
    # Hello = id + name + platform(u32) + version，别多塞 bool
    payload = w_str(dev_id) + w_str("测试机") + w_u32(platform) + w_str("1.0.0")
    c.send(KIND["Hello"], payload)
    k, p = c.wait([KIND["HelloAck"]], timeout=5)
    if k is None or not p or p[0] == 0:
        raise SystemExit(f"{dev_id} 注册失败")
    # HelloAck = ok(bool) + reason + server_time + observed，不含自己的 id；
    # 服务端就是用 Hello 里填的 id 当设备号，直接返回它。
    return c, dev_id


def parse_grant(payload):
    o = 0
    session, o = r_u64(payload, o)
    ok = payload[o] != 0
    o += 1
    reason, o = r_str(payload, o)
    relay, o = r_str(payload, o)
    token, o = r_str(payload, o)
    as_host = payload[o] != 0 if o < len(payload) else False
    return {
        "session": session, "ok": ok, "reason": reason,
        "relay": relay, "token": token, "as_host": as_host,
    }


def relay_auth(session, token, initiator, timeout=8.0):
    """连到中继并握手，返回 (Conn, ack字典)"""
    s = socket.create_connection(("127.0.0.1", RELAY_PORT), timeout=5)
    c = Conn(s, "relay")
    payload = w_u64(session) + w_str(token) + w_u8(initiator)
    c.send(KIND["RelayAuth"], payload)
    k, p = c.wait([KIND["RelayAuth"]], timeout=timeout)
    if k is None:
        return c, None
    o = 0
    ok = p[o] != 0
    o += 1
    reason, o = r_str(p, o)
    waiting = p[o] != 0 if o < len(p) else False
    return c, {"ok": ok, "reason": reason, "waiting": waiting}


def drain(c):
    """配对成功后中继里可能先有一帧 waiting ack 残留，清掉"""
    k, p = c.next_frame(timeout=1.0)
    return k, p


def main():
    srv = start_server()
    master = slave = rm = rs = None
    try:
        print("== 跨网中继配对（直连失败后的唯一退路） ==")
        master, master_id = hello("991100001", platform=2)
        slave, slave_id = hello("992200002", platform=1)
        check("主控与被控都注册成功", bool(master_id and slave_id),
              f"主控={master_id} 被控={slave_id}")

        session = 20261203001
        # 主控申请中继：target 填被控的 id
        master.send(KIND["RelayRequest"], w_u64(session) + w_str(slave_id))

        # 关键断言：服务端要给【双方】都发 RelayGrant
        km, pm = master.wait([KIND["RelayGrant"]], timeout=8)
        ks, ps = slave.wait([KIND["RelayGrant"]], timeout=8)
        check("服务端给主控回了 RelayGrant", km is not None)
        check("服务端给被控也回了 RelayGrant（修复点）", ks is not None,
              "之前只发主控，被控不来配对，手机一直转圈")
        if pm is None or ps is None:
            raise SystemExit("拿不到 grant，后续无法验证")

        gm, gs = parse_grant(pm), parse_grant(ps)
        check("两份 grant 都 ok", gm["ok"] and gs["ok"],
              f"主控={gm['reason']} 被控={gs['reason']}")
        check("两份 grant 的 session 一致",
              gm["session"] == gs["session"] == session,
              f"{gm['session']} / {gs['session']}")
        check("两份 grant 的 token 一致", gm["token"] == gs["token"])
        check("主控 grant.as_host=false", gm["as_host"] is False)
        check("被控 grant.as_host=true", gs["as_host"] is True)

        # 双方拿 token 进中继。主控 initiator=true，被控 initiator=false。
        # 被控先连，先挂起等主控；主控再连，触发配对。
        rs, ack_s = relay_auth(session, gs["token"], False, timeout=8)
        check("被控先进中继（waiting=true）",
              ack_s is not None and ack_s["ok"] and ack_s["waiting"],
              str(ack_s))

        rm, ack_m = relay_auth(session, gm["token"], True, timeout=8)
        check("主控进中继配对成功（waiting=false）",
              ack_m is not None and ack_m["ok"] and not ack_m["waiting"],
              str(ack_m))

        # 说明：先到的一方（被控）挂进 waiting map 后就直接进 pipe 了，
        # 服务端不会再给它写第二个 ack——所以这里不检查被控的 ack，
        # 用下面的「双向数据能穿透」来证明它确实配上了。

        # 双向传数据：中继对收到的帧会原样转发给对端
        ping = b"PING-from-master"
        rm.send(KIND["Heartbeat"], ping)
        kd, pd = rs.wait([KIND["Heartbeat"]], timeout=6)
        check("主控→被控经中继送达", kd == KIND["Heartbeat"] and pd == ping,
              f"收到 {kd} / {pd!r}")

        pong = b"PONG-from-host"
        rs.send(KIND["Heartbeat"], pong)
        kd2, pd2 = rm.wait([KIND["Heartbeat"]], timeout=6)
        check("被控→主控经中继送达", kd2 == KIND["Heartbeat"] and pd2 == pong,
              f"收到 {kd2} / {pd2!r}")

        ok = all(v for _, v in RESULT)
        print(f"\n总结果：{sum(1 for _, v in RESULT if v)}/{len(RESULT)} "
              + ("全部通过" if ok else "有失败"))
        return 0 if ok else 1
    finally:
        for c in (master, slave, rm, rs):
            if c:
                c.close()
        srv.terminate()
        try:
            srv.wait(timeout=5)
        except subprocess.TimeoutExpired:
            srv.kill()


if __name__ == "__main__":
    sys.exit(main())
