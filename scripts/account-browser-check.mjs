// Run with a built server and the same Playwright environment as web/host/server-loopback.test.mjs.
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { createConnection, createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { frame, Kind, Writer } from '../web/viewer/protocol.mjs';

const require = createRequire(join(process.env.QINGZHOU_FIXTURE_TOOLS || '.', 'package.json'));
const {chromium} = require('playwright-core');
const exe = resolve(process.argv[2] || process.env.QINGZHOU_SERVER_EXE);
const dir = await mkdtemp(join(tmpdir(), 'qz-account-'));
const env = {...process.env, QZOJ_LISTEN:'127.0.0.1', QZOJ_PUBLIC:'127.0.0.1', QZOJ_DB:join(dir,'db.sqlite'), QZOJ_ADMIN_TOKEN:'separate-admin-fixture'};
for (const name of ['QZOJ_COMMUNITY_RELAYS','QZOJ_RELAY_ID','QZOJ_RELAY_KEY','QZOJ_TAILSCALE_SOURCES_FILE']) delete env[name];
const checkSync = process.argv.includes('--sync');
if (checkSync) env.QZOJ_ACCOUNT_REGISTRATION = '1';
else delete env.QZOJ_ACCOUNT_REGISTRATION;
const sockets = []; let server, browser;
const cli = args => execFileSync(exe, ['account',...args], {env,encoding:'utf8',stdio:['ignore','pipe','pipe']}).trim();
async function ports() {
  const listeners = [];
  try {
    for (const key of ['QZOJ_API_PORT','QZOJ_SIGNAL_PORT','QZOJ_RELAY_PORT']) {
      const l = createServer(); listeners.push(l); l.listen(0,'127.0.0.1'); await once(l,'listening'); env[key]=String(l.address().port);
    }
  } finally { await Promise.all(listeners.map(l=>new Promise(resolve=>l.close(resolve)))); }
}
async function register(id) {
  const socket=createConnection({port:Number(env.QZOJ_SIGNAL_PORT),host:'127.0.0.1'}); sockets.push(socket);
  await once(socket,'connect'); const incoming=once(socket,'data');
  socket.write(frame(Kind.Hello,new Writer().string(id).string('Fixture '+id).u32(0).string('check').finish()));
  const [packet]=await incoming; assert.equal(packet[4],Kind.HelloAck);
}
try {
  await ports(); const url='http://127.0.0.1:'+env.QZOJ_API_PORT;
  const key=cli(['create','first']); assert.match(key,/^qzk_[0-9a-f]{64}$/); cli(['create','second']);
  server=spawn(exe,['all'],{env,stdio:'ignore',windowsHide:true});
  for(let n=0;n<120;n++){if(await fetch(url+'/account/activate').then(r=>r.ok).catch(()=>false))break;if(n===119)throw Error('API did not start');await sleep(100);}
  await register('111111111');await register('222222222');cli(['bind','first','111111111']);cli(['bind','second','222222222']);
  const request=(path,body,token)=>fetch(url+path,{method:body?'POST':'GET',headers:{...(body?{'Content-Type':'application/json'}:{}),...(token?{Authorization:'Bearer '+token}:{})},body:body?JSON.stringify(body):undefined});
  assert.equal((await request('/account/devices')).status,401);
  assert.equal((await request('/account/devices',null,env.QZOJ_ADMIN_TOKEN)).status,401);
  browser=await chromium.launch(process.env.QINGZHOU_BROWSER?{executablePath:process.env.QINGZHOU_BROWSER}:{channel:'msedge'});
  const page=await browser.newPage({viewport:{width:320,height:640}});
  async function approve(account, password, scope) {
    const grant=await (await request('/account/device/start',scope ? {scope} : {})).json();
    assert.equal(grant.verification_uri,'/account/activate');
    await page.goto(url+grant.verification_uri);
    assert.equal(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth),true);
    await page.locator('[name=user_code]').fill(grant.user_code);
    const scopeForm=page.locator('#device-code button');
    if(await scopeForm.count()) await scopeForm.click();
    await page.locator('[name=account]').fill(account);
    await page.locator('[name=login_key]').fill(password);
    await page.locator('[value=approve]').click();
    await page.locator('#authorization').waitFor({state:'hidden'});
    const token=await (await request('/account/device/token',{device_code:grant.device_code})).json();
    assert.equal(token.scope,scope ?? 'devices:read');
    return {grant, token};
  }
  const {grant, token}=await approve('first',key);
  const rows=await (await request('/account/devices',null,token.access_token)).json();assert.equal(rows.account,'first');assert.deepEqual(rows.devices.map(d=>d.id),['111111111']);
  assert.equal((await request('/api/overview',null,token.access_token)).status,401);
  assert.equal((await request('/account/device/token',{device_code:grant.device_code})).status,400);
  cli(['unbind','first','111111111']);assert.deepEqual((await (await request('/account/devices',null,token.access_token)).json()).devices,[]);
  assert.equal((await request('/account/logout',{},token.access_token)).status,200);assert.equal((await request('/account/devices',null,token.access_token)).status,401);
  console.log('PASS: real browser approval at 320px, native device registration, ownership isolation, one-time redemption, admin separation, unbind and logout');
  if (checkSync) {
    const oldScope=(await approve('first',key)).token.access_token;
    assert.equal((await request('/account/profile',null,oldScope)).status,403);
    assert.equal((await request('/account/sessions',null,oldScope)).status,403);
    assert.equal((await request('/account/logout',{},oldScope)).status,200);
    const password='isolated-fixture-password-43';
    const scope='devices:read profiles:sync';
    await page.goto(url+'/account/register');
    await page.locator('[name=account]').fill('registered');
    await page.locator('[name=password]').fill(password);
    await page.locator('#registration button').click();
    await page.locator('#registration').waitFor({state:'hidden'});
    const first=(await approve('registered',password,scope)).token.access_token;
    const second=(await approve('registered',password,scope)).token.access_token;
    const otherKey=cli(['create','other-sync']);
    const outsider=(await approve('other-sync',otherKey,scope)).token.access_token;
    const profile={version:1,name:'Trial',signals:['node.example:21116'],relays:[],policy:{mode:'automatic'}};
    const empty={revision:0,profile:null};
    assert.deepEqual(await (await request('/account/profile',null,first)).json(),empty);
    const invalid=await request('/account/profile',{base_revision:0,profile:{...profile,password:'fixture-only'}},first);
    assert.equal(invalid.status,400);
    const upload=await request('/account/profile',{base_revision:0,profile},first);
    assert.equal(upload.status,200);
    const stored=await upload.json();
    assert.ok(stored.revision>0);
    assert.deepEqual(await (await request('/account/profile',null,second)).json(),stored);
    assert.deepEqual(await (await request('/account/profile',null,outsider)).json(),empty);
    assert.equal((await request('/account/profile',{base_revision:0,profile},second)).status,409);
    const list=await (await request('/account/sessions',null,first)).json();
    const target=list.sessions.find(session=>!session.current);
    assert.ok(target);
    assert.equal((await request('/account/sessions/revoke',{session_id:target.id},outsider)).status,404);
    assert.equal((await request('/account/sessions/revoke',{session_id:target.id},first)).status,200);
    assert.equal((await request('/account/profile',null,second)).status,401);
    assert.equal((await request('/account/profile',null,first)).status,200);
    console.log('PASS: browser registration, two-device profile sync, credential rejection, conflict detection, account isolation and session revocation');
  }
} finally {
  await browser?.close(); for(const s of sockets)s.destroy();
  if(server && server.exitCode===null){const closed=once(server,'close');server.kill();await closed;}
  await rm(dir,{recursive:true,force:true,maxRetries:4,retryDelay:100});
}
