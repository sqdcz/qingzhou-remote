// Run against an explicitly supplied public deployment using two isolated browser contexts.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { openPublicBrowser } from './public-web-browser.mjs';
import { resolve } from 'node:path';

const origin = new URL(process.argv[2]);
assert.equal(origin.protocol, 'https:');
assert.equal(origin.href, origin.origin + '/');
const url = origin.origin;
const require = createRequire(resolve(process.env.QINGZHOU_FIXTURE_TOOLS || '.', 'package.json'));
const { chromium } = require('playwright-core');
const browser = await openPublicBrowser(chromium, url);
try {
  const probe = await browser.newPage();
  for (const path of ['/', '/api/overview']) {
    const response = await probe.goto(url + path, { waitUntil: 'commit' });
    assert.equal(response?.status(), 404, path);
    assert.equal(probe.url(), url + path);
  }
  await probe.close();
  const host = await browser.newPage();
  const viewer = await browser.newPage();
  const sockets = new Set();
  for (const page of [host, viewer]) {
    page.on('websocket', ws => sockets.add(ws.url()));
  }
  await host.addInitScript(() => {
    Object.defineProperty(navigator.mediaDevices, 'getDisplayMedia', { value: async () => {
      const canvas = document.createElement('canvas');
      canvas.width = 320;
      canvas.height = 180;
      const ctx = canvas.getContext('2d');
      const paint = () => { ctx.fillStyle = '#1670e0'; ctx.fillRect(0, 0, 320, 180); };
      paint();
      const stream = canvas.captureStream(10);
      const timer = setInterval(paint, 100);
      stream.getVideoTracks()[0].addEventListener('ended', () => clearInterval(timer));
      return stream;
    }});
  });
  await host.goto(url + '/web');
  await host.locator('#start').click();
  await host.locator('#credentials').waitFor();
  const device = (await host.locator('#device').textContent()).trim();
  const password = (await host.locator('#password').textContent()).trim();
  await viewer.goto(url + '/viewer');
  await viewer.locator('#device').fill(device);
  await viewer.locator('#password').fill(password);
  await viewer.locator('#connect').click();
  await host.locator('#choose').waitFor();
  await host.locator('#choose').click();
  await host.locator('#accept').waitFor();
  assert.equal(await viewer.locator('#screen').isVisible(), false);
  const accepted = Date.now();
  await host.locator('#accept').click();
  try {
    await viewer.locator('#screen').waitFor({timeout: 30_000});
  } catch (error) {
    const hostStatus = await host.locator('#status').textContent();
    const viewerStatus = await viewer.locator('#status').textContent();
    throw new Error('Frame unavailable. Host: ' + hostStatus + '. Viewer: ' + viewerStatus, { cause: error });
  }
  await viewer.waitForFunction(() => {
    const c = document.querySelector('#screen');
    const [r,g,b] = c.getContext('2d').getImageData(16, 16, 1, 1).data;
    return r < 45 && g > 85 && g < 140 && b > 180;
  });
  const firstFrameMs = Date.now() - accepted;
  const stopped = Date.now();
  await host.locator('#stop').click();
  assert.equal(await host.locator('#preview').evaluate(v => v.srcObject), null);
  await viewer.locator('#screen').waitFor({state: 'hidden', timeout: 30_000});
  console.log('Accepted to verified frame: ' + firstFrameMs + ' ms. Stop to viewer close: ' + (Date.now() - stopped) + ' ms.');
  for (const route of ['/ws', '/relay-ws']) assert.ok(sockets.has('wss://' + origin.host + route), route);
  console.log('PASS: both HTTPS pages, restricted management routes, WSS signaling and relay, consent, decrypted synthetic frame and disconnect');
} finally {
  await browser.close();
}
