// Uses the same temporary Playwright and ws dependencies as the viewer loopback.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { FrameStream, JPEG, Kind, Reader, WEB, Writer, frame, sessionSecrets } from '../viewer/protocol.mjs';
import { readVideo } from '../viewer/video.mjs';

const requireFixture = process.env.QINGZHOU_FIXTURE_TOOLS
  ? createRequire(join(process.env.QINGZHOU_FIXTURE_TOOLS, 'package.json')) : createRequire(import.meta.url);
const { chromium } = requireFixture('playwright-core');
const { WebSocketServer } = requireFixture('ws');
const INCOMING = 7;
const ANSWER = 8;
const SESSION = 0xf234f567f998f123n;

function bridge() {
  const service = new WebSocketServer({ noServer: true });
  const connections = [];
  service.on('connection', socket => {
    const stream = new FrameStream();
    const packets = [];
    socket.on('message', chunk => stream.push(chunk, (kind, payload) => packets.push({ kind, payload })));
    connections.push({
      send: (kind, writer) => socket.send(frame(kind, writer?.finish())),
      packets: kind => packets.filter(packet => packet.kind === kind).map(packet => packet.payload),
    });
  });
  return { service, connections };
}

async function waitFor(read, message) {
  for (let attempt = 0; attempt < 160; attempt++) {
    const result = read();
    if (result) return result;
    await delay(25);
  }
  assert.fail('Timed out waiting for ' + message);
}

test('Chromium host requires local gestures and sends only approved, encrypted JPEG', { timeout: 30_000 }, async () => {
  const signal = bridge();
  const relay = bridge();
  const server = createServer(async (request, response) => {
    const url = request.url;
    const relative = url === '/web' ? '../index.html' : '..' + url;
    if (url !== '/web' && !/^\/(host|viewer)(?:\/vendor)?\/[\w.-]+\.(mjs|css)$/.test(url)) {
      response.writeHead(404).end();
      return;
    }
    const type = url.endsWith('.mjs') ? 'application/javascript' : url.endsWith('.css') ? 'text/css' : 'text/html';
    try {
      response.writeHead(200, {
        'Content-Type': type,
        'Content-Security-Policy': "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; media-src 'self' blob:; frame-ancestors 'none'",
        'Permissions-Policy': 'display-capture=(self), camera=(), microphone=()',
      }).end(await readFile(new URL(relative, import.meta.url)));
    } catch (error) {
      response.destroy(error);
    }
  });
  server.on('upgrade', (request, socket, head) => {
    const service = { '/ws': signal.service, '/relay-ws': relay.service }[request.url];
    if (service) service.handleUpgrade(request, socket, head, peer => service.emit('connection', peer));
    else socket.destroy();
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));

  let browser;
  try {
    browser = await chromium.launch(process.env.QINGZHOU_BROWSER
      ? { executablePath: process.env.QINGZHOU_BROWSER } : { channel: 'msedge' });
    const page = await browser.newPage();
    await page.addInitScript(() => {
      window.testPickerCalls = 0;
      // Substitute only the OS picker. The browser still produces a MediaStream and encodes a JPEG.
      navigator.mediaDevices.getDisplayMedia = async options => {
        if (options.video.cursor !== 'always' || options.audio !== false || !navigator.userActivation.isActive) throw Error('Invalid picker invocation');
        window.testPickerCalls++;
        const canvas = document.createElement('canvas');
        canvas.width = 1024;
        canvas.height = 576;
        const context = canvas.getContext('2d');
        const texture = context.createImageData(canvas.width, canvas.height);
        let seed = 8712;
        for (let i = 0; i < texture.data.length; i += 4) {
          seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
          texture.data.set([seed >>> 24, seed >>> 16 & 255, seed >>> 8 & 255, 255], i);
        }
        const paint = () => context.putImageData(texture, 0, 0);
        const stream = canvas.captureStream(8);
        paint();
        const timer = setInterval(paint, 100);
        window.testTrack = stream.getVideoTracks()[0];
        const stop = window.testTrack.stop.bind(window.testTrack);
        window.testTrack.stop = () => { clearInterval(timer); stop(); };
        return stream;
      };
    });
    await page.goto('http://127.0.0.1:' + server.address().port + '/web');
    const encoded = await page.evaluate(async () => {
      const { DisplayCapture } = await import('/host/capture.mjs');
      const source = document.createElement('canvas');
      let counter = 1;
      Object.assign(source, { readyState: 2, videoWidth: 32, videoHeight: 32,
        getVideoPlaybackQuality: () => ({ totalVideoFrames: counter }) });
      const capture = new DisplayCapture(source);
      const results = [];
      for (const force of [false, false, true]) results.push(Boolean(await capture.jpeg(undefined, force)));
      counter++;
      results.push(Boolean(await capture.jpeg()));
      return results;
    });
    assert.deepEqual(encoded, [true, false, true, true]);
    await page.locator('#quality summary').click();
    await page.getByRole('button', { name: /低负载/ }).click();
    assert.match(await page.locator('#quality summary').textContent(), /1280 px · 2 Mbps · 15 fps/);
    await page.getByRole('button', { name: /均衡/ }).click();
    await page.getByLabel('分辨率上限', {exact: true}).selectOption('custom');
    await page.getByLabel('最长边（像素）').fill('640');
    await page.getByRole('button', {name: '应用画质'}).click();
    await page.locator('#start').click();
    const signaling = await waitFor(() => signal.connections.at(0), 'signaling WebSocket');
    await waitFor(() => signaling.packets(Kind.Hello).at(0), 'host registration');
    signaling.send(Kind.HelloAck, new Writer().bool(true).string('').u64(0n).bool(false));
    await page.locator('#credentials').waitFor();
    const password = await page.locator('#password').textContent();
    signaling.send(INCOMING, new Writer().u64(SESSION).string('123456789').string('Chromium fixture')
      .u32(WEB).bool(false).bool(false).string(password));
    const choose = page.locator('#choose');
    const accept = page.locator('#accept');
    await choose.waitFor();
    await choose.evaluate(button => button.click());
    assert.equal(await page.evaluate(() => window.testPickerCalls), 0);
    assert.equal(signaling.packets(ANSWER).length, 0);

    await choose.click();
    await accept.waitFor();
    await accept.evaluate(button => button.click());
    assert.equal(await page.evaluate(() => window.testPickerCalls), 1);
    assert.equal(signaling.packets(ANSWER).length, 0);
    assert.equal(relay.connections.length, 0);

    await accept.click();
    const approval = new Reader(await waitFor(() => signaling.packets(ANSWER).at(0), 'explicit approval'));
    assert.equal(approval.u64(), SESSION);
    assert.equal(approval.bool(), true);
    assert.equal(approval.string(), '');
    assert.equal(approval.bool(), true);
    approval.end();
    signaling.send(Kind.RelayGrant, new Writer().u64(SESSION).bool(true).string('')
      .string('ignored.example:21117').string('fixture-token').bool(true));
    const data = await waitFor(() => relay.connections.at(0), 'relay WebSocket');
    await waitFor(() => data.packets(Kind.RelayAuth).at(0), 'host relay role');
    data.send(Kind.RelayAuth, new Writer().bool(true).string('').bool(false));
    assert.equal(data.packets(Kind.Video).length, 0);
    const { digest, cipher } = await sessionSecrets(SESSION, password);
    data.send(Kind.Auth, new Writer().u64(SESSION).bytes(digest).string('Fixture').u32(WEB).u8(JPEG));
    const ciphertext = await waitFor(() => data.packets(Kind.Video).at(0), 'encrypted browser JPEG');
    const video = readVideo(new Reader(cipher.decrypt(ciphertext)));
    assert.deepEqual([video.width, video.height, video.full], [640, 360, true]);
    assert.ok(video.data.length > 100);
    data.send(Kind.Control, { finish: () => cipher.encrypt(new Writer().u32(9).u16(800).u32(1000).u8(60).finish()) });
    let seen = 1;
    function nextCustomFrame() {
      const frames = data.packets(Kind.Video);
      while (seen < frames.length) {
        const next = readVideo(new Reader(cipher.decrypt(frames[seen++])));
        if (next.width === 800 && next.height === 450) return next;
      }
    }
    const first = await waitFor(nextCustomFrame, 'custom 800 × 450 JPEG');
    assert.match(await page.locator('#quality summary').textContent(), /800 px · 1 Mbps · 60 fps/);
    const started = performance.now();
    await waitFor(nextCustomFrame, 'next frame within the bitrate budget');
    const interval = performance.now() - started;
    assert(interval >= first.data.length * 8 / 1000 - 80, 'JPEG pacing must honor the 1000 kbps budget');
    console.log('Custom JPEG:', first.width, '×', first.height, first.data.length, 'bytes, next frame after', Math.round(interval), 'ms at 1000 kbps');
    await page.waitForFunction(() => /800 × 450 · 实际 .* fps · 发送 .* Mbps/.test(document.querySelector('#video-stats').textContent));
    cipher.clear();

    await page.locator('#stop').click();
    await waitFor(() => data.packets(Kind.Bye).at(0), 'local stop notification');
    assert.equal(await page.evaluate(() => window.testTrack.readyState), 'ended');
    assert.equal(await page.locator('#preview').evaluate(video => video.srcObject), null);
  } finally {
    await browser?.close();
    for (const { service } of [signal, relay]) {
      for (const socket of service.clients) socket.terminate();
      service.close();
    }
    await new Promise(resolve => server.close(resolve));
  }
});
