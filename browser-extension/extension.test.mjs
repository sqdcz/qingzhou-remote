import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { parseHostOrigin } from './host-origin.mjs';

test('Manifest V3 declares a popup with zero permissions and no background', async () => {
  const manifest = JSON.parse(await readFile(new URL('./manifest.json', import.meta.url), 'utf8'));
  assert.equal(manifest.manifest_version, 3);
  assert.equal(manifest.action.default_popup, 'popup.html');
  assert.deepEqual(Object.keys(manifest).sort(), [
    'action', 'content_security_policy', 'description', 'icons', 'manifest_version', 'name', 'version',
  ]);
  assert.equal(manifest.icons['128'], 'icon.png');
  assert.equal(manifest.action.default_icon, manifest.icons['128']);
  const icon = await readFile(new URL('./icon.png', import.meta.url));
  assert.equal(icon.readUInt32BE(16), 128);
  assert.equal(icon.readUInt32BE(20), 128);
  assert.match(manifest.content_security_policy.extension_pages, /default-src 'none'/);
  const popup = await readFile(new URL('./popup.html', import.meta.url), 'utf8');
  assert.match(popup, /src="popup\.mjs"/);
});

test('accepts explicit HTTPS and loopback development origins', () => {
  const cases = [
    [' HTTPS://Qingzhou.example:443/ ', 'https://qingzhou.example'],
    ['https://qingzhou.example:8443', 'https://qingzhou.example:8443'],
    ['https://[2001:db8::1]:8443', 'https://[2001:db8::1]:8443'],
    ['http://localhost:8080/', 'http://localhost:8080'],
    ['http://127.0.0.1:8080', 'http://127.0.0.1:8080'],
    ['http://[::1]:8080', 'http://[::1]:8080'],
  ];
  for (const [input, expected] of cases) {
    assert.equal(parseHostOrigin(input), expected, input);
  }
});

test('rejects credentials, paths, and nonliteral loopback HTTP', () => {
  const cases = [
    '', 'qingzhou.example', '//qingzhou.example', 'http://qingzhou.example',
    'http://192.168.1.2:8080', 'http://localhost.example:8080', 'http://localhost.:8080',
    'http://127.1', 'http://2130706433', 'http://[::ffff:127.0.0.1]',
    'https://user:secret@qingzhou.example', 'https://@qingzhou.example',
    'https://qingzhou.example/web', 'https://qingzhou.example/..',
    'https://qingzhou.example/?token=secret', 'https://qingzhou.example#',
    'https://qingzhou.example\\@other.example', 'https://qingzhou.example:',
    'https://qingzhou.example:65536', 'file:///web', 'javascript:alert(1)',
  ];
  for (const input of cases) {
    assert.equal(parseHostOrigin(input), null, input);
  }
});

test('popup opens /web, saves only the origin, and can retry', async (t) => {
  const listeners = new Map();
  const addEventListener = (type, callback) => listeners.set(type, callback);
  const error = { textContent: '' };
  const button = { disabled: false };
  const input = { value: '', focus() {}, addEventListener };
  const form = { querySelector: () => button, addEventListener };
  const elements = new Map([['#launcher', form], ['#origin', input], ['#error', error]]);
  const opened = [];
  const stored = new Map();
  const launch = async (options) => opened.push(options);
  const tabs = { create: launch };
  const storage = { getItem: (key) => stored.get(key), setItem: (key, value) => stored.set(key, value) };
  for (const [name, value] of Object.entries({
    document: { querySelector: (key) => elements.get(key) }, chrome: { tabs }, localStorage: storage,
  })) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { configurable: true, value });
    t.after(() => {
      if (previous) Object.defineProperty(globalThis, name, previous);
      else delete globalThis[name];
    });
  }
  async function submit() {
    let prevented = false;
    await listeners.get('submit')({ preventDefault() { prevented = true; } });
    assert.equal(prevented, true);
  }

  await import('./popup.mjs');
  assert.equal(input.value, '');
  input.value = 'https://Qingzhou.example:8443/';
  await submit();
  assert.deepEqual(opened, [{ url: 'https://qingzhou.example:8443/web' }]);
  assert.deepEqual([...stored], [['qingzhouHostOrigin', 'https://qingzhou.example:8443']]);

  await import('./popup.mjs?reopened');
  assert.equal(input.value, 'https://qingzhou.example:8443');
  input.value = 'https://user:secret@qingzhou.example';
  await submit();
  assert.equal(opened.length, 1);
  assert.equal(stored.get('qingzhouHostOrigin'), 'https://qingzhou.example:8443');
  assert.notEqual(error.textContent, '');
  listeners.get('input')();
  assert.equal(error.textContent, '');

  input.value = 'http://127.0.0.1:8080';
  tabs.create = async () => { throw new Error('Cannot launch tab'); };
  await submit();
  assert.equal(opened.length, 1);
  assert.notEqual(error.textContent, '');
  assert.equal(button.disabled, false);

  tabs.create = launch;
  storage.setItem = () => { throw new Error('Storage unavailable'); };
  await submit();
  assert.deepEqual(opened[1], { url: 'http://127.0.0.1:8080/web' });
  assert.equal(error.textContent, '');
});
