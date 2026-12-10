#!/usr/bin/env python3
"""服务端管理功能回归。

覆盖后台配置、设备详情、遗留用量查询与历史数据。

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
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("QINGZHOU_SERVER_EXE", f"{ROOT}/server/qzoj/target/release/qzoj-server")
API = 18091
SIG = 21136
RELAY = 21137
TOKEN = "test-admin-token"

RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


def call(path, method="GET", body=None, authenticated=True):
    req = urllib.request.Request(
        f"http://127.0.0.1:{API}{path}",
        method=method,
        data=body.encode() if body else None,
        headers={"Authorization": f"Bearer {TOKEN}"} if authenticated else {},
    )
    try:
        response = urllib.request.urlopen(req, timeout=5)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        raw = response.read().decode()
        return response.status, (json.loads(raw) if raw.strip().startswith(("{", "[")) else raw)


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
        QZOJ_SPEED_KBPS="1",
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
        check("GET /api/config", st == 200 and "admin_whitelist" in cfg)
        check("配置已移除流量开关与限速", not {"unlimited", "speed_kbps", "trial_gb"} & cfg.keys())
        check("日志级别可配", cfg.get("log_level") == "debug", cfg.get("log_level"))
        check("后台仍需要认证", call("/api/config", authenticated=False)[0] == 401)
        st, cfg = call("/api/config?admin_whitelist=127.0.0.1", "POST")
        check("白名单仍可读写", st == 200 and cfg.get("admin_whitelist") == "127.0.0.1")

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
            ("111222333", 1, 5_000_000_042, 0, 0, now),
        )
        db.executemany("INSERT OR REPLACE INTO settings(k,v) VALUES(?,?)", [
            ("unlimited", "0"), ("speed_kbps", "1"),
        ])
        db.execute(
            "INSERT INTO sessions(sid,from_id,to_id,started_at,relayed_bytes,transport) VALUES(?,?,?,?,?,'relay')",
            (17, "111222333", "333222111", now, 300),
        )
        db.executemany("INSERT INTO relay_log(sid,bytes,kbps,billable,at) VALUES(17,?,1,?,?)", [
            (100, 1, now), (200, 0, now),
        ])
        db.commit()
        db.close()

        # ---- 3. 设备详情及历史统计 ----
        st, d = call("/api/devices/111222333")
        check("GET /api/devices/:id", st == 200 and d.get("name") == "测试机")
        check("设备历史转发量保留", d.get("relayed_bytes") == 300)
        st, devices = call("/api/devices")
        check("设备列表显示实际中继用量", st == 200 and devices["rows"][0]["used_bytes"] == 300)
        st, overview = call("/api/overview")
        check("后台统计涵盖全部实际流量", st == 200 and overview["stats"]["relay_bytes_today"] == 300)
        check("小时图包含最新流量", sum(bucket["bytes"] for bucket in overview["hourly"]) == 300)

        # ---- 4. 旧接口保留读兼容，过时写入失效 ----
        st, u = call("/api/client/usage?id=111222333", authenticated=False)
        check("额度耗尽的旧客户端可查询", st == 200 and u["unlimited"] is True and u["over"] is False)
        check("遗留账本数值保留", u["trial_used"] == 5_000_000_042 and u["total_left"] == 0)
        check("配额写接口已移除", call("/api/devices/111222333/quota?trial_gb=20", "POST")[0] == 404)
        check("流量发放接口已移除", call("/api/devices/111222333/grant?gb=10", "POST")[0] == 404)
        call("/api/config?unlimited=1&speed_kbps=100", "POST")
        with sqlite3.connect(os.path.join(tmp, "t.db")) as db:
            settings = dict(db.execute("SELECT k,v FROM settings WHERE k IN ('unlimited','speed_kbps')"))
            check("遗留设置不会被旧字段重写", settings == {"unlimited": "0", "speed_kbps": "1"})

        # ---- 5. 日志 ----
        p.terminate()
        out, _ = p.communicate(timeout=5)
        check("启动日志说明内置中继策略", "内置中继不限速、不限流量" in out)
        check("debug 日志可输出", "DEBUG" in out or "Hello 详情" in out)

        # ---- 6. 数据库迁移幂等 ----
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
