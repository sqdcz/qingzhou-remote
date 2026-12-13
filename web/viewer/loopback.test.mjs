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
const settings = [];
let endPeer;
let tamper;
let feedback;
let sendClean;
let subscriptions = 0;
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
      if (approvals === 2) socket.send(frame(Kind.Control, hostEncrypt(key, 4n, new Writer().u32(10).finish())));
      let wireSequence = 10n;
      sendClean = () => socket.send(frame(Kind.Video, hostEncrypt(key, wireSequence++,
        jpegRect(3, 0, 0, 32, 24, images.full, true))));
      feedback = (seq, x, y, visible, buttons, shape) => {
        const msg = new Writer().u32(12).u64(seq).u32(x).u32(y).u32(64).u32(48)
          .bool(visible).u8(buttons).bool(shape);
        if (shape) msg.u16(4).u16(4).u16(1).u16(2).u64(64).bytes(Uint8Array.from(
          Array.from({length: 4}, (_, row) => [224,32,160,255, 0,0,0,0, 255,255,255,0, 0,0,0,row === 3 ? 128 : 255]).flat()));
        socket.send(frame(Kind.Control, hostEncrypt(key, wireSequence++, msg.finish())));
      };
      tamper = () => {
        const corrupted = hostEncrypt(key, 5n, jpegRect(3, 8, 9, 8, 8, images.patch, false));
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
      const control = new Reader(hostDecrypt(key, Buffer.from(payload)));
      const command = control.u32();
      if (command === 8) settings.push([command, control.u8(), control.u8()]);
      else if (command === 9) settings.push([command, control.u16(), control.u32(), control.u8()]);
      else if (command === 11) subscriptions++;
      else assert.equal(command, 0);
      control.end();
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
  page.setDefaultTimeout(15_000);
  page.setDefaultNavigationTimeout(30_000);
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

  const deployment = page.getByRole('link', {name: '选择 Osmium 服务部署'});
  assert.equal(await deployment.isVisible(), true);
  assert.equal(await deployment.getAttribute('href'), '/providers/nodes/index.html#osmium');
  const externalLinks = [
    ['下载安装 Osmium ↗', 'https://www.osmiumremote.org/'],
    ['在服务商账号页查看设备 ↗', 'https://web.osmiumremote.org/'],
    ['使用 RustDesk 设备 ID ↗', 'https://rustdesk.com/web/'],
  ];
  for (const [name, href] of externalLinks) {
    const link = page.getByRole('link', {name});
    assert.equal(await link.isVisible(), true);
    assert.equal(await link.getAttribute('href'), href);
    assert.equal(await link.getAttribute('rel'), 'noopener noreferrer');
  }
  assert.equal(await page.getByRole('link', {name: '连接 CrossDesk 设备'}).getAttribute('href'), '/providers/nodes/index.html#crossdesk');

  const home = await browser.newPage();
  const bearer = 'fixture-devices-read';
  const testAccount = '验收账号';
  const accountDevice = '工作室主机';
  let directoryConfigured = false;
  let logoutConfirmed = false;
  await home.route('**/account/**', async route => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === '/account/device/start') {
      assert.equal(req.headers().authorization, undefined);
      return route.fulfill({json: {device_code: 'fixture-device-code', user_code: 'ABCD-1234', verification_uri: '/account/activate', expires_in: 60, interval: 5}});
    }
    if (path === '/account/device/token') {
      assert.deepEqual(req.postDataJSON(), {device_code: 'fixture-device-code'});
      return route.fulfill({json: {access_token: bearer, account: testAccount, scope: 'devices:read', expires_in: 60}});
    }
    assert.equal(req.headers().authorization, 'Bearer ' + bearer);
    if (path === '/account/devices') {
      return route.fulfill({json: {account: testAccount, devices: [
        {id: target, name: accountDevice, platform: 'Windows', online: true},
        {id: '987654321', name: 'very-long-fixture-device-name-'.repeat(5), platform: 'Linux', online: false},
      ]}});
    }
    if (path === '/account/tailscale/devices') {
      const authorizedDevices = [{id: 'fixture-node', name: '授权只读节点', addresses: ['100.64.0.9'], os: 'Linux'}];
      return route.fulfill({json: {configured: directoryConfigured, devices: directoryConfigured ? authorizedDevices : []}});
    }
    assert.equal(path, '/account/logout');
    logoutConfirmed = true;
    return route.fulfill({json: {}});
  });
  const screenshotDir = process.env.QINGZHOU_HOME_SCREENSHOTS;
  async function checkHomeLayout(state) {
    for (const width of [320, 360, 1440]) {
      await home.setViewportSize({width, height: width < 400 ? 800 : 1000});
      const geometry = await home.evaluate(() => [document.documentElement.scrollWidth, document.body.scrollWidth]);
      assert.deepEqual(geometry, [width, width], state + ' at ' + width + ' CSS pixels');
      const accountHeading = await home.getByRole('heading', {name: '账号设备', exact: true}).boundingBox();
      assert(accountHeading && accountHeading.y >= 0 && accountHeading.y < 300);
      if (screenshotDir) await home.screenshot({path: join(screenshotDir, 'edge-' + width + '-' + state + '.png'), fullPage: true});
      console.log('Home width check:', state, width, geometry);
    }
  }
  await home.goto(page.url());
  await home.getByRole('button', {name: '登录轻舟账号'}).waitFor();
  await checkHomeLayout('signed-out');
  await home.getByRole('button', {name: '登录轻舟账号'}).click();
  await home.getByText('ABCD-1234').waitFor();
  assert.equal(await home.getByRole('link', {name: '打开授权页 ↗'}).getAttribute('href'), '/account/activate');
  await home.getByRole('button', {name: new RegExp(accountDevice)}).waitFor();
  await home.getByText('当前账号没有管理员配置的 Tailscale 目录。').waitFor();
  directoryConfigured = true;
  await home.getByRole('button', {name: '刷新列表'}).click();
  await home.getByText('授权只读节点', {exact: false}).waitFor();
  assert.equal(await home.locator('#tailscale-devices button').count(), 0);
  await checkHomeLayout('authorized-fixture');
  await home.locator('#password').fill('stale password');
  await home.getByRole('button', {name: new RegExp(accountDevice)}).click();
  assert.equal(await home.locator('#device').inputValue(), target);
  assert.equal(await home.locator('#password').inputValue(), '');
  assert.equal(await home.locator('#password').evaluate(input => input === document.activeElement), true);
  await home.getByRole('button', {name: '退出账号'}).click();
  await waitUntil(() => logoutConfirmed, 'account logout');
  assert.equal(await home.locator('#device').inputValue(), '');
  assert.equal(await home.locator('.device-list li').count(), 0);
  await home.close();

  const mosaic = await page.evaluate(async () => {
    const { Writer, Reader } = await import('/viewer/protocol.mjs');
    const { JpegScreen } = await import('/viewer/video.mjs');
    const tile = document.createElement('canvas');
    tile.width = 3840;
    tile.height = 540;
    const tileContext = tile.getContext('2d');
    const samples = [];
    for (const color of ['#f00', '#0f0']) {
      tileContext.fillStyle = color;
      tileContext.fillRect(0, 0, tile.width, tile.height);
      const blob = await new Promise(resolve => tile.toBlob(resolve, 'image/jpeg'));
      samples.push(new Uint8Array(await blob.arrayBuffer()));
    }
    const target = document.createElement('canvas');
    const completed = [];
    let refreshes = 0;
    let ready;
    const drawn = new Promise(resolve => { ready = resolve; });
    const screen = new JpegScreen(target, (w, h) => { completed.push([w, h]); ready(); }, () => refreshes++);
    function send(seq, x, y, key) {
      const bytes = samples[x ? 1 : 0];
      const payload = new Writer().u32(seq).u32(x).u32(y).u32(3840).u32(540).u32(7680).u32(4320)
        .u64(bytes.length).bytes(bytes).bool(key).finish();
      screen.receive(new Reader(payload));
    }
    send(1, 0, 0, true);
    send(3, 0, 540, false); // Lose a tile in transit before the first complete image.
    let seq = 4;
    for (let y = 0; y < 4320; y += 540) {
      for (let x = 0; x < 7680; x += 3840) send(seq++, x, y, x === 0 && y === 0);
    }
    await Promise.race([drawn, new Promise((_, reject) => setTimeout(() => reject(Error('8K decode timeout')), 10000))]);
    const context = target.getContext('2d');
    const left = context.getImageData(0, 4319, 1, 1).data;
    const right = context.getImageData(7679, 4319, 1, 1).data;
    screen.close();
    return { completed, refreshes, pixels: left[0] > 245 && right[1] > 245 };
  });
  assert.deepEqual(mosaic, { completed: [[7680, 4320]], refreshes: 1, pixels: true });

  const background = await page.evaluate(async () => {
    const { Reader, Writer } = await import('/viewer/protocol.mjs');
    const { JpegScreen } = await import('/viewer/video.mjs');
    const doc = document.implementation.createHTMLDocument();
    Object.defineProperty(doc, 'hidden', { value: false, writable: true });
    const canvas = doc.createElement('canvas');
    canvas.width = canvas.height = 8;
    const blob = await new Promise(resolve => canvas.toBlob(resolve, 'image/jpeg'));
    const bytes = new Uint8Array(await blob.arrayBuffer());
    let notify;
    let frames = 0;
    const screen = new JpegScreen(canvas, () => { frames++; notify(); }, () => {});
    function send(seq) {
      const payload = new Writer().u32(seq).u32(0).u32(0).u32(8).u32(8).u32(8).u32(8)
        .u64(bytes.length).bytes(bytes).bool(true).finish();
      screen.receive(new Reader(payload));
    }
    await new Promise(resolve => { notify = resolve; send(1); });
    doc.hidden = true;
    for (let seq = 2; seq <= 31; seq++) send(seq);
    await new Promise(resolve => setTimeout(resolve, 100));
    const hidden = frames;
    doc.hidden = false;
    await new Promise(resolve => { notify = resolve; doc.dispatchEvent(new Event('visibilitychange')); });
    const result = [hidden, frames, screen.drawn];
    screen.close();
    return result;
  });
  assert.deepEqual(background, [1, 2, 31]);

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
  await page.locator('#quality summary').click();
  await page.getByLabel('分辨率上限', {exact: true}).selectOption('3840');
  assert.equal(await page.getByLabel('最长边（像素）').inputValue(), '3840');
  await page.getByLabel('分辨率上限', {exact: true}).selectOption('7680');
  assert.equal(await page.getByLabel('最长边（像素）').inputValue(), '7680');
  assert.equal(await page.getByLabel('目标码率', {exact: true}).inputValue(), '6');
  await page.getByLabel('目标码率', {exact: true}).selectOption('custom');
  await page.getByRole('slider').press('Home');
  assert.equal(await page.getByLabel('自定义码率（Mbps）').inputValue(), '0.5');
  await page.getByLabel('自定义码率（Mbps）').fill('18');
  assert.equal(await page.getByRole('slider').inputValue(), '18');
  await page.getByLabel('目标帧率（fps）').fill('45');
  await page.getByRole('button', {name: '应用画质'}).click();
  await waitUntil(() => settings.length === 2, 'custom quality controls');
  assert.deepEqual(settings, [[8, 2, 45], [9, 7680, 18000, 45]]);
  assert.match(await page.locator('#quality summary').textContent(), /7680 px · 18 Mbps · 45 fps/);
  await page.getByRole('button', { name: /低负载/ }).click();
  await waitUntil(() => settings.length === 4, 'low load preset');
  assert.deepEqual(settings.slice(2), [[8, 0, 15], [9, 1280, 2000, 15]]);
  await page.locator('#quality summary').click();
  await page.waitForFunction(() => /fps · 接收 .* Mbps/.test(document.querySelector('#video-stats').textContent));
  await waitUntil(() => subscriptions === 1, 'encrypted cursor subscription');
  const pointer = page.locator('#remote-pointer');
  await page.evaluate(() => {
    const decode = window.createImageBitmap;
    window.createImageBitmap = async (...args) => {
      window.createImageBitmap = decode;
      await new Promise(resolve => { window.releaseCleanFrame = resolve; });
      return decode(...args);
    };
  });
  sendClean();
  feedback(1, 16, 24, true, 5, true);
  await page.waitForFunction(() => window.releaseCleanFrame && document.querySelector('#remote-pointer').width === 4);
  assert.equal(await pointer.isVisible(), false);
  await page.evaluate(() => window.releaseCleanFrame());
  await pointer.waitFor();
  assert.deepEqual(await pointer.evaluate(el => [el.style.left, el.style.top, el.style.width, el.width, el.height, el.getContext('2d').getImageData(0, 0, 1, 1).data[3]]), ['23.4375%', '45.8333%', '6.25%', 4, 4, 255]);
  await page.getByText('左+右', {exact: true}).waitFor();
  feedback(2, 32, 12, true, 2, false);
  feedback(1, 0, 0, false, 0, false);
  await page.getByText('中', {exact: true}).waitFor();
  assert.equal(await pointer.evaluate(el => el.style.left), '48.4375%');
  feedback(3, 32, 12, true, 0, false);
  await page.locator('#remote-buttons').waitFor({state: 'hidden'});
  assert.equal(await pointer.isVisible(), true);
  feedback(4, 0, 0, false, 0, false);
  await pointer.waitFor({state: 'hidden'});
  const canvas = await page.locator('#screen').boundingBox();
  const mouseX = Math.ceil(canvas.x + canvas.width / 2);
  const mouseY = Math.ceil(canvas.y + canvas.height / 2);
  const inputX = Math.floor((mouseX - canvas.x) / canvas.width * 32);
  const inputY = Math.floor((mouseY - canvas.y) / canvas.height * 24);
  await page.mouse.click(mouseX, mouseY);
  await page.mouse.move(mouseX, mouseY);
  await page.mouse.wheel(0, 120);
  assert.equal(await page.locator('#screen').evaluate(el => getComputedStyle(el).cursor), 'none');
  assert.equal(await page.locator('#touch-pointer').isVisible(), false);
  await page.mouse.down();
  await page.mouse.move(canvas.x + canvas.width + 40, canvas.y + canvas.height + 20, {steps: 4});
  await page.mouse.up();
  await waitUntil(() => input.some(event => event.join(',') === '0,31,23,2,0'), 'captured release outside canvas');
  assert(input.some(event => event.join(',') === '0,31,23,0,'));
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

  // Refocusing the canvas with a key still held must not re-arm that key.
  const afterEscape = input.length;
  await page.locator('#screen').focus();
  await page.keyboard.down('b');
  await page.locator('#disconnect').focus();
  await page.locator('#screen').focus();
  await page.keyboard.down('b'); // Trusted auto-repeat because the key was never lifted.
  await page.keyboard.up('b');
  await page.keyboard.press('b');
  await page.keyboard.press('c'); // A reliable marker after the focus transitions.
  await waitUntil(() => input.slice(afterEscape).some(event => event.join(',') === '1,67,false'), 'key input after refocusing');
  assert.deepEqual(input.slice(afterEscape).filter(event => event[0] === 1 && event[1] === 66),
    [[1, 66, true], [1, 66, false], [1, 66, true], [1, 66, false]]);
  await page.locator('#disconnect').focus();

  feedback(5, 2, 3, true, 0, false);
  await pointer.waitFor();
  // Enlarge the desktop to one CSS pixel per source pixel, at an integral raster origin.
  await page.evaluate(() => {
    Object.assign(document.querySelector('#screen-layer').style,{position:'fixed',top:'100px',left:'100px',width:'64px',height:'48px',zIndex:100});
    Object.assign(document.querySelector('#screen').style,{width:'64px',height:'48px',maxWidth:'none',maxHeight:'none'});
  });
  await page.mouse.move(141, 132);
  const local = page.locator('#touch-pointer');
  await local.waitFor();
  assert.deepEqual(await local.evaluate(el => [el.style.left, el.style.top]), ['62.5%', '64.5833%']);
  // Read the compositor output, including the actual decoded JPEG underneath the two icons.
  const screenshot = (await page.screenshot({clip:{x:100,y:100,width:64,height:48}})).toString('base64');
  const pixels = await page.evaluate(async b64 => {
    const bmp = await createImageBitmap(new Blob([Uint8Array.from(atob(b64), c => c.charCodeAt(0))], {type:'image/png'}));
    const c = document.createElement('canvas'); c.width=64; c.height=48;
    const ctx=c.getContext('2d'); ctx.drawImage(bmp,0,0);
    const result=[];
    for (const [x,y] of [[1,1],[40,31]]) {
      const bg = Array.from(ctx.getImageData(x+1,y,1,1).data);
      for(let j=0;j<4;j++) {
        const black = j === 3 ? bg.slice(0,3).map(v => Math.round(v*127/255)) : [0,0,0];
        const expected = [224,32,160,255,...bg,255-bg[0],255-bg[1],255-bg[2],255,...black,255];
        result.push([Array.from(ctx.getImageData(x,y+j,4,1).data),expected]);
      }
    }
    return result;
  }, screenshot);
  for (const [actual, expected] of pixels) assert.deepEqual(actual,expected);
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setTouchEmulationEnabled', {enabled: true});
  await cdp.send('Input.dispatchTouchEvent', {type: 'touchStart', touchPoints: [{x: 141, y: 132}]});
  await page.locator('#touch-pointer').waitFor();
  await cdp.send('Input.dispatchTouchEvent', {type: 'touchEnd', touchPoints: []});
  await page.locator('#touch-pointer').waitFor({state: 'hidden'});
  await cdp.detach();
  await page.locator('#disconnect').click();
  await waitUntil(() => endPeer, 'remote disconnect');
  assert.equal(await page.locator('#screen').isVisible(), false);

  const approveAgain = await connect();
  approveAgain(true);
  await page.locator('#screen').waitFor();
  await page.locator('#screen').focus();
  assert.notEqual(await page.locator('#screen').evaluate(el => getComputedStyle(el).cursor), 'none');
  assert.equal(await page.locator('#remote-pointer').isVisible(), false);
  const afterReconnect = input.length;
  await page.keyboard.press('d');
  await waitUntil(() => input.slice(afterReconnect).some(event => event.join(',') === '1,68,false'), 'key input after reconnect');
  assert.deepEqual(input.slice(afterReconnect), [[1, 68, true], [1, 68, false]]);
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
