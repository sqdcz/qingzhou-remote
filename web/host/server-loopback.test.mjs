// Exercise production pages with an actual lightweight server on loopback.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { test } from 'node:test';

const { chromium } = createRequire(join(process.env.QINGZHOU_FIXTURE_TOOLS, 'package.json'))('playwright-core');

test('real server: local consent, browser-to-browser encrypted image and stop', { timeout: 40_000 }, async () => {
  const directory = await mkdtemp(join(tmpdir(), 'qz-web-'));
  const url = 'http://127.0.0.1:39143';
  const server = spawn(resolve(process.env.QINGZHOU_SERVER_EXE), ['all'], {
    env: { ...process.env, QZOJ_LISTEN: '127.0.0.1', QZOJ_PUBLIC: '127.0.0.1',
      QZOJ_API_PORT: '39143', QZOJ_SIGNAL_PORT: '39141', QZOJ_RELAY_PORT: '39142',
      QZOJ_DB: join(directory, 'fixture.sqlite'), QZOJ_ADMIN_TOKEN: 'fixture-only',
      QZOJ_SECRET: 'local-test-fixture', QZOJ_UNLIMITED: '1' },
    stdio: ['ignore', 'ignore', 'inherit'], windowsHide: true,
  });
  let browser;
  try {
    for (let i = 0; ; i++) {
      if (server.exitCode !== null || i >= 75) throw Error('Server unavailable');
      const response = await fetch(url + '/viewer').catch(() => null);
      if (response?.ok) { await response.body?.cancel(); break; }
      await delay(80);
    }
    browser = await chromium.launch(process.env.QINGZHOU_BROWSER
      ? { executablePath: process.env.QINGZHOU_BROWSER } : { channel: 'msedge' });
    const host = await browser.newPage();
    const viewer = await browser.newPage();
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
    await viewer.locator('#password').fill('wrong-fixture-password');
    await viewer.locator('#connect').click();
    await viewer.getByText('连接资料或临时密码不正确。').waitFor();
    assert.equal(await host.locator('#choose').isVisible(), false);
    await viewer.locator('#password').fill(password);
    await viewer.locator('#connect').click();
    await host.locator('#choose').waitFor();
    await host.locator('#choose').click();
    await host.locator('#accept').waitFor();
    assert.equal(await viewer.locator('#screen').isVisible(), false);
    await host.locator('#accept').click();
    await viewer.locator('#screen').waitFor({timeout: 12_000});
    await viewer.waitForFunction(() => {
      const c = document.querySelector('#screen');
      const [r,g,b] = c.getContext('2d').getImageData(16, 16, 1, 1).data;
      return r < 45 && g > 85 && g < 140 && b > 180;
    });
    await host.locator('#stop').click();
    await viewer.locator('#screen').waitFor({state: 'hidden', timeout: 6000});
    assert.equal(await host.locator('#preview').evaluate(v => v.srcObject), null);
  } finally {
    await browser?.close();
    if (server.exitCode === null) { const closed = once(server, 'exit'); server.kill(); await closed; }
    await rm(directory, {recursive: true, force: true});
  }
});
