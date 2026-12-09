'use strict';
const form = document.querySelector('#authorization');
const statusLine = document.querySelector('#result');
const buttons = [...form.querySelectorAll('button')];
if (window.isSecureContext) {
  buttons.forEach(button => { button.disabled = false; });
} else {
  statusLine.textContent = '请在 HTTPS 网关或本机回环地址打开授权页。';
}
form.addEventListener('submit', async event => {
  event.preventDefault();
  if (!window.isSecureContext || !event.submitter) return;
  const decision = event.submitter.value;
  buttons.forEach(button => { button.disabled = true; });
  const data = Object.fromEntries(new FormData(form));
  form.elements.login_key.value = '';
  try {
    const response = await fetch('/account/device/approve', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      credentials: 'omit', redirect: 'error', body: JSON.stringify({ ...data, decision })
    });
    if (!response.ok) throw new Error();
    form.hidden = true;
    statusLine.textContent = decision === 'approve' ? '已授权。请返回客户端。' : '已拒绝。可关闭此页。';
  } catch {
    statusLine.textContent = '授权未确认。请检查账号、密钥和授权码是否正确且仍有效。';
    buttons.forEach(button => { button.disabled = false; });
  }
});
