'use strict';
const statusLine = document.querySelector('#result');
const codeForm = document.querySelector('#device-code');
const authorization = document.querySelector('#authorization');
const passwordForm = document.querySelector('#password-authorization');
const emailForm = document.querySelector('#email-authorization');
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
  const confirmation = document.querySelector('#email-confirmation');
  const sendCode = document.querySelector('#send-email-code');
  let request;
  let sentTo;

  function resetEmailCode() {
    if (!emailForm) return;
    sentTo = undefined;
    confirmation.hidden = true;
    emailForm.elements.email_code.value = '';
    sendCode.textContent = '发送验证码';
  }

  function lockForms(value) {
    locked(codeForm, value);
    locked(passwordForm, value);
    if (emailForm) {
      locked(emailForm, value);
      if (!sentTo) {
        emailForm.elements.email_code.disabled = true;
        confirmation.querySelector('button').disabled = true;
      }
    }
  }

  function finish(message) {
    request = undefined;
    resetEmailCode();
    authorization.hidden = true;
    codeForm.hidden = true;
    statusLine.textContent = message;
  }

  locked(codeForm, false);
  code.addEventListener('input', () => {
    request = undefined;
    authorization.hidden = true;
    passwordForm.elements.login_key.value = '';
    resetEmailCode();
    statusLine.textContent = '';
  });
  codeForm.addEventListener('submit', async event => {
    event.preventDefault();
    const user_code = code.value.trim().toUpperCase();
    lockForms(true);
    authorization.hidden = true;
    request = undefined;
    resetEmailCode();
    statusLine.textContent = '';
    try {
      const { scope } = await post('/account/device/scope', { user_code });
      const labels = new Map([
        ['devices:read', '读取此账号显式绑定的设备及在线状态。'],
        ['devices:read account:name', '读取此账号的设备及在线状态，并编辑昵称。'],
        ['devices:read profiles:sync', '读取此账号显式绑定的设备及在线状态，读取和更新节点配置，以及查看和撤销登录会话。']
      ]);
      if (!labels.has(scope)) throw new Error();
      request = { user_code, scope };
      document.querySelector('#requested-scope').textContent = labels.get(scope);
      authorization.hidden = false;
    } catch {
      statusLine.textContent = '无法读取申请权限。请检查授权码是否正确且仍有效。';
    } finally {
      lockForms(false);
      if (request) (emailForm?.elements.email ?? passwordForm.elements.account).focus();
    }
  });
  passwordForm.addEventListener('submit', async event => {
    event.preventDefault();
    if (!request || !event.submitter) return;
    const decision = event.submitter.value;
    const data = Object.fromEntries(new FormData(passwordForm));
    passwordForm.elements.login_key.value = '';
    lockForms(true);
    try {
      await post('/account/device/approve', { ...data, ...request, decision });
      finish(decision === 'approve' ? '已授权。请返回客户端。' : '已拒绝。可关闭此页。');
    } catch (error) {
      statusLine.textContent = error.message === 'slow_down'
        ? '尝试次数过多，请稍后再试。'
        : '授权未确认。请检查账号、登录凭据和授权码是否正确且仍有效。';
      lockForms(false);
    }
  });

  if (emailForm) {
    const mailbox = emailForm.elements.email;
    const emailCode = emailForm.elements.email_code;
    mailbox.addEventListener('input', () => {
      resetEmailCode();
      if (request) lockForms(false);
      statusLine.textContent = '';
    });
    sendCode.addEventListener('click', async () => {
      if (!request || !mailbox.reportValidity()) return;
      const email = mailbox.value.trim();
      lockForms(true);
      statusLine.textContent = '正在发送验证码…';
      try {
        await post('/account/device/email/request', { ...request, email });
        sentTo = email;
        emailCode.value = '';
        confirmation.hidden = false;
        sendCode.textContent = '重新发送验证码';
        statusLine.textContent = '验证码已发送，请查收邮件。';
      } catch (error) {
        if (error.message !== 'slow_down') resetEmailCode();
        const messages = new Map([
          ['slow_down', '发送过于频繁，请稍后再试。'],
          ['invalid_email', '请输入有效的邮箱地址。'],
          ['invalid_grant', '此申请已失效。请重新输入客户端授权码并查看权限。']
        ]);
        statusLine.textContent = messages.get(error.message) ?? '验证码暂未发送，请稍后再试。';
      } finally {
        lockForms(false);
        if (sentTo) emailCode.focus();
      }
    });
    emailForm.addEventListener('submit', async event => {
      event.preventDefault();
      if (!request || !sentTo) return;
      const code = emailCode.value;
      lockForms(true);
      try {
        await post('/account/device/email/approve', { ...request, email: sentTo, code });
        finish('已授权。请返回客户端。');
      } catch (error) {
        statusLine.textContent = error.message === 'invalid_grant'
          ? '此申请已失效。请重新输入客户端授权码并查看权限。'
          : '验证码验证未完成。请检查验证码或重新发送。';
        lockForms(false);
        emailCode.focus();
        emailCode.select();
      }
    });
  }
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
