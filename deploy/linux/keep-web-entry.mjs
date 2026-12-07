// Supervise the temporary public connector and publish a five-minute lease over restricted SSH.
import { spawn, execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { openPublicBrowser } from './public-web-browser.mjs';
import { readFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';

const exec = promisify(execFile);
const env = process.env;
const required = ['QINGZHOU_FIXTURE_TOOLS'];
if (process.argv[2] !== '--check') required.push('QINGZHOU_CLOUDFLARED', 'QINGZHOU_BRIDGE_HOST',
  'QINGZHOU_BRIDGE_IDENTITY', 'QINGZHOU_BRIDGE_KNOWN_HOSTS');
for (const name of required) {
  if (!env[name]) throw Error('Missing ' + name);
}
const require = createRequire(resolve(env.QINGZHOU_FIXTURE_TOOLS, 'package.json'));
const { chromium } = require('playwright-core');
const port = Number(env.QINGZHOU_BRIDGE_LOCAL_PORT || 39280);
if (!Number.isInteger(port) || port < 1 || port > 65535) throw Error('Invalid local port');
const sshArgs = ['-p', env.QINGZHOU_BRIDGE_PORT || '22', '-o', 'BatchMode=yes', '-o', 'IdentitiesOnly=yes',
  '-o', 'StrictHostKeyChecking=yes', '-o', 'UserKnownHostsFile=' + env.QINGZHOU_BRIDGE_KNOWN_HOSTS,
  '-o', 'ServerAliveInterval=15', '-o', 'ServerAliveCountMax=3', '-o', 'ConnectTimeout=12',
  '-i', env.QINGZHOU_BRIDGE_IDENTITY];
const account = 'qingzhou-web-bridge@' + env.QINGZHOU_BRIDGE_HOST;
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const expected = new Map();
for (const [route, file] of [['/viewer', 'viewer.html'], ['/web', 'index.html']]) {
  const asset = env.QINGZHOU_RELEASE_WEB_DIR ? join(env.QINGZHOU_RELEASE_WEB_DIR, file) : new URL('../../web/' + file, import.meta.url);
  expected.set(route, digest(await readFile(asset)));
}
async function check(origin) {
  const browser = await openPublicBrowser(chromium, origin);
  // A stalled response body or renderer can outlive Playwright's navigation timeout.
  const deadline = setTimeout(() => { void browser.close().catch(() => {}); }, 45_000);
  try {
    const page = await browser.newPage();
    for (const [route, sha] of expected) {
      const response = await page.goto(origin + route, { waitUntil: 'commit', timeout: 25_000 });
      if (response?.status() !== 200 || page.url() !== origin + route || digest(await response.body()) !== sha) throw Error('Page mismatch');
    }
    await page.evaluate(async () => {
      for (const path of ['/ws', '/relay-ws']) await new Promise((ok, fail) => {
        const socket = new WebSocket('wss://' + location.host + path);
        const timer = setTimeout(() => { socket.close(); fail(Error('WSS timeout')); }, 12_000);
        socket.onopen = () => { clearTimeout(timer); socket.close(); ok(); };
        socket.onerror = () => { clearTimeout(timer); fail(Error('WSS unavailable')); };
      });
    });
  } finally {
    clearTimeout(deadline);
    await browser.close();
  }
}
if (process.argv[2] === '--check') {
  await check(new URL(process.argv[3]).origin);
  console.log('HTTPS assets and both WSS handshakes verified');
  process.exit(0);
}
let forward, tunnel, origin, verified;
function start(command, args, options = {}) {
  const child = spawn(command, args, { windowsHide: true, stdio: 'ignore', ...options });
  child.on('error', err => console.error(new Date().toISOString(), err.code || 'start failed'));
  return child;
}
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => { forward?.kill(); tunnel?.kill(); process.exit(); });
for (;;) {
  if (!forward || forward.exitCode !== null || forward.signalCode || !forward.pid) {
    forward = start('ssh', [...sshArgs, '-o', 'ExitOnForwardFailure=yes', '-N', '-L', '127.0.0.1:' + port + ':127.0.0.1:18081', account]);
  }
  if (!tunnel || tunnel.exitCode !== null || tunnel.signalCode || !tunnel.pid) {
    origin = verified = undefined;
    tunnel = start(env.QINGZHOU_CLOUDFLARED, ['tunnel', '--no-autoupdate', '--protocol', 'http2', '--url', 'http://127.0.0.1:' + port], { stdio: ['ignore', 'ignore', 'pipe'] });
    const current = tunnel;
    createInterface({ input: current.stderr }).on('line', line => {
      const match = line.match(/https:[/][/][a-z0-9]+(?:-[a-z0-9]+)*[.]trycloudflare[.]com(?= |$)/);
      if (match && current === tunnel) { origin = match[0]; console.log(new Date().toISOString(), 'connector', current.pid, origin); }
    });
  }
  if (!origin) { await delay(3000); continue; }
  const candidate = origin;
  const nextCheckAt = Date.now() + 60_000;
  try {
    if (candidate !== verified) {
      const script = fileURLToPath(new URL('./verify-public-web.mjs', import.meta.url));
      const args = env.QINGZHOU_RELEASE_WEB_DIR ? [script, candidate, '--quality'] : [script, candidate];
      await exec(process.execPath, args, { windowsHide: true, timeout: 150000 });
      verified = candidate;
      console.log(new Date().toISOString(), 'end-to-end passed', candidate);
    }
    await check(candidate);
    if (candidate === origin && tunnel.exitCode === null && forward.exitCode === null) {
      await exec('ssh', [...sshArgs, account, 'lease', candidate], { windowsHide: true, timeout: 20000 });
      console.log(new Date().toISOString(), 'lease renewed', candidate);
    }
  } catch (error) {
    const firstLine = String(error.message).split(/\r?\n/)[0];
    console.error(new Date().toISOString(), 'lease withheld', firstLine);
  }
  await delay(Math.max(0, nextCheckAt - Date.now()));
}
