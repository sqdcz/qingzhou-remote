#!/usr/bin/env python3
"""Upgrade a running Linux qzoj-server installation from a pinned official release."""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, build_opener
import zipfile

REPO = 'sqdcz/qingzhou-remote'
LIMIT = 128 * 1024 * 1024
PORTS = {'signal': 21116, 'relay': 21117, 'api': 8080}


class ReleaseRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        target = urlsplit(newurl)
        if target.scheme != 'https' or target.hostname not in {
                'github.com', 'release-assets.githubusercontent.com', 'objects.githubusercontent.com'}:
            raise ValueError('unexpected release redirect')
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def prepare(tag, work, local_archive=None, release_json=None):
    arch, machine = {'x86_64': ('x64', 62), 'amd64': ('x64', 62),
                     'aarch64': ('arm64', 183), 'arm64': ('arm64', 183)}[platform.machine().lower()]
    name = f'QingzhouRemote-Server-Linux-{arch}.zip'
    url = f'https://github.com/{REPO}/releases/download/{tag}/{name}'
    fetch = build_opener(ReleaseRedirect()).open
    if release_json is None:
        metadata = fetch(f'https://api.github.com/repos/{REPO}/releases/tags/{tag}', timeout=30)
    else:
        metadata = release_json.open('rb')
    with metadata as response:
        release = json.loads(response.read(2 * 1024 * 1024))
    if release['tag_name'] != tag or release['draft'] or release['prerelease']:
        raise ValueError('expected a published stable release for the selected tag')
    asset, = [item for item in release['assets'] if item['name'] == name]
    digest = asset.get('digest') or ''
    if asset['browser_download_url'] != url or not re.fullmatch(r'sha256:[0-9a-f]{64}', digest):
        raise ValueError('official release asset URL or SHA-256 digest missing/invalid')
    size = asset['size']
    if not 0 < size <= LIMIT:
        raise ValueError('invalid archive size')
    archive = work / 'release.zip'
    checksum = hashlib.sha256()
    source = fetch(url, timeout=30) if local_archive is None else local_archive.open('rb')
    with source as response, archive.open('xb') as out:
        while True:
            chunk = response.read(1024 * 1024)
            if not chunk:
                break
            if out.tell() + len(chunk) > size:
                raise ValueError('download exceeds declared archive size')
            out.write(chunk)
            checksum.update(chunk)
    if archive.stat().st_size != size or 'sha256:' + checksum.hexdigest() != digest:
        raise ValueError('release archive size or digest mismatch')
    binary = work / 'candidate'
    with zipfile.ZipFile(archive) as package:
        member, = [m for m in package.infolist() if m.filename.split('/')[-1] == 'qzoj-server']
        if not 64 <= member.file_size <= LIMIT:
            raise ValueError('invalid binary size')
        with package.open(member) as src, binary.open('xb') as out:
            header = src.read(64)
            if (header[:7] != b'\x7fELF\x02\x01\x01' or
                    int.from_bytes(header[16:18], 'little') not in (2, 3) or
                    int.from_bytes(header[18:20], 'little') != machine):
                raise ValueError('expected a Linux ELF executable for ' + arch)
            out.write(header)
            shutil.copyfileobj(src, out)
    binary.chmod(0o755)
    print(f'Verified {tag} / {name} / {digest}', flush=True)
    return binary


def systemctl(*args):
    return subprocess.check_output(['systemctl', *args], text=True, timeout=120).strip()


def process(unit):
    systemctl('is-active', '--quiet', unit)
    pid = int(systemctl('show', '-p', 'MainPID', '--value', unit))
    if pid <= 1:
        raise ValueError('missing running MainPID: ' + unit)
    return Path('/proc') / str(pid)


def endpoints(proc):
    args = (proc / 'cmdline').read_bytes().rstrip(b'\0').split(b'\0')
    role = args[1].decode() if len(args) > 1 else 'all'
    env = dict(item.split(b'=', 1) for item in (proc / 'environ').read_bytes().split(b'\0') if b'=' in item)
    ports = {r: int(env.get(f'QZOJ_{r.upper()}_PORT'.encode(), PORTS[r]))
             for r in (PORTS if role == 'all' else [role])}
    host = env.get(b'QZOJ_LISTEN', b'0.0.0.0').decode()
    local = {'0.0.0.0': '127.0.0.1', '::': '::1', '[::]': '::1'}.get(host, host.strip('[]'))
    return set(ports.values()), (local, ports['api']) if 'api' in ports else None


def healthy(units, binary):
    listeners = subprocess.check_output(['ss', '-H', '-lntp'], text=True, timeout=5).splitlines()
    for unit, (ports, api) in units.items():
        proc = process(unit)
        if not (proc / 'exe').samefile(binary):
            return False
        owned = {int(line.split()[3].rsplit(':', 1)[1]) for line in listeners
                 if f'pid={proc.name},' in line}
        if not ports <= owned:
            return False
        if api:
            conn = http.client.HTTPConnection(*api, timeout=2)
            try:
                conn.request('GET', '/')
                if conn.getresponse().status != 200:
                    return False
            except (OSError, http.client.HTTPException):
                return False
            finally:
                conn.close()
    return True


def restart(units, binary):
    systemctl('restart', *units)
    deadline = time.monotonic() + 30
    passes = 0
    while time.monotonic() < deadline:
        try:
            passes = passes + 1 if healthy(units, binary) else 0
        except (subprocess.CalledProcessError, FileNotFoundError, ProcessLookupError, ValueError):
            passes = 0
        if passes >= 3:
            return
        time.sleep(1)
    raise RuntimeError('service health check timed out')


def replace(units, live, candidate):
    previous = candidate.parent / 'previous'
    # Preserve the exact running inode, metadata and capabilities for rollback.
    os.link(live, previous, follow_symlinks=False)
    print(f'Previous binary: {previous}', flush=True)
    try:
        os.replace(candidate, live)
        restart(units, live)
    except BaseException:
        # Keep the backup even if restoring the file or restarting a unit fails.
        restore = previous.parent / 'restore'
        os.link(previous, restore)
        os.replace(restore, live)
        systemctl('reset-failed', *units)
        restart(units, live)
        print('Previous binary restored and healthy.', file=sys.stderr)
        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag', help='exact published stable release tag, e.g. v1.0.0')
    parser.add_argument('units', nargs='*', help='all active systemd services sharing the executable')
    parser.add_argument('--archive', type=Path, help='previously downloaded official server archive for this CPU')
    parser.add_argument('--release-json', type=Path, help='trusted independent GitHub release API export for offline verification')
    args = parser.parse_args()
    if not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._-]{0,99}', args.tag):
        parser.error('invalid release tag')
    names = args.units or ['qingzhou-server.service']
    if any(not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_@.-]*\.service', u) for u in names):
        parser.error('expected explicit .service unit names')
    if sys.platform != 'linux' or os.geteuid() != 0:
        parser.error('run on the deployment host as root')
    import fcntl
    # Serialize invocations without a writable lock file in the service directory.
    with open('/run/qzoj-server-upgrade.lock', 'a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        procs = {unit: process(unit) for unit in names}
        live = Path(os.readlink(next(iter(procs.values())) / 'exe'))
        if live.name != 'qzoj-server' or live.is_symlink() or not live.is_file():
            raise ValueError('expected an existing qzoj-server executable')
        units = {unit: endpoints(proc) for unit, proc in procs.items()}
        if not healthy(units, live):
            raise ValueError('baseline failed: units must share one healthy executable')
        for exe in Path('/proc').glob('[0-9]*/exe'):
            try:
                if exe.samefile(live) and exe.parent not in procs.values():
                    raise ValueError('include every active service sharing this binary')
            except (FileNotFoundError, ProcessLookupError):
                pass
        # install-server.sh makes the install directory service-owned. Stage in its
        # root-controlled parent, on the same filesystem, outside service control.
        parent = live.parent.parent
        for path in (parent, *parent.parents):
            st = path.stat()
            if st.st_uid != 0 or st.st_mode & 0o022:
                raise ValueError('staging directory ancestry must be root-controlled')
        if parent.stat().st_dev != live.stat().st_dev:
            raise ValueError('cannot stage an atomic replacement on this filesystem')
        work = Path(tempfile.mkdtemp(prefix='.qzoj-upgrade-', dir=parent))
        try:
            candidate = prepare(args.tag, work, args.archive, args.release_json)
            if not healthy(units, live):
                raise RuntimeError('service changed during download')
            replace(units, live, candidate)
        finally:
            if sys.exc_info()[0] and (work / 'previous').exists():
                print(f'Recovery files retained in {work}', file=sys.stderr)
            else:
                shutil.rmtree(work)
    print('Upgrade complete. All selected services are listening.')


if __name__ == '__main__':
    def interrupted(signum, frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupted)
    try:
        main()
    except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError, zipfile.BadZipFile) as exc:
        sys.exit(f'Upgrade failed: {exc}')
