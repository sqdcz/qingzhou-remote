#!/usr/bin/env python3
"""Check a deployed Qingzhou node and emit a credential-free profile invitation."""
import argparse
import base64
import concurrent.futures
import http.client
import ipaddress
import json
import re
import shutil
import socket
import ssl
import subprocess
from pathlib import Path


def hostname(value):
    try:
        return str(ipaddress.ip_address(value))
    except ValueError:
        pass
    try:
        name = value.encode('idna').decode('ascii').lower()
    except UnicodeError as error:
        raise argparse.ArgumentTypeError('Invalid hostname') from error
    label = r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?'
    if len(name) > 253 or not re.fullmatch(label + r'(?:\.' + label + r')*', name):
        raise argparse.ArgumentTypeError('Expected a hostname or IP address without a port')
    return name


def port(value):
    try:
        number = int(value)
    except ValueError as error:
        raise argparse.ArgumentTypeError('Invalid TCP port') from error
    if not 1 <= number <= 65535:
        raise argparse.ArgumentTypeError('TCP port must be between 1 and 65535')
    return number


def endpoint(host, number):
    return f'[{host}]:{number}' if ':' in host else f'{host}:{number}'


def tcp(host, number):
    with socket.create_connection((host, number), timeout=6):
        pass


def viewer(host, number):
    context = ssl.create_default_context()
    conn = http.client.HTTPSConnection(host, number, timeout=8, context=context)
    try:
        conn.request('GET', '/viewer')
        response = conn.getresponse()
        if response.status != 200 or b'id="connection-form"' not in response.read(128 * 1024):
            raise ValueError('HTTPS returned no Qingzhou browser viewer')
    finally:
        conn.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('host', type=hostname)
    parser.add_argument('--name', default='自托管轻舟')
    parser.add_argument('--signal-port', type=port, default=21116)
    parser.add_argument('--relay-port', type=port, default=21117)
    parser.add_argument('--https-port', type=port, default=443)
    parser.add_argument('--qr', type=Path, help='Write a PNG invitation using the optional qrencode command')
    args = parser.parse_args()
    name = args.name.strip()
    if not name or len(name.encode('utf-8')) > 128 or any(ord(char) < 32 or 127 <= ord(char) <= 159 for char in name):
        parser.error('Invalid profile name')

    checks = [('Signal TCP', tcp, args.signal_port), ('Relay TCP', tcp, args.relay_port), ('Viewer HTTPS', viewer, args.https_port)]
    failed = False
    with concurrent.futures.ThreadPoolExecutor(max_workers=len(checks)) as pool:
        jobs = [(label, pool.submit(check, args.host, number)) for label, check, number in checks]
        for label, job in jobs:
            try:
                job.result()
                print(f'{label}: OK')
            except (OSError, ValueError, http.client.HTTPException) as error:
                failed = True
                print(f'{label}: failed ({error})')
    if failed:
        return 1

    payload = dict(version=1, name=name, signals=[endpoint(args.host, args.signal_port)],
                   relays=[endpoint(args.host, args.relay_port)], policy={'mode': 'automatic'})
    encoded = base64.urlsafe_b64encode(json.dumps(payload, ensure_ascii=False, separators=(',', ':')).encode()).rstrip(b'=')
    invite = 'qingzhou://profile/v1/' + encoded.decode('ascii')
    print(invite)
    if args.qr:
        executable = shutil.which('qrencode')
        if executable is None:
            parser.error('qrencode is unavailable. The invitation link above can still be imported.')
        subprocess.run([executable, '-o', str(args.qr.resolve()), '-m', '4', '-l', 'M'],
                       input=invite.encode('ascii'), check=True)
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
