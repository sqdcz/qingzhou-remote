import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import vm from 'node:vm';

const source = await readFile(new URL('../providers/crossdesk/provider.js', import.meta.url), 'utf8');

function provider(fragment, replies = {}) {
  const fields = new Map();
  const sent = [];
  const sockets = [];
  const connected = [];
  const config = { signalingUrl: '' };
  let submit;
  function field(id) {
    if (!fields.has(id)) fields.set(id, { addEventListener(_, handler) { submit = handler; } });
    return fields.get(id);
  }
  class Socket {
    constructor(address) {
      this.address = address;
      sockets.push(this);
      queueMicrotask(() => this.onopen?.());
    }
    send(payload) {
      sent.push([this.address, JSON.parse(payload)]);
      if (replies[this.address]) queueMicrotask(() => this.onmessage?.({ data: JSON.stringify(replies[this.address]) }));
    }
    close() { this.closed = true; }
  }
  vm.runInNewContext(source, {
    document: { getElementById: field }, history: { replaceState() {} }, location: { hash: fragment },
    URLSearchParams, URL, AbortController, WebSocket: Socket, setTimeout, clearTimeout, CONFIG: config,
    connectSignaling() { connected.push(config.signalingUrl); },
  });
  return { field, sockets, sent, connected, submit: () => submit({ preventDefault() {} }) };
}

test('a preset only fills the field, and a single node needs no probe', async () => {
  const app = provider('#server=wss://a.test/custom');
  assert.equal(app.field('signaling-url').value, 'wss://a.test/custom');
  assert.deepEqual(app.connected, []);
  assert.equal(app.sockets.length, 0);
  await app.submit();
  assert.deepEqual(app.connected, ['wss://a.test/custom']);
  assert.deepEqual(app.sent, []);
});

test('only the first responsive parallel node owns the credential form', async () => {
  const app = provider('#server=wss://slow.test&server=wss://fast.test&mode=parallel', {
    'wss://fast.test/': { type: 'login', user_id: '123456789' },
  });
  await app.submit();
  assert.deepEqual(app.connected, ['wss://fast.test/']);
  assert.equal(app.field('signaling-url').value, 'wss://fast.test/');
  assert.equal(app.field('credentials-panel').hidden, false);
  assert.deepEqual(app.sent.map(([, message]) => message), Array(2).fill({ type: 'login', user_id: 'web' }));
  assert.ok(app.sockets.every(socket => socket.closed));
});

test('failed ordered nodes release sockets before the next login', async () => {
  const app = provider('#server=wss://first.test&server=wss://second.test', {
    'wss://first.test/': { type: 'login', status: 'fail' },
    'wss://second.test/': { type: 'login', user_id: '123456789' },
  });
  await app.submit();
  assert.deepEqual(app.sent.map(([url]) => url), ['wss://first.test/', 'wss://second.test/']);
  assert.deepEqual(app.connected, ['wss://second.test/']);
});

test('URLs containing credentials or using an insecure scheme start no network access', async () => {
  for (const value of ['ws://a.test', 'wss://name:pass@a.test', 'wss://a.test/?token=secret', 'wss://a.test/#secret']) {
    const app = provider('');
    app.field('signaling-url').value = value;
    await app.submit();
    assert.equal(app.sockets.length, 0);
    assert.deepEqual(app.connected, []);
    assert.notEqual(app.field('credentials-panel').hidden, false);
  }
});
