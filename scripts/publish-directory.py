#!/usr/bin/env python3
"""Sign a community node directory offline and atomically publish its JSON envelope.

Generate a key offline: openssl genpkey -algorithm ED25519 -out directory-key.pem
Keep the private key outside the repository and publication directory.
Build clients with QZ_DIRECTORY_URL and the hex QZ_DIRECTORY_PUBLIC_KEY printed here.
"""
import argparse
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

MAX_LIFETIME = 30 * 24 * 60 * 60
MAX_BYTES = 64 * 1024


def endpoint(value):
    if not isinstance(value, str) or len(value.encode()) > 260 or value.strip() != value:
        raise ValueError('Invalid endpoint')
    host, sep, port = value.rpartition(':')
    if not sep or not re.fullmatch(r'[0-9]+', port) or not 0 < int(port) <= 65535:
        raise ValueError(f'Invalid endpoint: {value}')
    if host.startswith('[') and host.endswith(']'):
        if '%' in host:
            raise ValueError(f'Invalid IPv6 scope: {value}')
        host = f'[{ipaddress.IPv6Address(host[1:-1])}]'
    else:
        try:
            host = str(ipaddress.IPv4Address(host))
        except ValueError:
            host = (host[:-1] if host.endswith('.') else host).lower()
            if len(host) > 253 or not re.search(r'[a-z]', host) or not all(
                re.fullmatch(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?', label)
                for label in host.split('.')
            ):
                raise ValueError(f'Invalid endpoint: {value}')
    return f'{host}:{int(port)}'


def unique_json(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f'Duplicate JSON key: {key}')
        result[key] = value
    return result


def validate(manifest):
    if not isinstance(manifest, dict) or set(manifest) != {'sequence', 'issued_at', 'expires_at', 'signals', 'relays'}:
        raise ValueError('Invalid manifest schema')
    for key in ('sequence', 'issued_at', 'expires_at'):
        if type(manifest[key]) is not int or not 0 <= manifest[key] < 2**64:
            raise ValueError(f'Invalid integer: {key}')
    if not manifest['sequence'] or not manifest['issued_at'] <= int(time.time()) < manifest['expires_at']:
        raise ValueError('Manifest sequence or validity is invalid')
    if manifest['expires_at'] - manifest['issued_at'] > MAX_LIFETIME:
        raise ValueError('Manifest lifetime exceeds 30 days')
    for key, limit in (('signals', 16), ('relays', 32)):
        addresses = manifest[key]
        if not isinstance(addresses, list) or len(addresses) > limit:
            raise ValueError(f'Too many {key}')
        addresses = [endpoint(value) for value in addresses]
        if len(set(addresses)) != len(addresses):
            raise ValueError(f'Duplicate {key}')
        manifest[key] = addresses
    return manifest


def openssl(*args):
    return subprocess.check_output(['openssl', *map(str, args)])


def publish(manifest_path, key_path, destination):
    if destination.resolve() in (manifest_path.resolve(), key_path.resolve()):
        raise ValueError('Publication output must be separate from manifest and key')
    if manifest_path.stat().st_size > MAX_BYTES:
        raise ValueError('Input manifest too large')
    manifest = validate(json.loads(manifest_path.read_text(encoding='utf-8'), object_pairs_hook=unique_json))
    payload = json.dumps(manifest, separators=(',', ':'), sort_keys=True, ensure_ascii=True).encode()
    public_der = openssl('pkey', '-in', key_path, '-pubout', '-outform', 'DER')
    ed25519_prefix = bytes.fromhex('302a300506032b6570032100')
    if not public_der.startswith(ed25519_prefix) or len(public_der) != len(ed25519_prefix) + 32:
        raise ValueError('Expected an Ed25519 signing key')
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / 'payload'
        path.write_bytes(payload)
        signature = openssl('pkeyutl', '-sign', '-rawin', '-inkey', key_path, '-in', path)
        if len(signature) != 64:
            raise ValueError('Malformed Ed25519 signature')
        # Check the current local publication with the same key before replacing it.
        if destination.exists():
            if destination.stat().st_size > MAX_BYTES:
                raise ValueError('Existing envelope too large')
            previous = json.loads(destination.read_text(encoding='utf-8'), object_pairs_hook=unique_json)
            prior_payload = bytes.fromhex(previous['payload'])
            prior_signature = bytes.fromhex(previous['signature'])
            prior_path = Path(directory) / 'prior'
            prior_path.write_bytes(prior_payload)
            prior_sig_path = Path(directory) / 'prior.sig'
            prior_sig_path.write_bytes(prior_signature)
            pub_path = Path(directory) / 'public.der'
            pub_path.write_bytes(public_der)
            openssl('pkeyutl', '-verify', '-pubin', '-keyform', 'DER', '-inkey', pub_path,
                    '-rawin', '-in', prior_path, '-sigfile', prior_sig_path)
            prior = json.loads(prior_payload, object_pairs_hook=unique_json)
            if manifest['sequence'] < prior['sequence'] or (manifest['sequence'] == prior['sequence'] and payload != prior_payload):
                raise ValueError('Refusing to overwrite a newer or conflicting sequence')
    envelope = json.dumps({'payload': payload.hex(), 'signature': signature.hex()}, separators=(',', ':')) + '\n'
    if len(envelope.encode()) > MAX_BYTES:
        raise ValueError('Signed envelope too large')
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=destination.parent, delete=False) as tmp:
        staged = Path(tmp.name)
        tmp.write(envelope)
        tmp.flush()
        os.fsync(tmp.fileno())
    try:
        staged.chmod(0o644)
        os.replace(staged, destination)
    finally:
        staged.unlink(missing_ok=True)
    print('QZ_DIRECTORY_PUBLIC_KEY=' + public_der[len(ed25519_prefix):].hex())
    print(f'Published signed manifest sequence {manifest["sequence"]} to {destination}')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('private_key', type=Path)
    parser.add_argument('destination', type=Path)
    args = parser.parse_args()
    publish(args.manifest, args.private_key, args.destination)


if __name__ == '__main__':
    main()
