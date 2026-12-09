const status = document.querySelector('#account-status');
const approval = document.querySelector('#account-approval');
const code = document.querySelector('#account-code');
const devices = document.querySelector('#account-devices');
const login = document.querySelector('#account-login');
const refresh = document.querySelector('#account-refresh');
const exit = document.querySelector('#account-exit');
const target = document.querySelector('#device');
const password = document.querySelector('#password');
const tailscaleStatus = document.querySelector('#tailscale-status');
const tailscaleDevices = document.querySelector('#tailscale-devices');
const loginPrompt = '登录后可查看自己的已绑定设备。';
const tailscalePrompt = '登录后可查看管理员为此账号授权的设备。';
let account = '';
let token = '';
let generation = 0;
let expiry, poll;
let selectedId = '';

async function request(path, body, bearer) {
  const headers = {};
  if (bearer) headers.Authorization = 'Bearer ' + bearer;
  if (body) headers['Content-Type'] = 'application/json';
  return fetch('/account/' + path, {
    method: body ? 'POST' : 'GET', headers, body: JSON.stringify(body),
    mode: 'same-origin', credentials: 'omit', redirect: 'error', cache: 'no-store',
    signal: AbortSignal.timeout(15000),
  });
}

function clearAccount(message) {
  generation++;
  clearTimeout(expiry);
  clearTimeout(poll);
  account = token = '';
  if (selectedId && selectedId === target.value) target.value = '';
  selectedId = '';
  clearLists();
  code.textContent = '';
  approval.hidden = refresh.hidden = exit.hidden = true;
  login.hidden = false;
  status.textContent = message;
}

function clearLists() {
  devices.replaceChildren();
  tailscaleDevices.replaceChildren();
  tailscaleStatus.textContent = token ? '等待检查管理员授权…' : tailscalePrompt;
}

async function loadTailscale(current) {
  try {
    const response = await request('tailscale/devices', undefined, token);
    if (current !== generation) return;
    if ([401, 403].includes(response.status)) return clearAccount('授权已失效，请重新登录。');
    if (!response.ok) throw new Error();
    const data = await response.json();
    if (current !== generation) return;
    if (data.configured === false) {
      tailscaleStatus.textContent = '当前账号没有管理员配置的 Tailscale 目录。';
      return;
    }
    if (data.configured !== true || !Array.isArray(data.devices)) throw new Error();
    const rows = document.createDocumentFragment();
    for (const item of data.devices) {
      const row = document.createElement('li');
      row.textContent = [item.name || item.id, item.os, ...item.addresses].filter(Boolean).join(' · ');
      rows.append(row);
    }
    tailscaleStatus.textContent = rows.childElementCount ? '管理员为此账号授权的设备。' : '尚无获准显示的设备。';
    tailscaleDevices.replaceChildren(rows);
  } catch {
    if (current !== generation) return;
    tailscaleStatus.textContent = '此来源暂不可用。';
  }
}

async function loadDevices() {
  const current = ++generation;
  clearLists();
  status.textContent = '正在读取已绑定设备…';
  try {
    const response = await request('devices', undefined, token);
    if (current !== generation) return;
    if ([401, 403].includes(response.status)) return clearAccount('授权已失效，请重新登录。');
    if (!response.ok) throw new Error();
    const data = await response.json();
    if (current !== generation) return;
    if (data.account !== account || !Array.isArray(data.devices)) throw new Error();
    const rows = document.createDocumentFragment();
    for (const item of data.devices) {
      if (typeof item?.id !== 'string' || !/^[0-9]{6,12}$/.test(item.id)) continue;
      const row = document.createElement('li');
      const button = document.createElement('button');
      button.type = 'button';
      const name = document.createElement('strong');
      name.textContent = item.name || item.id;
      const details = document.createElement('span');
      details.className = 'device-details';
      details.textContent = [item.name && item.id, item.platform, item.online ? '在线' : '离线'].filter(Boolean).join(' · ');
      button.append(name, details);
      button.addEventListener('click', () => {
        if (!token || target.disabled || current !== generation) return;
        selectedId = target.value = item.id;
        password.value = '';
        password.focus();
      });
      row.append(button);
      rows.append(row);
    }
    status.textContent = account + (rows.childElementCount ? ' · 选择设备后，输入连接密码。' : ' · 尚无已绑定设备。');
    devices.replaceChildren(rows);
  } catch {
    if (current === generation) status.textContent = '设备列表读取失败，可刷新重试。';
  }
  if (current === generation) void loadTailscale(current);
}

login.addEventListener('click', async () => {
  const current = ++generation;
  login.hidden = true;
  exit.hidden = false;
  exit.textContent = '取消登录';
  status.textContent = '正在获取验证码…';
  try {
    const response = await request('device/start', {});
    if (!response.ok) throw new Error();
    const start = await response.json();
    if (current !== generation) return;
    if (!start.device_code || !start.user_code || start.verification_uri !== '/account/activate' || !(start.expires_in > 0)) throw new Error();
    code.textContent = start.user_code;
    approval.hidden = false;
    status.textContent = '等待账号授权。';
    expiry = setTimeout(() => clearAccount('验证码已过期，请重新登录。'), start.expires_in * 1000);
    let delay = Math.max(5, Number(start.interval) || 5) * 1000;
    async function check() {
      try {
        const response = await request('device/token', { device_code: start.device_code });
        const result = await response.json();
        if (current !== generation) return;
        if (response.status === 400 && ['authorization_pending', 'slow_down'].includes(result.error)) {
          if (result.error === 'slow_down') delay += 5000;
          poll = setTimeout(check, delay);
          return;
        }
        if (!response.ok || !result.access_token || result.scope !== 'devices:read' || !(result.expires_in > 0)) throw new Error();
        if (typeof result.account !== 'string' || !result.account) throw new Error();
        account = result.account;
        token = result.access_token;
        clearTimeout(expiry);
        expiry = setTimeout(() => clearAccount('授权已到期，请重新登录。'), result.expires_in * 1000);
        code.textContent = '';
        approval.hidden = true;
        refresh.hidden = false;
        exit.textContent = '退出账号';
        if (document.visibilityState === 'visible') await loadDevices();
      } catch {
        if (current === generation) clearAccount('授权未完成，请重新登录。');
      }
    }
    poll = setTimeout(check, delay);
  } catch {
    if (current === generation) clearAccount('账号服务暂不可用。仍可通过设备 ID 请求连接。');
  }
});

exit.addEventListener('click', async () => {
  const previous = token;
  clearAccount(previous ? '已退出账号。' : '已取消登录。');
  const current = generation;
  if (previous) {
    try {
      const response = await request('logout', {}, previous);
      if (!response.ok && response.status !== 401) throw new Error();
    } catch {
      if (current === generation) status.textContent = '本页已退出，服务端注销尚未确认。';
    }
  }
});
refresh.addEventListener('click', loadDevices);
function syncVisibility() {
  if (!token) return;
  if (document.visibilityState === 'visible') void loadDevices();
  else { generation++; clearLists(); }
}
document.addEventListener('visibilitychange', syncVisibility);
if (window.isSecureContext) {
  login.hidden = false;
  status.textContent = loginPrompt;
  window.addEventListener('pagehide', () => clearAccount(loginPrompt));
}
