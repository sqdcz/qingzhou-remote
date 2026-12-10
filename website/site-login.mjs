import { session, saveSession } from './account-entry.mjs';

const sendForm = document.querySelector('#send-code');
const verifyForm = document.querySelector('#verify-code');
const email = document.querySelector('#email');
const code = document.querySelector('#code');
const status = document.querySelector('#account-status');
const logout = document.querySelector('#logout');
const scope = 'devices:read account:name';
const nickname = document.querySelector('#nickname');
const nameForm = document.querySelector('#edit-name');
let nameLoadedFor;
let grant;
let sentTo;
let verified = false;
let busy = false;

async function request(path, data, token) {
  const response = await fetch('/account/' + path, {
    method: data ? 'POST' : 'GET',
    headers: { ...(data ? { 'Content-Type': 'application/json' } : {}), ...(token ? { Authorization: 'Bearer ' + token } : {}) },
    body: data ? JSON.stringify(data) : undefined,
    cache: 'no-store', credentials: 'omit', redirect: 'error', signal: AbortSignal.timeout(22000),
  });
  const result = await response.json();
  if (!response.ok) throw Object.assign(new Error(result.error), { status: response.status });
  return result;
}

function render(active) {
  document.querySelector('#sign-in').hidden = Boolean(active);
  document.querySelector('#signed-in').hidden = !active;
  document.querySelector('#identity').textContent = active?.email ?? '';
  nameLoadedFor = undefined;
  nameForm.hidden = true;
  displayName('');
  document.querySelector('#device-list').replaceChildren();
}

function displayName(name) {
  document.querySelector('#display-name').textContent = name || '我的账号';
  document.querySelector('#avatar').textContent = [...name][0] || '轻';
  nickname.value = name;
}

async function loadName(active) {
  try {
    const result = await request('name', null, active.token);
    if (session()?.token !== active.token) return;
    nameLoadedFor = active.token;
    displayName(result.display_name);
    nameForm.hidden = false;
  } catch (error) {
    if (session()?.token === active.token && error.status === 403) {
      status.textContent = '重新登录后可设置昵称。';
    }
  }
}

async function devices(active) {
  try {
    const { devices } = await request('devices', null, active.token);
    if (session()?.token !== active.token) return;
    const list = document.querySelector('#device-list');
    for (const device of devices) {
      const row = document.createElement('li');
      row.textContent = (device.name || device.id) + ' · ' + (device.online ? '在线' : '离线');
      list.append(row);
    }
    if (!list.childElementCount) list.textContent = '暂无已绑定设备。';
  } catch (error) {
    if (session()?.token !== active.token) return;
    if (error.status === 401) {
      saveSession(null);
      render(null);
      status.textContent = '登录已过期，请重新登录。';
    } else status.textContent = '暂时无法读取设备。';
  }
}

async function perform(action) {
  if (busy) return;
  busy = true;
  const controls = [...document.querySelectorAll('form input, form button, #logout')];
  controls.forEach(control => { control.disabled = true; });
  status.textContent = '';
  try { await action(); } catch (error) {
    if (error.message === 'invalid_grant') {
      grant = undefined;
      sentTo = undefined;
      verified = false;
      verifyForm.hidden = true;
    }
    const errors = {
      slow_down: '请求过于频繁，请稍后再试。',
      invalid_email_code: '验证码无效、已过期或尝试次数过多。',
      invalid_grant: '请重新发送验证码。',
      mail_unavailable: '暂时无法发送邮件，请稍后再试。',
      invalid_name: '昵称最多 24 个字符，不能包含换行或控制字符。',
      invalid_email: '请输入有效的邮箱地址。',
    };
    status.textContent = errors[error.message] || '操作未完成，请稍后重试。';
  } finally {
    controls.forEach(control => { control.disabled = false; });
    busy = false;
  }
}

sendForm.addEventListener('submit', event => {
  event.preventDefault();
  void perform(async () => {
    const address = email.value.trim();
    if (!grant || Date.now() >= grant.expires || verified) {
      const next = await request('device/start', { scope });
      grant = {...next, expires: Date.now() + next.expires_in * 1000};
      verified = false;
      sentTo = undefined;
      verifyForm.hidden = true;
    }
    await request('device/email/request', { email: address, user_code: grant.user_code, scope });
    sentTo = address;
    code.value = '';
    verifyForm.hidden = false;
    status.textContent = '验证码已发送，请查看邮箱。';
  }).then(() => { if (!verifyForm.hidden) code.focus(); });
});

email.addEventListener('input', () => {
  verifyForm.hidden = email.value.trim() !== sentTo;
  code.value = '';
});

verifyForm.addEventListener('submit', event => {
  event.preventDefault();
  if (!grant || sentTo !== email.value.trim()) return;
  void perform(async () => {
    if (!verified) {
      await request('device/email/approve', { email: sentTo, user_code: grant.user_code, scope, code: code.value });
      verified = true;
    }
    const result = await request('device/token', { device_code: grant.device_code });
    if (result.scope !== scope || !result.access_token || !(result.expires_in > 0)) throw new Error('invalid_grant');
    const active = { token: result.access_token, email: sentTo, expires: Date.now() + result.expires_in * 1000 };
    saveSession(active);
    grant = undefined;
    sentTo = undefined;
    verified = false;
    sendForm.reset();
    verifyForm.hidden = true;
    render(active);
    await Promise.all([devices(active), loadName(active)]);
  });
});

logout.addEventListener('click', () => {
  void perform(async () => {
    const active = session();
    if (active) {
      try { await request('logout', {}, active.token); } catch (error) { if (error.status !== 401) throw error; }
    }
    saveSession(null);
    render(null);
    status.textContent = '已退出登录。';
  });
});

const active = session();
render(active);
for (const button of document.querySelectorAll('form button')) button.disabled = false;
nameForm.addEventListener('submit', event => {
  event.preventDefault();
  const token = session()?.token;
  if (!token || token !== nameLoadedFor) return;
  void perform(async () => {
    const name = nickname.value.trim();
    if ([...name].length > 24) throw new Error('invalid_name');
    const result = await request('name', { display_name: name }, token);
    displayName(result.display_name);
    status.textContent = '昵称已保存。';
  });
});
if (active) void Promise.all([devices(active), loadName(active)]);
