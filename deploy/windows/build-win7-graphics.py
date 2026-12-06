"""Build the Win7 graphics test kit using the existing nightly + MinGW installation."""
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
TOOLS = ROOT.parent / 'qingzhou-review-tools'
NATIVE = ROOT / 'client/native'
BASE = TOOLS / 'win7-target'
PREFIX = BASE / 'prefix/bin'
CARGO_HOME = Path(os.environ.get('QZ_CARGO_HOME', 'D:/rust/cargo'))
MINGW = Path(os.environ.get('QZ_MINGW_BIN', 'D:/rust/mingw64/bin'))
TARGET = 'x86_64-win7-windows-gnu'
CRATE = 'eframe-0.31.1'
DIGEST = 'd0dfe0859f3fb1bc6424c57d41e10e9093fe938f426b691e42272c2f336d915c'


def build():
    archive = next(p for p in CARGO_HOME.glob('registry/cache/*/' + CRATE + '.crate')
                   if hashlib.sha256(p.read_bytes()).hexdigest() == DIGEST)
    env = dict(os.environ, CARGO_HOME=str(CARGO_HOME), CARGO_TARGET_DIR=str(BASE / 'target'),
               RUSTC=str(PREFIX / 'rustc.exe'), RUSTDOC=str(PREFIX / 'rustdoc.exe'),
               WINDRES=str(MINGW / 'windres.exe'), CC=str(MINGW / 'gcc.exe'),
               CXX=str(MINGW / 'g++.exe'), PATH=os.pathsep.join([str(PREFIX), str(MINGW), os.environ['PATH']]))
    with tempfile.TemporaryDirectory(dir=BASE) as tmp:
        # Exact crates.io archive hash from Cargo.lock, extracted into a private build directory.
        with tarfile.open(archive) as source:
            source.extractall(tmp)
        patched = Path(tmp) / CRATE
        subprocess.run(['git', 'apply', '--no-index', str(HERE / 'win7-eframe-gl.patch')], cwd=patched, check=True)
        # A path patch has no registry checksum. Change only its source identity
        # in a private copy of Cargo.lock; every other version stays locked.
        native = Path(tmp) / 'client/native'
        shutil.copytree(NATIVE, native, ignore=shutil.ignore_patterns('target'))
        shutil.copytree(ROOT / 'shared', Path(tmp) / 'shared', ignore=shutil.ignore_patterns('target'))
        lock = native / 'Cargo.lock'
        version = re.search(r'^version = "([^"]+)"', (native / 'Cargo.toml').read_text(encoding='utf-8'), re.M)[1]
        original = lock.read_text(encoding='utf-8')
        pinned = ('name = "eframe"\nversion = "0.31.1"\n'
                  'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
                  'checksum = "' + DIGEST + '"')
        if original.count(pinned) != 1:
            raise RuntimeError('Win7 patch does not match the locked eframe archive')
        lock.write_text(original.replace(pinned, 'name = "eframe"\nversion = "0.31.1"'), encoding='utf-8')
        subprocess.run([str(PREFIX / 'cargo.exe'), 'build', '--offline', '--locked', '--release',
                        '--target', TARGET, '-Zbuild-std=std,panic_abort', '--config',
                        'patch.crates-io.eframe.path="' + patched.as_posix() + '"'], cwd=native, env=env, check=True)
    exe = BASE / 'target' / TARGET / 'release/qingzhou-native.exe'
    if b'desktop GL 2.1 compatibility' not in exe.read_bytes():
        raise RuntimeError('Built executable is missing the Win7 renderer patch')
    return exe, version


def package(exe, version):
    headers = subprocess.check_output([str(MINGW / 'objdump.exe'), '-p', str(exe)], text=True)
    if 'file format pei-x86-64' not in headers or 'Windows GUI' not in headers:
        raise RuntimeError('Unexpected PE format or subsystem')
    for field in ('OSystemVersion', 'SubsystemVersion'):
        major = int(re.search(r'^Major' + field + r'\s+(\d+)', headers, re.M)[1])
        minor = int(re.search(r'^Minor' + field + r'\s+(\d+)', headers, re.M)[1])
        if (major, minor) > (6, 1):
            raise RuntimeError('PE requires a newer Windows version: ' + field)
    forbidden = r'WaitOnAddress|WakeByAddress(?:All|Single)|GetSystemTimePreciseAsFileTime|ProcessPrng|CreateFile2|GetDpiForWindow|SetThreadDescription|(?:Create|Resize|Close)PseudoConsole|bcryptprimitives[.]dll|shcore[.]dll|api-ms-win-core-synch-l1-2-0[.]dll|libstdc[+][+]-6[.]dll|libgcc_s_seh-1[.]dll|libwinpthread-1[.]dll'
    if re.search(forbidden, headers, flags=re.I):
        raise RuntimeError('Unexpected static import: ' + re.search(forbidden, headers, flags=re.I)[0])
    output = ROOT / 'deploy/output' / ('QingzhouRemote-Win7-x64-' + version + '-graphics-test.zip')
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        staged = Path(tmp) / output.name
        with ZipFile(staged, 'w', compression=ZIP_DEFLATED) as z:
            z.write(exe, exe.name)
            for name in ('Win7-Graphics-Test.cmd', 'Win7-Startup-Report.cmd', 'Win7-Graphics.txt', 'Win7-Mesa.md'):
                z.write(HERE / name, name)
        with ZipFile(staged) as z:
            if z.testzip() or z.read(exe.name) != exe.read_bytes():
                raise RuntimeError('ZIP verification failed')
        staged.replace(output)
    print(output, hashlib.sha256(output.read_bytes()).hexdigest())


if __name__ == '__main__':
    package(*build())
