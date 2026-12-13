#!/usr/bin/env python3
"""Run a loopback-only two-session profile check against a qzoj-server binary."""
import os
import runpy
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

request = runpy.run_path(str(Path(__file__).with_name("account-mail-check.py")))["request"]
PROFILE = "/account/profile"


def exercise(port, keys):
    def login(name, scope="devices:read profiles:sync"):
        status, grant = request(port, "/account/device/start", {"scope": scope})
        assert status == 200
        approval = dict(scope=scope, user_code=grant["user_code"], account=name, login_key=keys[name], decision="approve")
        assert request(port, "/account/device/approve", approval)[0] == 200
        status, session = request(port, "/account/device/token", {"device_code": grant["device_code"]})
        assert status == 200 and session["scope"] == scope and session["account"] == name
        return session["access_token"]

    def fetch(token):
        return request(port, PROFILE, token=token)

    def save(token, revision, profile):
        return request(port, PROFILE, dict(base_revision=revision, profile=profile), token)

    first, second = login("alice"), login("alice")
    other, reader = login("bob"), login("alice", "devices:read")
    empty = (200, dict(revision=0, profile=None))
    assert first != second and fetch(first) == fetch(second) == empty
    profile = dict(version=1, name="双端节点", signals=["a.example.test:21116", "b.example.test:21116"],
                   relays=["r.example.test:21117", "s.example.test:21117"],
                   sunshine_hosts=["192.168.0.7:47984", "game.example.test:47989"])
    policies = [dict(mode="automatic"), dict(mode="ordered"),
                dict(mode="locked_signal", address=profile["signals"][1]),
                dict(mode="forced_relay", address=profile["relays"][1])]
    for base, policy in enumerate(policies):
        value = dict(profile, policy=policy)
        expected = (200, dict(revision=base + 1, profile=value))
        assert save(first, base, value) == expected
        assert fetch(second) == expected
        assert save(second, base, dict(value, name="stale")) == (409, dict(error="revision_conflict", revision=base + 1))
        assert fetch(first) == expected
        first, second = second, first
    print("PASS two sessions, all four policies, signals, relays, Sunshine, stale writes")
    assert fetch(other) == empty
    assert fetch(reader)[0] == save(reader, 4, value)[0] == 403
    assert fetch(None)[0] == 401
    for extra in [dict(password="fixture"), dict(policy=dict(mode="automatic", token="fixture")),
                  dict(sunshine_hosts=["user:fixture@host.example.test:47989"])]:
        assert save(first, 4, dict(value, **extra))[0] == 400
    assert fetch(second) == expected
    legacy = value.copy()
    del legacy["sunshine_hosts"]
    assert save(other, 0, legacy) == fetch(other) == (200, dict(revision=1, profile=legacy))
    assert fetch(login("alice")) == expected
    print("PASS privacy, account isolation, fresh login, legacy default")


def main(executable):
    binary = str(Path(executable).resolve(strict=True))
    with tempfile.TemporaryDirectory() as folder, socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
        env = {k: v for k, v in os.environ.items() if not k.startswith("QZOJ_")}
        env.update(QZOJ_LISTEN="127.0.0.1", QZOJ_API_PORT=str(port), QZOJ_DB=str(Path(folder) / "test.db"),
                   QZOJ_ADMIN_TOKEN="local-fixture-not-a-production-key", NO_PROXY="127.0.0.1")
        os.environ["NO_PROXY"] = "127.0.0.1"
        keys = {name: subprocess.check_output([binary, "account", "create", name], cwd=folder, env=env,
                                              text=True, encoding="utf-8").strip() for name in ("alice", "bob")}
        reservation.close()
        server = subprocess.Popen([binary, "api"], cwd=folder, env=env, stdout=subprocess.DEVNULL)
        try:
            for _ in range(60):
                if server.poll() is not None:
                    raise RuntimeError("Local API exited")
                try:
                    if request(port, "/account/activate")[0] == 200:
                        break
                except OSError:
                    pass
                time.sleep(.2)
            else:
                raise RuntimeError("Local API unavailable")
            exercise(port, keys)
        finally:
            server.terminate()
            server.wait(timeout=10)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Assertions must be enabled")
    main(sys.argv[1])
