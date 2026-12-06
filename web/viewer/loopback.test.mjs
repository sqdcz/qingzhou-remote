// Install playwright-core and ws in a temporary directory, then run this with Node 22.
// QINGZHOU_FIXTURE_TOOLS is that directory. QINGZHOU_BROWSER can point to a Chromium binary.
import assert from 'node:assert/strict';
import { createCipheriv, createDecipheriv, createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { FrameStream, JPEG, Kind, Reader, WEB, Writer, frame, sessionSecrets } from './protocol.mjs';

const requireFixture = process.env.QINGZHOU_FIXTURE_TOOLS
  ? createRequire(join(process.env.QINGZHOU_FIXTURE_TOOLS, 'package.json')) : createRequire(import.meta.url);
const { chromium } = requireFixture('playwright-core');
const { WebSocketServer } = requireFixture('ws');
const target = '012345678';
const password = '测试-781125';
let approvals = 0;
let denied = 0;
let relayRequests = 0;
let input = [];
let endPeer;
let tamper;
let fixtureError;
let images;

function raw64(value, littleEndian = false) {
  const out = Buffer.alloc(8);
  if (littleEndian) out.writeBigUInt64LE(value);
  else out.writeBigUInt64BE(value);
  return out;
}

function hash(prefix, session) {
  return createHash('sha256').update(prefix).update(raw64(session)).update(password).digest();
}

function hostEncrypt(key, seq, plaintext) {
  const nonce = Buffer.concat([raw64(seq), Buffer.from([0, 0, 0, 1])]);
  const cipher = createCipheriv('chacha20-poly1305', key, nonce, { authTagLength: 16 });
  return Buffer.concat([raw64(seq), cipher.update(plaintext), cipher.final(), cipher.getAuthTag()]);
}

function hostDecrypt(key, wire) {
  const nonce = Buffer.concat([wire.subarray(0, 8), Buffer.alloc(4)]);
  const payload = wire.subarray(8);
  const decipher = createDecipheriv('chacha20-poly1305', key, nonce, { authTagLength: 16 });
  decipher.setAuthTag(payload.subarray(-16));
  return Buffer.concat([decipher.update(payload.subarray(0, -16)), decipher.final()]);
}

function send(socket, kind, writer) {
  socket.send(frame(kind, writer?.finish()));
}

function receive(socket, callback) {
  const stream = new FrameStream();
  socket.on('message', (bytes, binary) => {
    try {
      assert(binary);
      stream.push(bytes, (kind, payload) => callback(kind, new Reader(payload), payload));
    } catch (error) {
      fixtureError = error;
      socket.close();
    }
  });
}

// Independently exercise Rust-compatible derivation, nonce direction, gaps and replay rejection.
const vectorSession = 0xf10123456789a1b2n;
const vector = await sessionSecrets(vectorSession, '  ' + password + '');
const vectorKey = hash('qingzhou-e2ee-v1', vectorSession);
assert.deepEqual(Buffer.from(vector.digest), hash('qingzhou-auth-v1', vectorSession));
assert.deepEqual(hostDecrypt(vectorKey, Buffer.from(vector.cipher.encrypt(Uint8Array.of(1)))), Buffer.from([1]));
const validCiphertext = hostEncrypt(vectorKey, 7n, Buffer.from([2, 3]));
const badCiphertext = Buffer.from(validCiphertext);
badCiphertext[badCiphertext.length - 1] ^= 0x80;
assert.throws(() => vector.cipher.decrypt(badCiphertext), /加密验证/);
assert.deepEqual(Buffer.from(vector.cipher.decrypt(validCiphertext)), Buffer.from([2, 3]));
assert.throws(() => vector.cipher.decrypt(validCiphertext), /重复/);
assert.deepEqual(raw64(vectorSession, true), Buffer.from(new Writer().u64(vectorSession).finish()));
assert.throws(() => new FrameStream().push(Buffer.alloc(4), () => {}), /帧长度/);

const signal = new WebSocketServer({ noServer: true });
const relay = new WebSocketServer({ noServer: true });
const accepted = new Set();
const allowConsent = [];
signal.on('connection', socket => {
  let session;
  let viewerId;
  receive(socket, (kind, reader) => {
    if (kind === Kind.Hello) {
      viewerId = reader.string();
      assert.match(viewerId, /^\d{9}$/);
      assert.notEqual(viewerId, target);
      assert.equal(reader.string(), '轻舟网页主控');
      assert.equal(reader.u32(), WEB);
      assert.equal(reader.string(), 'web-viewer/1');
      reader.end();
      const ack = frame(Kind.HelloAck, new Writer().bool(true).string('').u64(0).bool(false).finish());
      // Partial header, remaining header/payload, and a coalesced unrelated frame.
      socket.send(ack.subarray(0, 2));
      socket.send(Buffer.concat([ack.subarray(2), frame(Kind.Heartbeat)]));
    } else if (kind === Kind.Query) {
      assert.equal(reader.string(), target);
      reader.end();
      send(socket, Kind.QueryAck, new Writer().string(target).bool(true).string('Fixture desktop').u32(0));
    } else if (kind === Kind.Connect) {
      session = reader.u64();
      assert.equal(reader.string(), target);
      reader.string();
      assert.equal(reader.u32(), WEB);
      assert.equal(reader.bool(), true);
      assert.equal(reader.string(), password);
      reader.end();
      const answer = approved => {
        if (approved) {
          approvals++;
          accepted.add(session);
        } else {
          denied++;
        }
        send(socket, Kind.AnswerBack, new Writer().u64(session).bool(approved)
          .string(approved ? '' : '对方拒绝了测试连接').string('Fixture desktop').u32(0).u64(0));
      };
      // Ignore a positive answer for a different session.
      send(socket, Kind.AnswerBack, new Writer().u64(session ^ 1n).bool(true).string('').string('').u32(0).u64(0));
      allowConsent.push(answer);
    } else if (kind === Kind.RelayRequest) {
      relayRequests++;
      assert.equal(reader.u64(), session);
      assert(accepted.has(session));
      assert.equal(reader.string(), target);
      reader.end();
      send(socket, Kind.RelayGrant, new Writer().u64(session).bool(true).string('').string('ignored:1')
        .string('fixture:' + session).bool(false));
    } else {
      assert.equal(kind, Kind.Heartbeat);
    }
  });
});

function jpegRect(seq, x, y, width, height, bytes, key) {
  return new Writer().u32(seq).u32(x).u32(y).u32(width).u32(height).u32(32).u32(24)
    .u64(bytes.length).bytes(bytes).bool(key).finish();
}

relay.on('connection', socket => {
  let session;
  let key;
  let paired = false;
  receive(socket, (kind, reader, payload) => {
    if (kind === Kind.RelayAuth) {
      session = reader.u64();
      assert(accepted.delete(session));
      assert.equal(reader.string(), 'fixture:' + session);
      assert.equal(reader.bool(), true);
      reader.end();
      send(socket, Kind.RelayAuth, new Writer().bool(true).string('').bool(true));
      setTimeout(() => {
        paired = true;
        send(socket, Kind.RelayAuth, new Writer().bool(true).string('').bool(false));
      }, 100);
    } else if (kind === Kind.Auth) {
      assert(paired);
      assert.equal(reader.u64(), session);
      assert.deepEqual(Buffer.from(reader.bytes(32)), hash('qingzhou-auth-v1', session));
      assert.equal(reader.string(), '轻舟网页主控');
      assert.equal(reader.u32(), WEB);
      assert.equal(reader.u8(), JPEG);
      reader.end();
      key = hash('qingzhou-e2ee-v1', session);
      const ack = frame(Kind.AuthAck, new Writer().bool(true).string('').u32(64).u32(48).u8(JPEG).finish());
      const full = frame(Kind.Video, hostEncrypt(key, 2n, jpegRect(1, 0, 0, 32, 24, images.full, true)));
      const patch = frame(Kind.Video, hostEncrypt(key, 3n, jpegRect(2, 8, 9, 8, 8, images.patch, false)));
      socket.send(Buffer.concat([ack, full.subarray(0, 69)]));
      socket.send(Buffer.concat([full.subarray(69), patch]));
      tamper = () => {
        const corrupted = hostEncrypt(key, 4n, jpegRect(3, 8, 9, 8, 8, images.patch, false));
        corrupted[corrupted.length - 1] ^= 1;
        socket.send(frame(Kind.Video, corrupted));
      };
    } else if (kind === Kind.Input) {
      const event = new Reader(hostDecrypt(key, Buffer.from(payload)));
      const tag = event.u32();
      if (tag === 0) {
        const [x, y, action] = [event.u32(), event.u32(), event.u32()];
        input.push([tag, x, y, action, action ? event.u32() | 0 : null]);
      } else if (tag === 1) {
        input.push([tag, event.u32(), event.bool()]);
      }
      event.end();
    } else if (kind === Kind.Control) {
      assert.equal(new Reader(hostDecrypt(key, Buffer.from(payload))).u32(), 0);
    } else if (kind === Kind.Bye) {
      endPeer = true;
    } else {
      assert.fail('Unexpected relay kind ' + kind);
    }
  });
});

const server = createServer(async (req, res) => {
  const url = req.url;
  try {
    if (url !== '/viewer.html' && !/^\/viewer\/(?:vendor\/)?[\w.-]+\.(?:mjs|css)$/.test(url)) {
      res.writeHead(404).end();
      return;
    }
    const type = url.endsWith('.mjs') ? 'application/javascript' : url.endsWith('.css') ? 'text/css' : 'text/html';
    res.writeHead(200, {
      'Content-Type': type,
      'Content-Security-Policy': "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'",
    }).end(await readFile(new URL('..' + url, import.meta.url)));
  } catch (error) {
    fixtureError = error;
    res.destroy(error);
  }
});
server.on('upgrade', (req, socket, head) => {
  const service = { '/ws': signal, '/relay-ws': relay }[req.url];
  if (service) service.handleUpgrade(req, socket, head, client => service.emit('connection', client));
  else socket.destroy();
});
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));

async function waitUntil(ready, description) {
  for (let i = 0; i < 100; i++) {
    if (fixtureError) throw fixtureError;
    if (ready()) return;
    await delay(25);
  }
  assert.fail('Timed out waiting for ' + description);
}

let browser;
try {
  browser = await chromium.launch(process.env.QINGZHOU_BROWSER
    ? { executablePath: process.env.QINGZHOU_BROWSER } : { channel: 'msedge' });
  const page = await browser.newPage();
  page.setDefaultTimeout(5_000);
  page.on('pageerror', error => { fixtureError = error; });
  const jpegData = await page.evaluate(() => {
    const makeImage = (width, height, color) => {
      const image = document.createElement('canvas');
      image.width = width;
      image.height = height;
      const ctx = image.getContext('2d');
      ctx.fillStyle = color;
      ctx.fillRect(0, 0, width, height);
      return image.toDataURL('image/jpeg', 1).split(',')[1];
    };
    return { full: makeImage(32, 24, '#ff0000'), patch: makeImage(8, 8, '#00ff00') };
  });
  images = Object.fromEntries(Object.entries(jpegData).map(([name, data]) => [name, Buffer.from(data, 'base64')]));
  await page.goto('http://127.0.0.1:' + server.address().port + '/viewer.html');

  const connect = async () => {
    await page.locator('#device').fill(target);
    await page.locator('#password').fill(password);
    await page.locator('#connect').click();
    await waitUntil(() => allowConsent.length, 'remote consent request');
    assert.equal(await page.locator('#password').inputValue(), '');
    assert.equal(await page.locator('#screen').isVisible(), false);
    return allowConsent.shift();
  };
  const deny = await connect();
  await delay(150);
  assert.equal(relayRequests, 0);
  deny(false);
  await page.getByText('对方拒绝了测试连接').waitFor();
  assert.equal(relayRequests, 0);
  assert.equal(denied, 1);

  const approve = await connect();
  approve(true);
  await page.locator('#screen').waitFor();
  await page.waitForFunction(() => {
    const context = document.querySelector('#screen').getContext('2d');
    const [red, green] = context.getImageData(10, 10, 1, 1).data;
    const [base] = context.getImageData(2, 2, 1, 1).data;
    return red < 10 && green > 245 && base > 245;
  });
  const canvas = await page.locator('#screen').boundingBox();
  const mouseX = Math.ceil(canvas.x + canvas.width / 2);
  const mouseY = Math.ceil(canvas.y + canvas.height / 2);
  const inputX = Math.floor((mouseX - canvas.x) / canvas.width * 64);
  const inputY = Math.floor((mouseY - canvas.y) / canvas.height * 48);
  await page.mouse.click(mouseX, mouseY);
  await page.mouse.move(mouseX, mouseY);
  await page.mouse.wheel(0, 120);
  await page.keyboard.down('a');
  await page.keyboard.press('Escape'); // Esc releases held keys and returns focus to Disconnect.
  await page.keyboard.up('a');
  await waitUntil(() => input.some(event => event[3] === 3) && input.some(event => event[0] === 1 && !event[2]), 'remote browser input');
  for (const [action, value] of [[1, 0], [2, 0], [3, -1]]) {
    const expected = [0, inputX, inputY, action, value];
    assert(input.some(event => event.join(',') === expected.join(',')), JSON.stringify({ expected, input }));
  }
  assert(input.some(event => event.join(',') === '1,65,true'));
  assert(input.some(event => event.join(',') === '1,65,false'));
  assert.equal(await page.locator('#disconnect').evaluate(element => document.activeElement === element), true);
  await page.locator('#disconnect').click();
  await waitUntil(() => endPeer, 'remote disconnect');
  assert.equal(await page.locator('#screen').isVisible(), false);

  const approveAgain = await connect();
  approveAgain(true);
  await page.locator('#screen').waitFor();
  tamper();
  await page.getByText('画面数据未通过加密验证').waitFor();
  assert.equal(await page.locator('#screen').isVisible(), false);
  assert.equal(approvals, 2);
  assert.equal(relayRequests, 2);
  if (fixtureError) throw fixtureError;
  console.log('Browser loopback passed: consent, password, relay pairing, JPEG keyframe and rectangle, encrypted input, release, disconnect, tampering.');
} finally {
  await browser?.close();
  for (const service of [signal, relay]) {
    for (const socket of service.clients) socket.terminate();
    service.close();
  }
  server.close();
}
