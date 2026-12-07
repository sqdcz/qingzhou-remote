#!/usr/bin/env python3
"""Create an official-layout Linux ZIP from a locally built server binary."""
import argparse
import hashlib
from pathlib import Path
import shutil
import stat
import struct
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parent.parent
ARCHIVE_NAMES = {62: 'x64', 183: 'arm64'}


def package(binary, output):
    with binary.open('rb') as source:
        header = source.read(64)
    if len(header) != 64 or header[:7] != b'\x7fELF\x02\x01\x01' or struct.unpack_from('<H', header, 16)[0] not in (2, 3):
        raise ValueError('Expected a 64-bit little-endian Linux executable')
    arch = ARCHIVE_NAMES.get(struct.unpack_from('<H', header, 18)[0])
    if arch is None:
        raise ValueError('Unsupported Linux machine type')
    output.mkdir(parents=True, exist_ok=True)
    versioned = output / ('QingzhouRemote-Server-Linux-' + arch + '.zip')
    entries = {
        'qzoj-server': binary,
        'install-server.sh': ROOT / 'deploy/linux/install-server.sh',
        'upgrade-server.py': ROOT / 'deploy/linux/upgrade-server.py',
        'README.md': ROOT / 'deploy/output/服务端怎么部署.md',
        'LICENSE': ROOT / 'LICENSE',
        '浏览器主控.md': ROOT / 'docs/浏览器主控.md',
    }
    with tempfile.TemporaryDirectory(dir=output) as directory:
        staging = Path(directory)
        for name, source in entries.items():
            dest = staging / name
            shutil.copyfile(source, dest)
        # Explicit Unix metadata keeps shell scripts runnable when extracted on Linux.
        from zipfile import ZIP_DEFLATED, ZipInfo
        archive = staging / 'release.zip'
        with ZipFile(archive, 'w') as bundle:
            for name in entries:
                dest = staging / name
                info = ZipInfo(name)
                info.create_system = 3
                executable = name in ('qzoj-server', 'install-server.sh', 'upgrade-server.py')
                info.external_attr = (stat.S_IFREG | (0o755 if executable else 0o644)) << 16
                content = dest.read_bytes()
                if name in ('install-server.sh', 'upgrade-server.py'):
                    content = content.replace(b'\r\n', b'\n')
                bundle.writestr(info, content, compress_type=ZIP_DEFLATED)
        with ZipFile(archive) as bundle:
            if bundle.testzip() or bundle.read('qzoj-server') != binary.read_bytes():
                raise ValueError('Release archive integrity check failed')
        archive.replace(versioned)
    print(hashlib.sha256(versioned.read_bytes()).hexdigest(), versioned)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    package(args.binary, args.output)
