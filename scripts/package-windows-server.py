#!/usr/bin/env python3
"""Create an official-layout Windows x64 self-hosted server ZIP."""
import argparse
from codecs import BOM_UTF8
from pathlib import Path
import struct
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parent.parent


def package(binary, output):
    data = binary.read_bytes()
    if len(data) < 64 or data[:2] != b'MZ':
        raise ValueError('Expected a Windows PE executable')
    pe_offset, = struct.unpack_from('<I', data, 0x3c)
    if data[pe_offset:pe_offset + 6] != bytes.fromhex('50 45 00 00 64 86'):
        raise ValueError('Expected a Windows x64 executable')
    installer = (ROOT / 'deploy/windows/install-server.ps1').read_text(encoding='utf-8-sig')
    docs = {
        'README.md': ROOT / 'deploy/output/服务端怎么部署.md',
        '浏览器主控.md': ROOT / 'docs/浏览器主控.md',
        'LICENSE': ROOT / 'LICENSE',
    }
    output.mkdir(parents=True, exist_ok=True)
    destination = output / 'QingzhouRemote-Server-Windows.zip'
    with tempfile.TemporaryDirectory(dir=output) as temp:
        archive = Path(temp) / destination.name
        with ZipFile(archive, 'w', ZIP_DEFLATED) as bundle:
            bundle.write(binary, 'qzoj-server.exe')
            # Windows PowerShell 5.1 uses the legacy code page for BOM-less scripts.
            bundle.writestr('install-server.ps1', BOM_UTF8 + installer.encode('utf-8'))
            for name, source in docs.items():
                bundle.write(source, name)
        with ZipFile(archive) as bundle:
            if bundle.testzip() or bundle.read('qzoj-server.exe') != data:
                raise ValueError('Release archive integrity check failed')
        archive.replace(destination)
    return destination


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    print(package(args.binary, args.output))
