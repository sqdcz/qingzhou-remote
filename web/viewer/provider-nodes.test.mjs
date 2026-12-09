// QINGZHOU_FIXTURE_TOOLS points to the existing browser fixture dependencies.
import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { test } from 'node:test';

const require = process.env.QINGZHOU_FIXTURE_TOOLS ? createRequire(join(process.env.QINGZHOU_FIXTURE_TOOLS, 'package.json')) : createRequire(import.meta.url);
const { chromium } = require('playwright-core');

test('provider nodes follow the drag, retain order on reload and navigate to the chosen deployment', async () => {
  const types = {'index.html':'text/html', 'nodes.css':'text/css', 'nodes.mjs':'text/javascript'};
  const server = createServer(async (req, res) => {
    if (req.url === '/providers/crossdesk/index.html') { res.writeHead(200, {'content-type':'text/html'}).end('CrossDesk fixture'); return; }
    const file = req.url.replace('/providers/nodes/', '');
    if (!Object.hasOwn(types, file)) { res.writeHead(404).end(); return; }
    const bytes = await readFile(new URL('../providers/nodes/' + file, import.meta.url));
    res.writeHead(200, {'content-type':types[file] + '; charset=utf-8'}).end(bytes);
  });
  server.listen(0, '127.0.0.1'); await once(server, 'listening');
  let browser;
  try {
    browser = await chromium.launch(process.env.QINGZHOU_BROWSER ? {executablePath:process.env.QINGZHOU_BROWSER} : {channel:'msedge'});
    const page = await browser.newPage({viewport:{width:560,height:720}});
    const url = 'http://127.0.0.1:' + server.address().port + '/providers/nodes/index.html';
    await page.goto(url + '#crossdesk');
    await page.locator('#address').fill('wss://fixture.example:9099');
    await page.locator('#add button').click();
    const labels = page.locator('#rows .endpoint');
    assert.equal(await labels.count(), 2);
    const second = await page.locator('.grip').nth(1).boundingBox();
    const first = await page.locator('.grip').nth(0).boundingBox();
    const x = second.x + second.width / 2, y = second.y + second.height / 2;
    await page.mouse.move(x, y); await page.mouse.down();
    await page.mouse.move(x, y - 10, {steps:3});
    assert.equal(await page.locator('.active').count(),1);
    const moving = await page.locator('.active .grip').boundingBox();
    assert.ok(Math.abs(moving.y - second.y + 10) < 2, 'gripped row did not move before crossing a neighbor');
    await page.mouse.move(x,first.y,{steps:10}); await page.mouse.up();
    assert.match(await labels.first().innerText(), /fixture/);
    await page.locator('#parallel').check(); await page.reload();
    assert.match(await labels.first().innerText(), /fixture/);
    assert.equal(await page.locator('#parallel').isChecked(),true);
    await page.locator('#connect').click();
    const chosen = new URL(page.url());
    assert.equal(chosen.pathname, '/providers/crossdesk/index.html');
    const params = new URLSearchParams(chosen.hash.slice(1));
    assert.equal(params.getAll('server').length,2); assert.match(params.get('server'), /fixture/);
    assert.equal(params.get('mode'),'parallel');
    await page.goto(url + '#osmium');
    assert.match(await page.locator('#help').innerText(), /浏览器登录后，设备列表仅在服务商页面显示/);
    await page.locator('#address').fill('https://user:secret@fixture.invalid/'); await page.locator('#add button').click();
    assert.equal(await labels.count(),1);
    await page.locator('#address').fill('https://osmium.fixture.invalid/'); await page.locator('#add button').click();
    await page.route('https://osmium.fixture.invalid/**', route => route.fulfill({body:'Osmium deployment fixture'}));
    await page.locator('#connect').click(); assert.equal(page.url(),'https://osmium.fixture.invalid/');
  } finally { await browser?.close(); server.close(); }
});
