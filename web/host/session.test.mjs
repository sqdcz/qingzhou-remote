import assert from 'node:assert/strict';
import { test } from 'node:test';
import { HostSession } from './session.mjs';
import { FrameStream, JPEG, Kind, Reader, WEB, Writer, frame, sessionSecrets } from '../viewer/protocol.mjs';
import { readVideo } from '../viewer/video.mjs';

const INCOMING = 7;
const ANSWER = 8;
const SESSION = 16_607_788_522_918_469_001n;
const IMAGE = Uint8Array.of(0xff, 0xd8, 0xff, 0xd9);

class DisplayTrack extends EventTarget {
  readyState = 'live';
  stop() { this.readyState = 'ended'; }
  browserStop() {
    this.stop();
    this.dispatchEvent(new Event('ended'));
  }
}

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}

function makeHarness(t, picker, jpeg) {
  const track = new DisplayTrack();
  const stream = { getTracks: () => [track], getVideoTracks: () => [track] };
  const sockets = [];
  let update;
  let selections = 0;
  let jpegCalls = 0;
  let released = 0;

  class Socket extends EventTarget {
    static OPEN = 1;
    readyState = 0;
    bufferedAmount = 0;
    sent = [];
    #outgoing = new FrameStream();

    constructor(url) {
      super();
      this.url = url;
      sockets.push(this);
    }

    open() {
      this.readyState = Socket.OPEN;
      this.dispatchEvent(new Event('open'));
    }

    close() {
      this.readyState = 3;
      this.dispatchEvent(new Event('close'));
    }

    send(chunk) {
      assert.equal(this.readyState, Socket.OPEN);
      this.#outgoing.push(chunk, (kind, payload) => this.sent.push({ kind, payload }));
    }

    receive(kind, writer = new Writer()) {
      this.dispatchEvent(new MessageEvent('message', { data: frame(kind, writer.finish()).buffer }));
    }

    packets(kind) { return this.sent.filter(packet => packet.kind === kind).map(packet => packet.payload); }
  }

  const host = new HostSession({
    address: { signal: 'wss://test.example/ws', relay: 'wss://test.example/relay-ws' },
    selectDisplay: () => {
      selections++;
      return picker ? picker(stream) : Promise.resolve(stream);
    },
    capture: {
      prepare: async selected => { assert.equal(selected, stream); },
      release: selected => {
        assert.equal(selected, stream);
        released++;
      },
      size: () => ({ width: 960, height: 540 }),
      jpeg: () => {
        jpegCalls++;
        const image = { width: 960, height: 540, bytes: IMAGE };
        return jpeg ? jpeg(image) : Promise.resolve(image);
      },
    },
    changed: state => { update = state; },
    Socket,
  });
  t.after(() => host.stop());
  host.start();
  const signal = sockets[0];
  signal.open();
  signal.receive(Kind.HelloAck, new Writer().bool(true).string('').u64(0n).bool(false));
  assert.equal(update.state, 'idle');
  const password = update.password;

  return {
    host, track, signal, sockets, password,
    get update() { return update; },
    get selections() { return selections; },
    get jpegCalls() { return jpegCalls; },
    get released() { return released; },
    incoming(session = SESSION, supplied = password) {
      signal.receive(INCOMING, new Writer().u64(session).string('72134937').string('测试观看方')
        .u32(WEB).bool(false).bool(false).string(supplied));
    },
    grant(session = SESSION) {
      signal.receive(Kind.RelayGrant, new Writer().u64(session).bool(true).string('')
        .string('other.example:21117').string('test-token').bool(true));
    },
  };
}

function answers(signal) {
  return signal.packets(ANSWER).map(payload => {
    const reader = new Reader(payload);
    const answer = { id: reader.u64(), accepted: reader.bool(), reason: reader.string(), passwordOk: reader.bool() };
    reader.end();
    return answer;
  });
}

async function pair(harness) {
  const { host, sockets } = harness;
  harness.incoming();
  await host.choose();
  await host.accept();
  harness.grant();
  const relay = sockets[1];
  assert.equal(relay.url, 'wss://test.example/relay-ws');
  relay.open();
  const [auth] = relay.packets(Kind.RelayAuth);
  const request = new Reader(auth);
  assert.equal(request.u64(), SESSION);
  assert.equal(request.string(), 'test-token');
  assert.equal(request.bool(), false);
  request.end();
  relay.receive(Kind.RelayAuth, new Writer().bool(true).string('').bool(true));
  assert.equal(harness.update.state, 'pairing');
  relay.receive(Kind.RelayAuth, new Writer().bool(true).string('').bool(false));
  assert.equal(harness.update.state, 'auth');
  return relay;
}

function sendAuth(relay, digest) {
  relay.receive(Kind.Auth, new Writer().u64(SESSION).bytes(digest).string('viewer').u32(WEB).u8(JPEG));
}

test('a correct password and a local preview do not accept the session', async t => {
  const h = makeHarness(t);
  await h.host.choose();
  h.incoming(SESSION + 1n, 'wrong-password');
  assert.equal(h.update.state, 'idle');
  assert.equal(answers(h.signal)[0].passwordOk, false);
  h.incoming();
  await h.host.accept();
  h.grant();
  assert.equal(h.update.state, 'pending');
  assert.equal(h.selections, 0);
  assert.equal(h.sockets.length, 1);
  assert.equal(answers(h.signal).length, 1);

  await h.host.choose();
  assert.equal(h.update.state, 'preview');
  assert.equal(h.selections, 1);
  assert.equal(h.jpegCalls, 0);
  assert.equal(answers(h.signal).length, 1);
  assert.equal(h.sockets.length, 1);

  h.host.endShare();
  const rejected = answers(h.signal).at(-1);
  assert.equal(rejected.id, SESSION);
  assert.equal(rejected.accepted, false);
  assert.equal(h.track.readyState, 'ended');
  assert.equal(h.released, 1);
});

test('a display picker resolving after local rejection closes all returned tracks', async t => {
  const selection = deferred();
  const h = makeHarness(t, stream => selection.promise.then(() => stream));
  h.incoming();
  const choosing = h.host.choose();
  h.host.endShare();
  assert.equal(h.update.state, 'idle');
  h.incoming(SESSION + 1n);
  assert.equal(answers(h.signal).length, 2);
  assert.ok(answers(h.signal).every(answer => !answer.accepted));
  selection.resolve();
  await choosing;
  assert.equal(h.track.readyState, 'ended');
  assert.equal(h.jpegCalls, 0);
  assert.equal(h.sockets.length, 1);
});

test('approved relay sends native-format encrypted JPEG and local stop discards pending encodes', async t => {
  const second = deferred();
  const secondStarted = deferred();
  let encodeCalls = 0;
  const h = makeHarness(t, undefined, image => {
    if (encodeCalls++ === 0) return Promise.resolve(image);
    secondStarted.resolve();
    return second.promise.then(() => image);
  });
  const relay = await pair(h);
  assert.deepEqual(answers(h.signal), [{ id: SESSION, accepted: true, reason: '', passwordOk: true }]);
  assert.notEqual(h.update.password, h.password);
  const { digest, cipher } = await sessionSecrets(SESSION, h.password);
  t.after(() => cipher.clear());
  assert.equal(h.jpegCalls, 0);
  sendAuth(relay, digest);
  await Promise.resolve();
  const ack = new Reader(relay.packets(Kind.AuthAck)[0]);
  assert.equal(ack.bool(), true);
  assert.equal(ack.string(), '');
  assert.deepEqual([ack.u32(), ack.u32(), ack.u8()], [960, 540, JPEG]);
  ack.end();
  const [encoded] = relay.packets(Kind.Video);
  assert.notDeepEqual(encoded.subarray(-4), IMAGE);
  const decoded = readVideo(new Reader(cipher.decrypt(encoded)));
  assert.equal(decoded.full, true);
  assert.deepEqual([decoded.width, decoded.height, decoded.data], [960, 540, IMAGE]);
  assert.throws(() => cipher.decrypt(encoded), /重复或乱序/);

  relay.receive(Kind.Input, new Writer().string('ignored input'));
  assert.equal(h.update.state, 'streaming');
  await secondStarted.promise;
  h.host.endShare();
  second.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(relay.packets(Kind.Video).length, 1);
  assert.equal(relay.packets(Kind.Bye).length, 1);
  assert.equal(relay.readyState, 3);
  assert.equal(h.track.readyState, 'ended');
  assert.equal(h.released, 1);
});

test('backpressure pauses encoding and retries after draining', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const h = makeHarness(t);
  const relay = await pair(h);
  const { digest } = await sessionSecrets(SESSION, h.password);
  relay.bufferedAmount = 80_000; // Above 100 ms at 6 Mbps, below the old 256 KiB limit.
  sendAuth(relay, digest);
  t.mock.timers.tick(40);
  assert.equal(h.jpegCalls, 0);
  relay.bufferedAmount = 0;
  t.mock.timers.tick(79);
  assert.equal(h.jpegCalls, 0);
  t.mock.timers.tick(1);
  await Promise.resolve();
  assert.equal(h.jpegCalls, 1);
  assert.equal(relay.packets(Kind.Video).length, 1);
});

test('a bad relay digest fails before encoding and stops capture', async t => {
  const h = makeHarness(t);
  const relay = await pair(h);
  sendAuth(relay, new Uint8Array(32));
  const ack = new Reader(relay.packets(Kind.AuthAck)[0]);
  assert.equal(ack.bool(), false);
  assert.equal(h.track.readyState, 'ended');
  assert.equal(h.update.state, 'idle');
  assert.equal(h.jpegCalls, 0);
});

test('browser Stop Sharing rejects an unapproved preview', async t => {
  const h = makeHarness(t);
  h.incoming();
  await h.host.choose();
  h.track.browserStop();
  assert.equal(h.update.state, 'idle');
  assert.equal(answers(h.signal)[0].accepted, false);
  assert.equal(h.released, 1);
  assert.equal(h.jpegCalls, 0);
});
