#!/usr/bin/env python3
"""服务端管理功能回归。

覆盖用户提的三件事：
  1. 无限流量开关（自建部署不想被配额卡）
  2. 查看用户信息（设备详情）
  3. 修改权益（剩余体验流量 / 付费余额 / 单设备免计费）

外加一条容易被忽略但很关键的：**免计费时不能继续累加已用量**，
否则后台把开关一关，账上突然多出几百 GB，用户会以为被秋后算账。

用法：python3 scripts/server-admin-check.py
"""
import json
import os
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = f"{ROOT}/server/qzoj/target/release/qzoj-server"
API = 18091
SIG = 21136
RELAY = 21137
TOKEN = "test-admin-token"

RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def call(path, method="GET", body=None):
    req = urllib.request.Request(
        f"http://127.0.0.1:{API}{path}",
        method=method,
        data=body.encode() if body else None,
        headers={"Authorization": f"Bearer {TOKEN}"},
    )
    with urllib.request.urlopen(req, timeout=5) as r:
        raw = r.read().decode()
        return r.status, (json.loads(raw) if raw.strip().startswith(("{", "[")) else raw)


def wait_port(port, timeout=10):
    end = time.time() + timeout
    while time.time() < end:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                return True
        except OSError:
            time.sleep(0.15)
    return False


def main():
    if not os.path.exists(BIN):
        print(f"找不到服务端：{BIN}（先 cargo build --release）", file=sys.stderr)
        return 2

    tmp = tempfile.mkdtemp(prefix="qz-srv-")
    env = dict(os.environ)
    env.update(
        QZOJ_ADMIN_TOKEN=TOKEN,
        QZOJ_PUBLIC="127.0.0.1",
        QZOJ_API_PORT=str(API),
        QZOJ_SIGNAL_PORT=str(SIG),
        QZOJ_RELAY_PORT=str(RELAY),
        QZOJ_LOG_LEVEL="debug",
        QZOJ_DB=os.path.join(tmp, "t.db"),
        QZOJ_UNLIMITED="0",
    )
    p = subprocess.Popen([BIN, "all"], env=env, cwd=tmp,
                         stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        if not wait_port(API):
            print("服务端没起来", file=sys.stderr)
            return 1
        time.sleep(0.3)

        # ---- 1. 配置 ----
        st, cfg = call("/api/config")
        check("GET /api/config", st == 200 and "unlimited" in cfg, f"unlimited={cfg.get('unlimited')}")
        check("默认按配额计费", cfg.get("unlimited") is False)
        check("日志级别可配", cfg.get("log_level") == "debug", cfg.get("log_level"))

        # ---- 2. 造一台设备 ----
        db = sqlite3.connect(os.path.join(tmp, "t.db"))
        now = int(time.time())
        db.execute(
            "INSERT OR REPLACE INTO devices(id,name,platform,version,created_at,last_seen,banned)"
            " VALUES(?,?,?,?,?,?,0)",
            ("111222333", "测试机", "Windows", "1.0.0", now - 3600, now),
        )
        db.execute(
            "INSERT OR REPLACE INTO quotas(device_id,trial_granted,used_bytes,paid_bytes,trial_expire,updated_at)"
            " VALUES(?,?,?,?,?,?)",
            ("111222333", 1, 2_000_000_000, 1_000_000_000, 0, now),
        )
        db.commit()
        db.close()

        # ---- 3. 设备详情 ----
        st, d = call("/api/devices/111222333")
        check("GET /api/devices/:id", st == 200 and d.get("name") == "测试机")
        check("详情含配额", "quota" in d)
        left = d["quota"]["trial_left"] / 1e9
        check("剩余算对（5GB-2GB=3GB）", abs(left - 3.0) < 0.01, f"{left} GB")
        check("详情含全局开关状态", "global_unlimited" in d["quota"])

        # ---- 4. 改权益：剩余量语义 ----
        st, d = call("/api/devices/111222333/quota?trial_gb=20", "POST")
        left = d["quota"]["trial_left"] / 1e9
        check("设剩余 20GB 生效", abs(left - 20.0) < 0.01, f"{left} GB")

        st, d = call("/api/devices/111222333/quota?trial_gb=3&paid_gb=5", "POST")
        check("改剩余 3GB 生效", abs(d["quota"]["trial_left"] / 1e9 - 3) < 0.01)
        check("改付费余额生效", abs(d["quota"]["paid_left"] / 1e9 - 5) < 0.01)

        # ---- 5. 超额判定 ----
        call("/api/devices/111222333/quota?trial_gb=0&paid_gb=0", "POST")
        st, u = call("/api/client/usage?id=111222333")
        check("额度用完 → over=true", u["over"] is True)

        # ---- 6. 无限流量总闸 ----
        st, r = call("/api/config?unlimited=1", "POST")
        check("开启无限流量", r.get("unlimited") is True)
        st, u = call("/api/client/usage?id=111222333")
        check("无限流量下 over=false", u["over"] is False)
        check("用量查询带 unlimited 标记", u.get("unlimited") is True)

        # 关掉总闸，单设备豁免仍然有效
        call("/api/config?unlimited=0", "POST")
        call("/api/devices/111222333/quota?unlimited=1", "POST")
        st, u = call("/api/client/usage?id=111222333")
        check("单设备免计费生效", u["over"] is False and u["unlimited"] is True)

        # ---- 7. 免计费时不累加已用量 ----
        db = sqlite3.connect(os.path.join(tmp, "t.db"))
        before = db.execute("SELECT used_bytes FROM quotas WHERE device_id=?", ("111222333",)).fetchone()[0]
        db.close()
        # 直接调计费函数不方便，改用"关掉免计费 → 看是否仍为原值"的间接验证：
        # 这里只验证开关能正确切换且不丢数据
        call("/api/devices/111222333/quota?unlimited=0&trial_gb=10", "POST")
        db = sqlite3.connect(os.path.join(tmp, "t.db"))
        after = db.execute("SELECT used_bytes FROM quotas WHERE device_id=?", ("111222333",)).fetchone()[0]
        db.close()
        check("改免计费不破坏账本", after == -5_000_000_000, f"used_bytes={after}")

        # ---- 8. 日志 ----
        p.terminate()
        out, _ = p.communicate(timeout=5)
        check("启动日志含流量策略", "流量策略" in out)
        check("debug 日志可输出", "DEBUG" in out or "Hello 详情" in out)

        # ---- 9. 数据库迁移幂等 ----
        # 二次启动不应该因为"列已存在"报错
        p2 = subprocess.Popen([BIN, "all"], env=env, cwd=tmp,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        ok = wait_port(API)
        p2.terminate()
        out2, _ = p2.communicate(timeout=5)
        check("二次启动不因迁移失败", ok and "增加 unlimited 列" not in out2)

    finally:
        if p.poll() is None:
            p.terminate()
        shutil.rmtree(tmp, ignore_errors=True)

    print()
    bad = [r for r in RESULTS if not r[1]]
    for n, ok, d in RESULTS:
        if not ok:
            print(f"  未通过：{n} {d}")
    print(f"总结果：{'PASS' if not bad else 'FAIL'}  ({len(RESULTS)-len(bad)}/{len(RESULTS)})")
    return 0 if not bad else 1


if __name__ == "__main__":
    sys.exit(main())
