#!/usr/bin/env python3
"""Build the integrated Windows x64 ZIP and optional NSIS/Inno staging directory.

Provide the two unchanged upstream downloads in --engine-cache. --fetch will
retrieve missing files from the pinned release URLs. No installer or service is run.
"""
import argparse
import hashlib
import os
from pathlib import Path, PurePosixPath
import shutil
import tempfile
from urllib.request import urlopen
from zipfile import ZIP_DEFLATED, ZipFile

ENGINES = (
    ('Sunshine', 'SunshineStream/Sunshine', 'v2026.914.233613', 'Sunshine-Windows-AMD64-lite.zip', 'sunshine.exe',
     '233008e46f4c0e501a586cbfd6c4fd4a4c0d414a0b5fc7f13c070eb92ec3824b'),
    ('Moonlight', 'moonlight-stream/moonlight-qt', 'v6.2.0', 'MoonlightPortable-x64-6.2.0.zip', 'Moonlight.exe',
     '6f91d268b41ed5ca8066d9d7578dc403b8db190991ff48f00b1700465f8f7ebf'),
)


def digest(path):
    sha = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            sha.update(block)
    return sha.hexdigest()


def verified_file(cache, name, url, expected, fetch):
    path = cache / name
    if not path.exists() and fetch:
        cache.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as target:
            tmp = Path(target.name)
        try:
            with urlopen(url, timeout=60) as source, tmp.open('wb') as target:
                shutil.copyfileobj(source, target)
            if digest(tmp) != expected:
                raise ValueError('SHA-256 mismatch: ' + name)
            os.replace(tmp, path)
        finally:
            tmp.unlink(missing_ok=True)
    if not path.is_file() or digest(path) != expected:
        raise ValueError(f'Expected {name} ({expected}) in {cache}')
    return path


def add_file(output, path, name):
    # Stream with the same fixed ZIP timestamp used for engine members.
    with path.open('rb') as source, output.open(name, 'w') as target:
        shutil.copyfileobj(source, target)


def add_engine(output, archive, provider, exe):
    with ZipFile(archive) as source:
        files = [item for item in source.infolist() if not item.is_dir()]
        matches = [item for item in files if PurePosixPath(item.filename).name.lower() == exe.lower()]
        if len(matches) != 1:
            raise ValueError(f'{archive.name} has no unique {exe}')
        base = PurePosixPath(matches[0].filename).parent
        seen = set()
        for item in files:
            path = PurePosixPath(item.filename)
            if path.is_absolute() or '..' in path.parts or chr(92) in item.filename or ':' in item.filename:
                raise ValueError('Invalid archive member: ' + item.filename)
            # Preserve notices outside an executable's directory as well.
            try:
                relative = path.relative_to(base)
            except ValueError:
                relative = PurePosixPath('upstream-files') / path
            key = relative.as_posix().casefold()
            if key in seen:
                raise ValueError('Overlapping upstream file: ' + item.filename)
            seen.add(key)
            with source.open(item) as src, output.open(f'engines/{provider}/{relative.as_posix()}', 'w') as dst:
                shutil.copyfileobj(src, dst)


def stage_installer(bundle, stage):
    # Generate explicit compile-time lists. Runtime-created pairing data,
    # certificates and configuration files never enter the uninstall list.
    install = ['!macro InstallSuite']
    remove = ['!macro RemoveSuite']
    inno = []
    directories = set()
    previous = None
    with ZipFile(bundle) as archive:
        for name in sorted(archive.namelist()):
            path = PurePosixPath(name)
            if any(c in name for c in '"${}\r\n'):
                raise ValueError('Unsupported installer path: ' + name)
            member = name.replace('/', '\\')
            directory = ''.join('\\' + part for part in path.parent.parts)
            if directory != previous:
                install.append(f'SetOutPath "$INSTDIR{directory}"')
                previous = directory
            install.append(f'File "${{PAYLOAD_DIR}}\\files\\{member}"')
            remove.append(f'Delete "$INSTDIR\\{member}"')
            inno.append(f'Source: "{{#PayloadDir}}\\files\\{member}"; DestDir: "{{app}}{directory}"; Flags: ignoreversion')
            directories.update(path.parents)
            archive.extract(name, stage / 'files')
    for directory in sorted(directories, key=lambda p: len(p.parts), reverse=True):
        if directory.parts:
            relative = '\\'.join(directory.parts)
            remove.append(f'RMDir "$INSTDIR\\{relative}"')
    nsis = install + ['!macroend'] + remove + ['!macroend']
    for name, lines in [('suite.nsh', nsis), ('suite.iss', inno)]:
        (stage / name).write_text('\n'.join(lines) + '\n', encoding='utf-8-sig')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--client', required=True, type=Path)
    parser.add_argument('--engine-cache', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--stage-dir', type=Path, help='New directory for the installer payload and include files')
    parser.add_argument('--pair-helper-archive', type=Path, help='Windows x64 deployment ZIP built with the pinned pairing helper patch')
    parser.add_argument('--pair-helper-sha256', help='Verified SHA-256 of the pairing helper ZIP')
    parser.add_argument('--fetch', action='store_true')
    args = parser.parse_args()
    if bool(args.pair_helper_archive) != bool(args.pair_helper_sha256):
        parser.error('pairing helper archive and SHA-256 must be provided together')
    if args.pair_helper_archive and digest(args.pair_helper_archive) != args.pair_helper_sha256.lower():
        parser.error('pairing helper archive SHA-256 mismatch')
    if args.output.suffix.lower() != '.zip':
        parser.error('output must be a .zip file')
    if args.stage_dir and args.stage_dir.exists():
        parser.error('stage directory already exists')
    if args.output.exists():
        parser.error('output already exists')
    repo = Path(__file__).resolve().parents[1]
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=args.output.parent, delete=False) as temp:
        tmp = Path(temp.name)
    try:
        with ZipFile(tmp, 'w', compression=ZIP_DEFLATED, compresslevel=9) as output:
            add_file(output, args.client, 'qingzhou-native.exe')
            add_file(output, repo / 'LICENSE', 'LICENSE-Qingzhou')
            add_file(output, repo / 'docs' / 'Sunshine与Moonlight.md', '使用说明.md')
            sources = []
            for provider, project, version, name, exe, sha in ENGINES:
                source_url = f'https://github.com/{project}'
                release_url = f'{source_url}/releases/download/{version}/{name}'
                archive = verified_file(args.engine_cache, name, release_url, sha, args.fetch)
                add_engine(output, archive, provider, exe)
                license_name = provider + '-LICENSE.txt'
                add_file(output, repo / 'deploy/windows/streaming-licenses' / license_name, 'licenses/' + license_name)
                sources.append(f'{provider} {version}\n{release_url}\nSHA-256 {sha}\n'
                               f'Source: git clone --recursive --branch {version} {source_url}.git\n')
            if args.pair_helper_archive:
                patch = 'moonlight-v6.2.0-qingzhou-pair-helper.patch'
                add_engine(output, args.pair_helper_archive, 'MoonlightPairHelper', 'Moonlight.exe')
                add_file(output, repo / 'deploy/windows' / patch, 'sources/' + patch)
                sources.append('Moonlight Qt v6.2.0, Qingzhou pairing helper\n'
                               f'SHA-256 {args.pair_helper_sha256.lower()}\n'
                               'Source: https://github.com/moonlight-stream/moonlight-qt/tree/v6.2.0\n'
                               f'Patch: sources/{patch}\n')
            with output.open('UPSTREAM-SOURCES.txt', 'w') as manifest:
                manifest.write('\n'.join(sources).encode('utf-8'))
        with ZipFile(tmp) as check:
            bad = check.testzip()
            if bad:
                raise ValueError('Invalid ZIP member: ' + bad)
        if args.stage_dir:
            args.stage_dir.mkdir(parents=True)
            stage_installer(tmp, args.stage_dir)
        os.replace(tmp, args.output)
        print(digest(args.output), args.output)
    finally:
        tmp.unlink(missing_ok=True)


if __name__ == '__main__':
    main()
