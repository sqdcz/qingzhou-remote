'use strict';
const statusLine = document.querySelector('#result');
const codeForm = document.querySelector('#device-code');
const authorization = document.querySelector('#authorization');
const registration = document.querySelector('#registration');

async function post(path, data) {
  const response = await fetch(path, {
    method: 'POST', headers: { 'Content-Type': 'application/json' },
    credentials: 'omit', redirect: 'error', body: JSON.stringify(data)
  });
  const result = await response.json();
  if (!response.ok) throw new Error(result.error);
  return result;
}

function locked(form, value) {
  for (const input of form.elements) input.disabled = value;
}

if (!window.isSecureContext) {
  statusLine.textContent = '请在 HTTPS 网关或本机回环地址打开此页。';
} else if (codeForm) {
  const code = codeForm.elements.user_code;
  let request;
  locked(codeForm, false);
  code.addEventListener('input', () => {
    request = null;
    authorization.hidden = true;
    authorization.elements.login_key.value = '';
    statusLine.textContent = '';
  });
  codeForm.addEventListener('submit', async event => {
    event.preventDefault();
    const user_code = code.value.trim().toUpperCase();
    locked(codeForm, true);
    locked(authorization, true);
    authorization.hidden = true;
    request = null;
    statusLine.textContent = '';
    try {
      const { scope } = await post('/account/device/scope', { user_code });
      const labels = new Map([
        ['devices:read', '读取此账号显式绑定的设备及在线状态。'],
        ['devices:read profiles:sync', '读取此账号显式绑定的设备及在线状态，读取和更新节点配置，以及查看和撤销登录会话。']
      ]);
      if (!labels.has(scope)) throw new Error();
      request = { user_code, scope };
      document.querySelector('#requested-scope').textContent = labels.get(scope);
      authorization.hidden = false;
      locked(authorization, false);
      authorization.elements.account.focus();
    } catch {
      statusLine.textContent = '无法读取申请权限。请检查授权码是否正确且仍有效。';
    } finally {
      locked(codeForm, false);
    }
  });
  authorization.addEventListener('submit', async event => {
    event.preventDefault();
    if (!request || !event.submitter) return;
    const decision = event.submitter.value;
    const data = Object.fromEntries(new FormData(authorization));
    authorization.elements.login_key.value = '';
    locked(codeForm, true);
    locked(authorization, true);
    try {
      await post('/account/device/approve', { ...data, ...request, decision });
      authorization.hidden = true;
      codeForm.hidden = true;
      statusLine.textContent = decision === 'approve' ? '已授权。请返回客户端。' : '已拒绝。可关闭此页。';
    } catch (error) {
      statusLine.textContent = error.message === 'slow_down'
        ? '尝试次数过多，请稍后再试。'
        : '授权未确认。请检查账号、登录凭据和授权码是否正确且仍有效。';
      locked(codeForm, false);
      locked(authorization, false);
    }
  });
} else if (registration) {
  locked(registration, false);
  registration.addEventListener('submit', async event => {
    event.preventDefault();
    const data = Object.fromEntries(new FormData(registration));
    registration.elements.password.value = '';
    locked(registration, true);
    try {
      await post('/account/register', data);
      registration.hidden = true;
      statusLine.textContent = '注册成功。可以返回授权页登录。';
    } catch (error) {
      const messages = new Map([
        ['registration_disabled', '此服务暂未开放注册。'],
        ['account_unavailable', '此账号名不可用。'],
        ['invalid_account', '请按格式输入账号名。'],
        ['invalid_password', '密码须至少 12 个字符、最多 256 字节，且不能包含控制字符。'],
        ['slow_down', '注册尝试过多，请稍后再试。']
      ]);
      statusLine.textContent = messages.get(error.message) ?? '注册暂未成功，请稍后再试。';
      locked(registration, false);
    }
  });
}
