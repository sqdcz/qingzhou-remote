#!/usr/bin/env python3
"""私有本机集成夹具，四个真实服务进程各使用独立临时数据库。

运行前编译 server/qzoj 的 qzoj-server。所有连接限定到回环地址，
退出时仅终止本脚本创建的进程。
"""
import argparse
import contextlib
import importlib.util
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[1]
SERVER = ROOT / "server/qzoj/target/release" / (
    "qzoj-server.exe" if os.name == "nt" else "qzoj-server")
HOST = "127.0.0.1"


def available_ports(count):
    with contextlib.ExitStack() as stack:
        listeners = []
        for _ in range(count):
            listener = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_STREAM))
            listener.bind((HOST, 0))
            listeners.append(listener)
        return [listener.getsockname()[1] for listener in listeners]


def reachable(port):
    try:
        with socket.create_connection((HOST, port), timeout=0.2):
            return True
    except OSError:
        return False


def start_node(stack, binary, directory, name, role, port, extra):
    # 忽略用户环境中可能指向实际部署的 QZOJ 配置。
    environment = {key: value for key, value in os.environ.items()
                   if not key.startswith("QZOJ_")}
    environment.update({
        "QZOJ_LISTEN": HOST,
        "QZOJ_PUBLIC": HOST,
        "QZOJ_DB": str(directory / (name + ".db")),
        "QZOJ_SECRET": secrets.token_hex(32),
        "QZOJ_ADMIN_TOKEN": secrets.token_hex(32),
        "QZOJ_" + role.upper() + "_PORT": str(port),
        **extra,
    })
    log_path = directory / (name + ".log")
    log = stack.enter_context(log_path.open("wb"))
    process = subprocess.Popen([str(binary), role], cwd=str(directory),
                               env=environment, stdout=log, stderr=subprocess.STDOUT)
    stack.callback(stop_node, process)
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if process.poll() is not None:
            break
        if reachable(port):
            return process
        time.sleep(0.05)
    log.flush()
    raise RuntimeError("{} startup failed: {}".format(name, log_path.read_text(errors="replace")))


def stop_node(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def require(condition, name):
    print("[{}] {}".format("PASS" if condition else "FAIL", name), flush=True)
    if not condition:
        raise AssertionError(name)


def check_signal_registration(stack, port, device_id):
    # Reuse the project's existing synthetic client handshake fixture.
    spec = importlib.util.spec_from_file_location("local_relay_check", ROOT / "scripts/relay-check.py")
    fixture = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(fixture)
    fixture.SIGNAL_PORT = port
    connection, registered_id = fixture.hello(device_id)
    stack.callback(connection.close)
    require(registered_id == device_id, "synthetic device registration on port " + str(port))


def wait_for_accounting_schema(process, db_path):
    deadline = time.monotonic() + 15
    uri = db_path.as_uri() + "?mode=ro"
    while process.poll() is None and time.monotonic() < deadline:
        try:
            with contextlib.closing(sqlite3.connect(uri, uri=True, timeout=0.2)) as db:
                table = db.execute("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?",
                                   ("community_relay_usage",)).fetchone()
                if table is not None:
                    return True
        except sqlite3.OperationalError:
            # The worker may still be creating or migrating its database.
            pass
        time.sleep(0.05)
    return False


def check_processes(binary):
    ports = available_ports(4)
    with tempfile.TemporaryDirectory(prefix="qz-mesh-private-") as temp:
        directory = Path(temp)
        with contextlib.ExitStack() as stack:
            relays_config = [{"id": "fixture-" + str(i),
                              "addr": HOST + ":" + str(port),
                              "key": secrets.token_hex(32)} for i, port in enumerate(ports[2:])]
            config_path = directory / "relays.json"
            config_path.write_text(json.dumps(relays_config), encoding="utf-8")
            signals = [start_node(stack, binary, directory, "signal-" + str(i),
                                  "signal", port, {"QZOJ_COMMUNITY_RELAYS": str(config_path)})
                       for i, port in enumerate(ports[:2])]
            relays = [start_node(stack, binary, directory, "relay-" + str(i), "relay", port,
                                 {"QZOJ_RELAY_ID": config["id"], "QZOJ_RELAY_KEY": config["key"],
                                  "QZOJ_RELAY_MAX_SESSIONS": "1", "QZOJ_RELAY_MAX_KBPS": "128"})
                      for i, (port, config) in enumerate(zip(ports[2:], relays_config))]
            for i, relay in enumerate(relays):
                db_path = directory / ("relay-" + str(i) + ".db")
                require(wait_for_accounting_schema(relay, db_path),
                        "community accounting table initialized in relay " + str(i))
            require(len({process.pid for process in signals + relays}) == 4,
                    "four distinct private server processes")
            require(all(reachable(port) for port in ports), "four local listeners ready")
            check_signal_registration(stack, ports[0], "991100001")
            check_signal_registration(stack, ports[1], "991100001")
            stop_node(signals[0])
            require(not reachable(ports[0]), "stopped signal listener is closed")
            require(reachable(ports[1]), "second signal listener survives")
            check_signal_registration(stack, ports[1], "991100002")
            stop_node(relays[0])
            require(not reachable(ports[2]), "stopped relay listener is closed")
            require(reachable(ports[3]), "second relay listener survives")


def cargo_test_command(cargo, manifest, target_dir):
    command = [cargo, "test", "--manifest-path", str(ROOT / manifest)]
    if target_dir is not None:
        command.extend(["--target-dir", str(target_dir)])
    return command


def run_exact_test(cargo, manifest, name, target_dir=None, target=("--lib",)):
    command = cargo_test_command(cargo, manifest, target_dir) + [*target, name]
    listing = subprocess.run(command + ["--", "--exact", "--list"], cwd=str(ROOT),
                            text=True, stdout=subprocess.PIPE, check=True)
    require(name + ": test" in listing.stdout.splitlines(), "registered regression " + name)
    subprocess.run(command + ["--", "--exact"], cwd=str(ROOT), check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, default=SERVER)
    parser.add_argument("--cargo", default="cargo")
    for component in ("server", "shared", "native", "android"):
        parser.add_argument("--" + component + "-target-dir", type=Path,
                            help="reuse an existing " + component + " Cargo build directory")
    args = parser.parse_args()
    binary = args.server.resolve(strict=True)
    check_processes(binary)
    shared_command = cargo_test_command(args.cargo, "shared/Cargo.toml", args.shared_target_dir)
    subprocess.run(shared_command + ["--features", "directory-fetch", "--test", "mesh_directory_security"],
                   cwd=str(ROOT), check=True)
    run_exact_test(args.cargo, "server/qzoj/Cargo.toml",
                   "community::tests::community_worker_enforces_capacity_and_meters_forwarded_bytes",
                   args.server_target_dir)
    run_exact_test(args.cargo, "server/qzoj/Cargo.toml",
                   "signal::reconnect_tests::probes_rank_common_paths_and_ignore_stale_or_duplicate_reports",
                   args.server_target_dir)
    run_exact_test(args.cargo, "server/qzoj/Cargo.toml",
                   "signal::community_route_tests::paired_probe_routes_use_capacity_and_fall_back_within_deadline",
                   args.server_target_dir)
    run_exact_test(args.cargo, "client/native/Cargo.toml",
                   "net::signal_pool::tests::dual_signals_send_one_approval_and_survive_primary_loss",
                   args.native_target_dir, ("--bin", "qingzhou-native"))
    run_exact_test(args.cargo, "client/android-core/Cargo.toml",
                   "tests::node_routing_queries_presence_and_requests_approval_once", args.android_target_dir)


if __name__ == "__main__":
    main()
