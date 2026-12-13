"""Smoke-test the Windows headless pairing helper with an exclusive loopback peer."""

import argparse
import hashlib
import http.server
import os
import socket
import ssl
import subprocess
import tempfile
import threading
import uuid
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from cryptography.hazmat.primitives import hashes
from pair_fixture import PairingFixture

PORTS = (47989, 47984)
STEPS = ('getservercert', 'clientchallenge', 'serverchallengeresp', 'clientpairingsecret', 'pairchallenge')
DESKTOP = '<App><AppTitle>Desktop</AppTitle><ID>1</ID></App>'


class ExclusiveHTTP(http.server.ThreadingHTTPServer):
    allow_reuse_address = False
    daemon_threads = True

    def server_bind(self):
        self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        super().server_bind()


class GameStream(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        fixture = self.server.fixture
        route = urlsplit(self.path)
        params = parse_qs(route.query)
        secure = isinstance(self.connection, ssl.SSLSocket)
        step = None
        try:
            if route.path == '/serverinfo':
                paired = int(secure and fixture.paired)
                fields = ('<hostname>QZ Qt isolate</hostname><appversion>7.1.431.0</appversion>'
                          '<GfeVersion>3.23.0.74</GfeVersion><mac>00:11:22:33:44:55</mac>'
                          f'<uniqueid>{fixture.identity}</uniqueid><PairStatus>{paired}</PairStatus>'
                          '<currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state>'
                          '<LocalIP>127.0.0.1</LocalIP><HttpsPort>47984</HttpsPort>'
                          '<ExternalPort>47989</ExternalPort><ServerCodecModeSupport>1</ServerCodecModeSupport>')
            elif route.path == '/pair':
                step = params['phrase'][0] if 'phrase' in params else next(key for key in STEPS if key in params)
                assert params.get('devicename') == [fixture.name], 'Unexpected pairing request name'
                fields = fixture.handle(params, secure)
            elif route.path == '/applist' and secure and fixture.paired:
                fields = DESKTOP
            else:
                raise ValueError('Unexpected synthetic endpoint')
            body = f'<root status_code="200">{fields}</root>'.encode()
        except Exception as error:
            fixture.errors.append(f'{route.path}: {type(error).__name__}: {error}')
            self.send_error(400)
            return
        finally:
            fixture.events.append((route.path, step, secure))
        self.send_response(200)
        self.send_header('Content-Type', 'application/xml')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def run_helper(exe, profile, payload, name):
    profile.mkdir()
    if name != 'no-portable':
        (profile / 'portable.dat').touch()
    env = os.environ.copy()
    for key in ('APPDATA', 'LOCALAPPDATA', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'TEMP', 'TMP'):
        target = profile / key.lower()
        target.mkdir()
        env[key] = str(target)
    for key in ('QT_PLUGIN_PATH', 'QT_QPA_PLATFORM_PLUGIN_PATH', 'QML2_IMPORT_PATH', 'QML_IMPORT_PATH'):
        env.pop(key, None)
    env['QT_QPA_PLATFORM'] = 'offscreen'
    result = subprocess.run([str(exe), 'qz-pair-stdin'], input=payload, cwd=profile, env=env,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30,
                            creationflags=subprocess.CREATE_NO_WINDOW)
    print(f'{name}: helper exit {result.returncode}', flush=True)
    for label, data in [('stdout', result.stdout), ('stderr', result.stderr)]:
        if data:
            print(f'  {label}: {len(data)} diagnostic bytes', flush=True)
    return result.returncode


def saved_host(profile, expected_uuid):
    # The helper may initialize its client certificate even on a failed server pin.
    # Assert no paired host data exists, without dumping the private key.
    ini = [path.read_bytes().lower() for path in profile.rglob('*.ini')]
    needle = expected_uuid.lower().encode('ascii')
    return any(needle in content and b'srvcert' in content for content in ini), len(ini)


def run_cases(exe, directory, startup_only, disposable_runner):
    fixture = PairingFixture(directory)
    fixture.identity = str(uuid.uuid4()).upper()
    request_id = uuid.uuid4().bytes
    fixture.name = f'qz-{request_id.hex()}'
    fixture.pin = '0042'
    fixture.errors = []
    fixture.events = []
    digest = fixture.cert.fingerprint(hashes.SHA256())
    prefix = b'QZP1' + fixture.pin.encode('ascii') + request_id
    valid = prefix + digest + fixture.identity.encode('ascii')
    def check_startup():
        # With no portable marker, Qt runs standard path initialization before the
        # helper rejects the request. Reserve that case for a disposable CI user.
        if disposable_runner:
            assert run_helper(exe, directory / 'no-portable', valid, 'no-portable') == 2
        assert run_helper(exe, directory / 'invalid-frame', b'QZP1', 'invalid-frame') == 2
        assert not fixture.events

    if startup_only:
        check_startup()
        return
    servers = []
    started = []
    try:
        for port in PORTS:
            server = ExclusiveHTTP(('127.0.0.1', port), GameStream)
            servers.append(server)
            server.fixture = fixture
            if port == PORTS[1]:
                server.socket = fixture.tls.wrap_socket(server.socket, server_side=True)
        for server in servers:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            started.append(server)
        check_startup()
        bad_id = directory / 'wrong-uuid'
        assert run_helper(exe, bad_id, prefix + digest + str(uuid.uuid4()).encode(), 'wrong-uuid') == 1
        assert fixture.events and all(path == '/serverinfo' and not tls for path, _, tls in fixture.events)
        assert not saved_host(bad_id, fixture.identity)[0]
        fixture.events.clear()
        bad_pin = directory / 'wrong-certificate'
        different = bytes([digest[0] ^ 1]) + digest[1:]
        assert run_helper(exe, bad_pin, prefix + different + fixture.identity.encode(), 'wrong-certificate') == 1
        assert [step for path, step, _ in fixture.events if path == '/pair'] == ['getservercert'], fixture.events
        assert not any(tls for _, _, tls in fixture.events), fixture.events
        assert not fixture.errors, fixture.errors
        assert not fixture.paired and not saved_host(bad_pin, fixture.identity)[0]
        print('PASS wrong digest stopped before PIN challenge and did not save a paired host', flush=True)
        fixture.events.clear()
        success = directory / 'success'
        assert run_helper(exe, success, valid, 'success') == 0, (fixture.events, fixture.errors)
        assert [step for path, step, _ in fixture.events if path == '/pair'] == list(STEPS), fixture.events
        assert ('/serverinfo', None, True) in fixture.events and fixture.paired, fixture.events
        assert not fixture.errors, fixture.errors
        assert saved_host(success, fixture.identity)[0]
        print('PASS successful Qt PIN and fixed TLS certificate; paired UUID saved in isolated portable INI', flush=True)
        assert all(path != '/launch' for path, _, _ in fixture.events)
        print('Observed', fixture.events, flush=True)
    finally:
        for server in started:
            server.shutdown()
        for server in servers:
            server.server_close()


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('exe', type=Path)
    parser.add_argument('sha256')
    parser.add_argument('--startup-only', action='store_true')
    parser.add_argument('--disposable-runner', action='store_true',
                        help='also test the missing portable marker on a disposable Windows account')
    options = parser.parse_args()
    exe = options.exe.resolve(strict=True)
    binary = exe.read_bytes()
    digest = hashlib.sha256(binary).hexdigest()
    assert b'qz-pair-stdin' in binary, 'Artifact does not carry the headless helper entry point'
    assert digest == options.sha256.lower(), 'Helper SHA-256 mismatch'
    assert exe.is_file() and exe.name.lower() == 'moonlight.exe'
    print('Helper SHA-256', digest, flush=True)
    with tempfile.TemporaryDirectory(prefix='qz-win-helper-') as temp:
        run_cases(exe, Path(temp), options.startup_only, options.disposable_runner)
