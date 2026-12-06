"""Run offline: python3 -B deploy/linux/test_upgrade_server.py"""
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch
import zipfile

spec = importlib.util.spec_from_file_location('upgrade', Path(__file__).with_name('upgrade-server.py'))
upgrade = importlib.util.module_from_spec(spec)
spec.loader.exec_module(upgrade)


class UpgradeTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def prepare(self, host='x86_64', machine=62, digest=None, offline=False, **fields):
        arch = 'arm64' if host == 'aarch64' else 'x64'
        name = f'QingzhouRemote-Server-Linux-{arch}.zip'
        binary = bytearray(64)
        binary[:7] = b'\x7fELF\x02\x01\x01'
        binary[16:20] = bytes((3, 0, machine, 0))
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, 'w') as package:
            package.writestr('server/qzoj-server', binary)
            package.writestr('../untrusted', 'ignored')
        data = archive.getvalue()
        url = f'https://github.com/sqdcz/qingzhou-remote/releases/download/v2/{name}'
        asset = dict(name=name, size=len(data), browser_download_url=url,
                     digest='sha256:' + hashlib.sha256(data).hexdigest() if digest is None else digest)
        release = dict(tag_name='v2', draft=False, prerelease=False, assets=[asset])
        release.update(fields)
        responses = {'https://api.github.com/repos/sqdcz/qingzhou-remote/releases/tags/v2':
                     json.dumps(release).encode(), url: data}
        opener = Mock()
        opener.open.side_effect = lambda url, timeout: io.BytesIO(responses[url])
        with patch.object(upgrade, 'build_opener', return_value=opener), patch.object(upgrade.platform, 'machine', return_value=host):
            if offline:
                opener.open.side_effect = AssertionError('offline upgrade used network')
                asset_path = self.root / 'offline.zip'
                metadata_path = self.root / 'trusted.json'
                asset_path.write_bytes(data)
                metadata_path.write_text(json.dumps(release), encoding='utf-8')
                return upgrade.prepare('v2', self.root, asset_path, metadata_path)
            return upgrade.prepare('v2', self.root)

    def test_x64(self):
        self.assertEqual(self.prepare().read_bytes()[18], 62)
        self.assertEqual({p.name for p in self.root.iterdir()}, {'release.zip', 'candidate'})

    def test_offline_archive_and_independent_metadata(self):
        self.assertEqual(self.prepare(offline=True).read_bytes()[18], 62)

    def test_corrupt_offline_archive_is_rejected(self):
        with self.assertRaisesRegex(ValueError, 'digest mismatch'):
            self.prepare(offline=True, digest='sha256:' + '0' * 64)

    def test_arm64(self):
        self.assertEqual(self.prepare(host='aarch64', machine=183).read_bytes()[18], 183)

    def test_reject_before_replacement(self):
        for options in ({'digest': ''}, {'digest': 'sha256:' + '0' * 64}, {'machine': 183},
                        {'tag_name': 'other'}, {'prerelease': True}, {'assets': []}):
            with self.subTest(options=options), self.assertRaises(ValueError):
                self.prepare(**options)
            for p in self.root.iterdir():
                p.unlink()

    def transaction(self, fail):
        live = self.root / 'qzoj-server'
        live.write_bytes(b'old')
        candidate = self.root / 'candidate'
        candidate.write_bytes(b'new')
        state = [self.root / 'server.env', self.root / 'qzoj.db']
        for p in state:
            p.write_bytes(os.urandom(300))
        before = [p.read_bytes() for p in state]
        units = {'api.service': {8080}, 'relay.service': {21117}, 'signal.service': {21116}}
        starts = []

        def restart(selected, path):
            self.assertEqual(selected, units)
            starts.append(path.read_bytes())
            if fail and starts == [b'new']:
                raise RuntimeError('health failed')

        with patch.object(upgrade, 'systemctl') as ctl, patch.object(upgrade, 'restart', side_effect=restart):
            if fail:
                with self.assertRaisesRegex(RuntimeError, 'health failed'):
                    upgrade.replace(units, live, candidate)
                ctl.assert_called_once_with('reset-failed', *units)
            else:
                upgrade.replace(units, live, candidate)
        self.assertEqual(starts, [b'new', b'old'] if fail else [b'new'])
        self.assertEqual(live.read_bytes(), starts[-1])
        self.assertEqual([p.read_bytes() for p in state], before)

    def test_replace(self):
        self.transaction(False)

    def test_rollback(self):
        self.transaction(True)

    def test_listener_must_belong_to_main_pid(self):
        proc = self.root / '321'
        proc.mkdir()
        binary = proc / 'exe'
        binary.write_bytes(b'installed')
        (proc / 'cmdline').write_bytes(b'qzoj-server\0relay\0')
        (proc / 'environ').write_bytes(b'QZOJ_RELAY_PORT=23000\0')
        units = {'relay.service': upgrade.endpoints(proc)}
        self.assertEqual(units['relay.service'], ({23000}, None))
        with patch.object(upgrade, 'process', return_value=proc), patch.object(upgrade.subprocess, 'check_output') as ss:
            for pid, expected in [(321, True), (3210, False)]:
                ss.return_value = f'LISTEN 0 128 *:23000 *:* users:(("qzoj-server",pid={pid},fd=4))'
                self.assertEqual(upgrade.healthy(units, binary), expected)

    def test_unhealthy_api_fails_despite_active_listener(self):
        proc = self.root / '321'
        proc.mkdir()
        binary = proc / 'exe'
        binary.touch()
        units = {'api.service': ({8080}, ('127.0.0.1', 8080))}
        listener = 'LISTEN 0 128 *:8080 *:* users:(("qzoj-server",pid=321,fd=4))'
        with patch.object(upgrade, 'process', return_value=proc), patch.object(upgrade.subprocess, 'check_output', return_value=listener), patch.object(upgrade.http.client, 'HTTPConnection') as conn:
            for status, expected in [(200, True), (503, False)]:
                conn.return_value.getresponse.return_value.status = status
                self.assertEqual(upgrade.healthy(units, binary), expected)


if __name__ == '__main__':
    unittest.main()
