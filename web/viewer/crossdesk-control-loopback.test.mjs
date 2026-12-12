// Run with QINGZHOU_FIXTURE_TOOLS pointing to the isolated playwright-core installation.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import test from 'node:test';

const requireFixture = process.env.QINGZHOU_FIXTURE_TOOLS
  ? createRequire(join(process.env.QINGZHOU_FIXTURE_TOOLS, 'package.json')) : createRequire(import.meta.url);
const { chromium } = requireFixture('playwright-core');
const files = new URL('../providers/crossdesk/', import.meta.url);
const mimeTypes = { html: 'text/html', js: 'application/javascript', css: 'text/css', png: 'image/png' };

test('CrossDesk keeps video viewable after control closes and requires a new accepted join', { timeout: 45_000 }, async () => {
  const server = createServer(async (req, res) => {
    const path = new URL(req.url, 'http://127.0.0.1').pathname;
    const match = /^\/(?:icons\/)?[\w.-]+\.(html|js|css|png)$/.exec(path);
    if (!match) return res.writeHead(404).end();
    try {
      const data = await readFile(new URL(path.slice(1), files));
      res.writeHead(200, { 'Content-Type': mimeTypes[match[1]] }).end(data);
    } catch {
      res.writeHead(404).end();
    }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  let browser;
  try {
    browser = await chromium.launch(process.env.QINGZHOU_BROWSER
      ? { executablePath: process.env.QINGZHOU_BROWSER } : { channel: 'msedge' });
    const page = await browser.newPage();
    page.setDefaultTimeout(6_000);
    const pageErrors = [];
    page.on('pageerror', error => pageErrors.push(error));
    const signalUrl = 'wss://crossdesk.fixture.invalid/';
    const requests = [];
    let signaling;
    await page.routeWebSocket(signalUrl, socket => {
      signaling = socket;
      socket.onMessage(raw => {
        const message = JSON.parse(raw);
        requests.push(message);
        if (message.type === 'login') {
          socket.send(JSON.stringify({ type: 'login', user_id: '111111', join_delivery_version: 1 }));
        } else if (message.type === 'ping') {
          socket.send(JSON.stringify({ type: 'pong', nonce: message.nonce }));
        }
      });
    });
    await page.addInitScript(() => {
      const peers = [];
      window.RTCPeerConnection = class extends EventTarget {
        iceConnectionState = 'new';
        connectionState = 'new';
        signalingState = 'stable';
        constructor() {
          super();
          peers.push(this);
        }
        async setRemoteDescription(offer) { this.remoteDescription = offer; }
        async createAnswer() { return { type: 'answer', sdp: 'v=0' }; }
        async setLocalDescription(answer) { this.localDescription = answer; }
        async getStats() { return new Map(); }
        getSenders() { return []; }
        close() {
          this.iceConnectionState = this.connectionState = 'closed';
          clearInterval(this.renderTimer);
        }
      };
      window.fixture = {
        peers,
        showVideo(closeBeforeFrame = false) {
          const peer = peers.at(-1);
          const surface = document.createElement('canvas');
          surface.width = 160;
          surface.height = 90;
          const context = surface.getContext('2d');
          const stream = surface.captureStream(20);
          const [track] = stream.getVideoTracks();
          const channel = new EventTarget();
          channel.label = 'data-stream';
          channel.readyState = 'open';
          channel.sent = [];
          channel.send = payload => {
            if (channel.readyState !== 'open') throw Error('Fixture control channel is closed');
            channel.sent.push(JSON.parse(payload));
          };
          channel.close = () => {
            channel.readyState = 'closed';
            channel.dispatchEvent(new Event('close'));
          };
          peer.channel = channel;
          peer.ondatachannel({ channel });
          if (closeBeforeFrame) channel.close();
          let frame = 0;
          peer.renderTimer = setInterval(() => {
            context.fillStyle = frame++ % 2 ? 'red' : 'blue';
            context.fillRect(0, 0, surface.width, surface.height);
          }, 50);
          peer.ontrack({ track, streams: [stream], receiver: {} });
          peer.iceConnectionState = peer.connectionState = 'connected';
          peer.dispatchEvent(new Event('iceconnectionstatechange'));
        },
      };
    });
    await page.goto('http://127.0.0.1:' + server.address().port + '/index.html', { timeout: 25_000 });
    await page.locator('#signaling-url').fill(signalUrl);
    await page.locator('#select-node').click();
    await page.locator('#transmission-id').fill('222222');
    await page.locator('#transmission-pwd').fill('123456');
    const connect = page.getByRole('button', { name: '连接设备', exact: true });
    const reconnect = page.getByRole('button', { name: '重新连接设备' });
    const banner = page.locator('#control-unavailable');
    const canSendKey = () => page.evaluate(() => window.CrossDeskControl.send({
      type: 1, keyboard: { key_value: 65, flag: 0 },
    }));
    const joins = () => requests.filter(message => message.type === 'join_transmission');
    async function waitForPacket(predicate) {
      const deadline = Date.now() + 5_000;
      while (!predicate() && Date.now() < deadline) {
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      assert.ok(predicate(), JSON.stringify(requests.map(message => message.type)));
    }
    async function accept(joinNumber, closeBeforeFrame = false) {
      signaling.send(JSON.stringify({ type: 'offer', sdp: 'v=0', transmission_id: '222222' }));
      await waitForPacket(() => requests.filter(message => message.type === 'answer').length === joinNumber);
      await page.evaluate(close => window.fixture.showVideo(close), closeBeforeFrame);
      await waitForPacket(() => requests.some(message => message.type === 'join_first_frame' &&
        message.request_id === joins().at(-1).request_id));
    }

    await connect.click();
    await waitForPacket(() => joins().length === 1);
    await accept(1);
    assert.equal(await canSendKey(), true);
    assert.equal(await banner.isVisible(), false);
    await page.evaluate(() => window.fixture.peers[0].channel.close());
    await banner.waitFor();
    assert.match(await banner.textContent(), /控制通道已断开，当前仅观看画面/);
    const previousTime = await page.locator('#video').evaluate(video => video.currentTime);
    await page.waitForFunction(time => document.querySelector('#video').currentTime > time, previousTime);
    assert.equal(await canSendKey(), false);
    assert.equal(joins().length, 1);

    await reconnect.click();
    await waitForPacket(() => joins().length === 2);
    assert.notEqual(joins()[1].request_id, joins()[0].request_id);
    assert.equal(joins()[1].transmission_id, '222222@123456');
    assert.ok(requests.findIndex(message => message.type === 'user_leave_transmission') < requests.indexOf(joins()[1]));
    assert.ok(requests.some(message => message.type === 'user_leave_transmission'));
    signaling.send(JSON.stringify({ type: 'user_join_transmission', status: 'failed',
      transmission_id: '222222', request_id: joins()[1].request_id, reason: 'Incorrect password' }));
    await page.getByText('密码错误', { exact: true }).waitFor();
    assert.equal(await canSendKey(), false);
    assert.equal(await banner.isVisible(), false);

    await connect.click();
    await waitForPacket(() => joins().length === 3);
    await accept(2, true);
    await banner.waitFor();
    await reconnect.click();
    await waitForPacket(() => joins().length === 4);
    await accept(3);
    await page.evaluate(() => window.fixture.peers[0].channel.dispatchEvent(new Event('close')));
    assert.equal(await banner.isVisible(), false);
    assert.equal(await canSendKey(), true);
    assert.deepEqual(pageErrors, []);
  } finally {
    await browser?.close();
    await new Promise(resolve => server.close(resolve));
  }
});
