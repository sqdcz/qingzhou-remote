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
  const checkQuality = process.argv.includes('--quality');
  await host.addInitScript(checkQuality => {
    Object.defineProperty(navigator.mediaDevices, 'getDisplayMedia', { value: async () => {
      const canvas = document.createElement('canvas');
      canvas.width = checkQuality ? 960 : 320;
      canvas.height = checkQuality ? 540 : 180;
      const ctx = canvas.getContext('2d');
      const paint = () => { ctx.fillStyle = '#1670e0'; ctx.fillRect(0, 0, canvas.width, canvas.height); };
      paint();
      const stream = canvas.captureStream(10);
      const timer = setInterval(paint, 100);
      stream.getVideoTracks()[0].addEventListener('ended', () => clearInterval(timer));
      return stream;
    }});
  }, checkQuality);
  await host.goto(url + '/web');
  if (checkQuality) {
    await host.locator('#quality summary').click();
    const form = host.locator('#quality form');
    await form.locator('[name=rate]').selectOption('custom');
    await form.locator('[name=mbps]').fill('0.5');
    await form.locator('[name=fps]').fill('10');
    await form.locator('button[type=submit]').click();
    await host.locator('#quality summary').click();
  }
  await host.locator('#start').click();
  try {
    await host.locator('#credentials').waitFor();
  } catch (error) {
    throw new Error('Registration unavailable. Host: ' + await host.locator('#status').textContent(), {cause: error});
  }
  const device = (await host.locator('#device').textContent()).trim();
  const password = (await host.locator('#password').textContent()).trim();
  await viewer.goto(url + '/viewer');
  await viewer.locator('#device').fill(device);
  await viewer.locator('#password').fill('wrong-fixture-password');
  await viewer.locator('#connect').click();
  await viewer.getByText('连接资料或临时密码不正确。').waitFor();
  assert.equal(await host.locator('#choose').isVisible(), false);
  console.log('Wrong password rejected. Retrying on same page.');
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
  if (checkQuality) {
    for (const [page, edge, height] of [[viewer, 640, 360], [host, 800, 450]]) {
      await page.locator('#quality summary').click();
      const form = page.locator('#quality form');
      const previousRate = await form.locator('[name=rate]').inputValue();
      for (const preset of ['3840', '7680']) {
        await form.locator('[name=resolution]').selectOption(preset);
        assert.equal(await form.locator('[name=maxEdge]').inputValue(), preset);
      }
      assert.equal(await form.locator('[name=rate]').inputValue(), previousRate);
      await form.locator('[name=resolution]').selectOption('custom');
      await form.locator('[name=maxEdge]').fill(String(edge));
      assert.equal(await form.locator('[name=resolution]').inputValue(), 'custom');
      await form.locator('[name=rate]').selectOption('custom');
      await form.locator('[name=mbps]').fill('1.5');
      assert.equal(await form.locator('[name=maxEdge]').inputValue(), String(edge));
      assert.equal(await form.locator('[name=slider]').inputValue(), '1.5');
      await form.locator('[name=fps]').fill('12');
      await form.locator('button[type=submit]').click();
      await viewer.waitForFunction(([width, height]) => {
        const c = document.querySelector('#screen');
        return c.width === width && c.height === height;
      }, [edge, height], {timeout: 30_000});
      await page.locator('#quality summary').click();
    }
    await viewer.locator('#refresh').click();
    for (const [page, direction] of [[viewer, '接收'], [host, '发送']]) {
      await page.waitForFunction(direction => {
        const text = document.querySelector('#video-stats').textContent;
        return text.includes(direction) && /[1-9]\d*(?:\.\d+)? fps/.test(text);
      }, direction);
    }
    console.log('Verified viewer and host quality changes at 640x360 and 800x450, refresh action and both frame-rate counters.');
  }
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
