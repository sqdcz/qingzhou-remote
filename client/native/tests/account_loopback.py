"""Exercise the Windows native client, installed Edge, and a local qzoj-server.

Requires Python 3.8+, websocket-client, and the native Rust test executable from
cargo test --no-run. Run with the paths to qzoj-server.exe and the test executable.
The gateway, database, browser profile, and account are isolated per run.
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import time
from contextlib import ExitStack, closing
from pathlib import Path
from urllib.request import urlopen

import websocket


def free_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def wait_for(check):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        try:
            value = check()
            if value:
                return value
        except (OSError, ValueError, StopIteration):
            pass
        time.sleep(0.1)
    raise TimeoutError('Local service or browser page did not become ready')


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


class BrowserPage:
    def __init__(self, stack, edge, profile):
        port = free_port()
        proc = subprocess.Popen([
            edge, '--headless=new', '--disable-gpu', '--disable-extensions', '--no-first-run',
            '--remote-debugging-address=127.0.0.1', f'--remote-debugging-port={port}',
            f'--user-data-dir={profile}', 'about:blank',
        ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        stack.callback(stop, proc)

        def find_page():
            with urlopen(f'http://127.0.0.1:{port}/json', timeout=1) as response:
                return next(tab for tab in json.load(response) if tab['type'] == 'page')

        page = wait_for(find_page)
        self.ws = websocket.create_connection(page['webSocketDebuggerUrl'], suppress_origin=True, timeout=8)
        stack.callback(self.ws.close)

    def command(self, method, params):
        self.ws.send(json.dumps({'id': 1, 'method': method, 'params': params}))
        while True:
            reply = json.loads(self.ws.recv())
            if reply.get('id') == 1:
                if 'error' in reply:
                    raise RuntimeError(f'Browser command {method} failed')
                return reply['result']

    def evaluate(self, expression):
        reply = self.command('Runtime.evaluate', {'expression': expression, 'returnByValue': True})
        return reply['result'].get('value')

    def submit(self, page, fields, decision):
        self.command('Page.navigate', {'url': page})
        wait_for(lambda: self.evaluate('location.href === ' + json.dumps(page) +
                                       " && document.querySelector('button:enabled') !== null"))
        self.evaluate('for (const [name, value] of Object.entries(' + json.dumps(fields) + ')) '
                      "document.querySelector('form').elements[name].value = value; "
                      f"document.querySelector('button[value={decision}]').click()")
        wait_for(lambda: self.evaluate("document.querySelector('form').hidden"))


def run(server, test_exe, edge, tmp, stack):
    port = free_port()
    origin = f'http://127.0.0.1:{port}'
    account = 'local-account-test'
    device = 'local-owned-test'
    db = tmp / 'gateway.db'
    env = dict(os.environ, QZOJ_DB=str(db), QZOJ_LISTEN='127.0.0.1', QZOJ_API_PORT=str(port),
               QZ_TEST_ACCOUNT_ORIGIN=origin, QZ_TEST_ACCOUNT_NAME=account,
               QZ_TEST_ACCOUNT_DEVICE=device, QZ_TEST_UNCONFIGURED_TAILSCALE='1')
    # Explicitly disable inherited operator configuration for the source-under-test.
    env.pop('QZOJ_TAILSCALE_SOURCES_FILE', None)
    key = subprocess.check_output([server, 'account', 'create', account], env=env, cwd=tmp).decode().strip()
    if not key.startswith('qzk_'):
        raise RuntimeError('Gateway did not provision a local account')
    conn = stack.enter_context(closing(sqlite3.connect(db)))
    with conn:
        conn.executemany('INSERT INTO devices(id,name,platform,created_at,last_seen,online) VALUES(?,?,?,1,1,1)',
                         [(device, 'Local owned device', 'Windows'), ('unowned', 'Other device', 'Android')])
    subprocess.run([server, 'account', 'bind', account, device], env=env, cwd=tmp, check=True,
                   stdout=subprocess.DEVNULL)
    gateway = subprocess.Popen([server, 'api'], env=env, cwd=tmp, stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL)
    stack.callback(stop, gateway)

    def gateway_ready():
        with urlopen(origin + '/account/activate', timeout=1) as response:
            return response.status == 200

    wait_for(gateway_ready)
    browser = BrowserPage(stack, edge, tmp / 'edge')
    client = subprocess.Popen([test_exe, 'live_loopback_authorization', '--ignored', '--nocapture'],
                              env=env, cwd=tmp, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    stack.callback(stop, client)
    seen = []
    for raw in client.stdout:
        line = raw.decode('utf-8', errors='replace').strip()
        if 'LIVE expire_session' in line:
            with conn:
                assert conn.execute('UPDATE qz_read_sessions SET expires=0').rowcount == 1
            print('Expired the issued read token in the isolated database')
            continue
        match = re.search(r'LIVE (approve|deny|expire|session_expiry) (\w+) (http://\S+)', line)
        if not match:
            print(line)
            continue
        decision, code, page = match.groups()
        seen.append(decision)
        assert page == origin + '/account/activate'
        if decision == 'expire':
            with conn:
                code_hash = hashlib.sha256(code.encode()).hexdigest()
                assert conn.execute('UPDATE qz_device_grants SET expires=0 WHERE code=?', (code_hash,)).rowcount == 1
            print('Expired the pending grant in the isolated database')
        else:
            button = 'deny' if decision == 'deny' else 'approve'
            browser.submit(page, {'user_code': code, 'account': account, 'login_key': key}, button)
            print(f'Edge submitted {button} to the local gateway')
    if client.wait() or seen != ['approve', 'deny', 'expire', 'session_expiry']:
        raise RuntimeError('Native login test did not complete all scenarios')
    assert conn.execute('SELECT count(*) FROM qz_read_sessions').fetchone()[0] == 0
    print('Verified that the gateway has no remaining sessions')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('server', type=Path)
    parser.add_argument('test_exe', type=Path)
    parser.add_argument('--edge', type=Path, default=Path(os.environ.get('ProgramFiles(x86)', 'C:/Program Files (x86)')) /
                        'Microsoft/Edge/Application/msedge.exe')
    args = parser.parse_args()
    with ExitStack() as stack:
        work = Path(tempfile.mkdtemp(prefix='qingzhou-account-'))
        stack.callback(shutil.rmtree, work, ignore_errors=True)
        run(args.server.resolve(), args.test_exe.resolve(), args.edge.resolve(), work, stack)
