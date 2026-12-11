#!/usr/bin/env python3
"""Exercise the real account service and a localhost SMTP fixture. No external mail."""
import email.policy
import json
import os
import queue
import re
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from email.parser import BytesParser
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'server/qzoj/src'))
from smtp_helper_test import receive


def request(port, path, data=None, token=None):
    headers = {'Content-Type': 'application/json'}
    if token:
        headers['Authorization'] = 'Bearer ' + token
    req = urllib.request.Request(f'http://127.0.0.1:{port}{path}',
                                 json.dumps(data).encode() if data is not None else None, headers)
    try:
        response = urllib.request.urlopen(req, timeout=20)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        content = response.read()
        return response.status, json.loads(content) if response.headers.get_content_type() == 'application/json' else content


def main(executable):
    with tempfile.TemporaryDirectory() as folder, socket.socket() as smtp, socket.socket() as port_reservation:
        smtp.bind(('127.0.0.1', 0))
        smtp.listen(2)
        smtp.settimeout(25)
        port_reservation.bind(('127.0.0.1', 0))
        port = port_reservation.getsockname()[1]
        env = {key: value for key, value in os.environ.items() if not key.startswith('QZOJ_')}
        admin = 'local-fixture-not-a-production-key'
        address = 'verified@example.test'
        env.update(QZOJ_LISTEN='127.0.0.1', QZOJ_API_PORT=str(port), QZOJ_DB=str(Path(folder)/'test.db'),
                   QZOJ_ADMIN_TOKEN=admin, QZOJ_SMTP_HOST='127.0.0.1', QZOJ_SMTP_PORT=str(smtp.getsockname()[1]),
                   QZOJ_SMTP_SECURITY='plain', QZOJ_SMTP_FROM='notify@example.test', QZOJ_SMTP_PYTHON=sys.executable)
        messages = queue.Queue()

        def sink():
            for _ in range(3):
                entries = []
                receive(smtp, entries)
                position = entries.index(b'data\r\n')
                messages.put(BytesParser(policy=email.policy.default).parsebytes(b''.join(entries[position + 1:-1])))

        threading.Thread(target=sink, daemon=True).start()
        port_reservation.close()
        server = subprocess.Popen([str(Path(executable).resolve()), 'api'], env=env,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            for _ in range(60):
                try:
                    status, page = request(port, '/account/activate')
                    if status == 200:
                        break
                except OSError:
                    time.sleep(.2)
            else:
                raise RuntimeError('Account API did not start')
            assert b'type="email"' in page
            assert request(port, '/api/mail/status')[0] == 401
            assert request(port, '/api/mail/status', token=admin) == (200, {'configured': True})
            scope = 'devices:read account:name'
            status, grant = request(port, '/account/device/start', {'scope': scope})
            assert status == 200
            fields = {'email': address, 'user_code': grant['user_code'], 'scope': scope}
            start = '/account/device/email/request'
            approve = '/account/device/email/approve'
            assert request(port, start, fields)[0] == 200
            message = messages.get(timeout=10)
            assert message['To'].addresses[0].addr_spec == address
            code = re.search(r'\b\d{6}\b', message.get_content()).group()
            assert request(port, start, fields)[0] == 429
            wrong_code = '123456' if code != '123456' else '654321'
            assert request(port, approve, dict(fields, code=wrong_code))[0] == 400
            assert request(port, approve, dict(fields, code=code))[0] == 200
            assert request(port, approve, dict(fields, code=code))[0] == 400
            status, session = request(port, '/account/device/token', {'device_code': grant['device_code']})
            assert status == 200 and session['scope'] == scope
            token = session['access_token']
            assert request(port, '/account/devices', token=token)[1]['devices'] == []
            assert request(port, '/account/name')[0] == 401
            assert request(port, '/account/name', token=token) == (200, {'display_name': ''})
            assert request(port, '/account/name', {'display_name': 'N' * 25}, token)[0] == 400
            assert request(port, '/account/name', {'display_name': '  Example  '}, token) == (200, {'display_name': 'Example'})
            assert request(port, '/account/name', token=token) == (200, {'display_name': 'Example'})
            assert request(port, '/account/profile', token=token)[0] == 403
            assert request(port, '/api/accounts', token=token)[0] == 401
            assert request(port, '/api/accounts')[0] == 401
            assert request(port, '/api/accounts?page=-1', token=admin)[0] == 400
            status, listing = request(port, '/api/accounts?q=Example', token=admin)
            assert status == 200 and listing['next'] is False
            assert listing['accounts'] == [{'account': session['account'], 'display_name': 'Example', 'email': address, 'devices': 0}]
            assert request(port, '/api/accounts?q=nonexistent', token=admin)[1]['accounts'] == []
            notice = {'account': address, 'subject': 'Test notice', 'text': 'Line one.\nLine two.'}
            send = '/api/mail/send'
            assert request(port, send, notice, token)[0] == 401
            assert request(port, send, dict(notice, account='unknown@example.test'), admin)[0] == 404
            assert request(port, send, dict(notice, subject='Invalid\nBcc: other@example.test'), admin)[0] == 400
            assert request(port, send, notice, admin) == (200, {'ok': True})
            message = messages.get(timeout=10)
            assert message['To'].addresses[0].addr_spec == address
            assert message['Subject'] == notice['subject'] and message.get_content().splitlines() == notice['text'].splitlines()
            assert request(port, send, notice, admin)[0] == 429
            direct = '/account/login/email/'
            direct_address = 'direct@example.test'
            status, challenge = request(port, direct + 'request', {'email': direct_address})
            assert status == 200 and challenge['expires_in'] > 0 and len(challenge['challenge']) >= 32
            message = messages.get(timeout=10)
            assert message['To'].addresses[0].addr_spec == direct_address
            code = re.search(r'\b\d{6}\b', message.get_content()).group()
            credentials = {'challenge': challenge['challenge'], 'code': code}
            assert request(port, direct + 'verify', dict(credentials, challenge=grant['device_code']))[0] == 400
            assert request(port, direct + 'verify', dict(credentials, code='123456' if code != '123456' else '654321'))[0] == 400
            status, signed_in = request(port, direct + 'verify', credentials)
            assert status == 200 and signed_in['scope'] == 'devices:read profiles:sync'
            assert signed_in['account'] != session['account']
            assert request(port, direct + 'verify', credentials)[0] == 400
            assert request(port, '/account/profile', token=signed_in['access_token']) == (200, {'revision': 0, 'profile': None})
            assert request(port, '/api/accounts', token=signed_in['access_token'])[0] == 401
            print('PASS: legacy and direct email OTP via localhost SMTP, scope/replay checks, admin-only notices')
        finally:
            server.terminate()
            server.wait(timeout=10)


if __name__ == '__main__':
    main(sys.argv[1])
