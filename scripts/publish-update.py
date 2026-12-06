#!/usr/bin/env python3
"""Publish a verified stable release to an existing Qingzhou static website.

Usage: python3 scripts/publish-update.py v1.0.0 /path/to/downloaded/packages /path/to/site
A trusted export of the GitHub release API response can be supplied with --release-json.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import tempfile
import urllib.request

REPO = 'sqdcz/qingzhou-remote'


def expected_files(version):
    return {
        'windows': f'QingzhouRemote-Setup-{version}.exe',
        'portable': f'QingzhouRemote-Portable-{version}.exe',
        'android': f'QingzhouRemote-Android-{version}.apk',
        'linux64': 'QingzhouRemote-Server-Linux-x64.zip',
        'linuxarm': 'QingzhouRemote-Server-Linux-arm64.zip',
    }


def verify(path, asset):
    if path.stat().st_size != asset['size']:
        raise ValueError(f'Unexpected file size: {path.name}')
    digest = hashlib.sha256()
    with path.open('rb') as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b''):
            digest.update(chunk)
    if 'sha256:' + digest.hexdigest() != asset['digest']:
        raise ValueError(f'SHA-256 does not match release: {path.name}')
    return digest.hexdigest()


def publish(tag, assets_dir, site, release):
    if not re.fullmatch(r'v[0-9]+[.][0-9]+[.][0-9]+', tag):
        raise ValueError('Expected a stable version tag such as v1.0.0')
    if release['tag_name'] != tag or release['draft'] or release['prerelease']:
        raise ValueError('Release metadata does not describe the requested stable tag')
    version = tag[1:]
    release_url = f'https://github.com/{REPO}/releases/tag/{tag}'
    if release['html_url'] != release_url:
        raise ValueError('Unexpected release repository')
    assets = {a['name']: a for a in release['assets']}
    (site / 'releases').mkdir(parents=True, exist_ok=True)
    final = site / 'releases' / tag
    packages = {}
    with tempfile.TemporaryDirectory(dir=site / 'releases') as tmp:
        staged = Path(tmp) / tag
        staged.mkdir(mode=0o755)
        for platform, name in expected_files(version).items():
            asset = assets[name]
            if asset.get('browser_download_url') != f'https://github.com/{REPO}/releases/download/{tag}/{name}':
                raise ValueError(f'Unexpected upstream URL: {name}')
            dest = staged / name
            shutil.copyfile(assets_dir / name, dest)
            digest = verify(dest, asset)
            dest.chmod(0o644)
            packages[platform] = {'url': f'releases/{tag}/{name}', 'size': asset['size'], 'sha256': digest}
        if final.exists():
            for name in expected_files(version).values():
                verify(final / name, assets[name])
        else:
            staged.rename(final)
        catalog = {'version': version, 'upstream': release_url, 'packages': packages}
        index = Path(tmp) / 'updates.json'
        index.write_text(json.dumps(catalog, indent=2) + '\n', encoding='utf-8')
        index.chmod(0o644)
        os.replace(index, site / 'updates.json')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('tag')
    parser.add_argument('packages', type=Path)
    parser.add_argument('site', type=Path)
    parser.add_argument('--release-json', type=Path)
    args = parser.parse_args()
    if not re.fullmatch(r'v[0-9]+[.][0-9]+[.][0-9]+', args.tag):
        parser.error('Use a stable tag such as v1.0.0')
    if args.release_json:
        release = json.loads(args.release_json.read_text(encoding='utf-8'))
    else:
        url = f'https://api.github.com/repos/{REPO}/releases/tags/{args.tag}'
        with urllib.request.urlopen(url, timeout=20) as response:
            release = json.load(response)
    publish(args.tag, args.packages, args.site, release)
    print(f'{args.tag}: verified and published five packages')


if __name__ == '__main__':
    main()
