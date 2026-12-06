import { parseHostOrigin } from './host-origin.mjs';

const originKey = 'qingzhouHostOrigin';
const form = document.querySelector('#launcher');
const originInput = document.querySelector('#origin');
const openButton = form.querySelector('button');
const errorMessage = document.querySelector('#error');

try {
  originInput.value = parseHostOrigin(localStorage.getItem(originKey) ?? '') ?? '';
} catch {
  // The shortcut can still work when the browser blocks local storage.
}

originInput.addEventListener('input', () => {
  errorMessage.textContent = '';
});

form.addEventListener('submit', async (event) => {
  event.preventDefault();
  if (openButton.disabled) {
    return;
  }

  const origin = parseHostOrigin(originInput.value);
  if (!origin) {
    errorMessage.textContent = '请输入完整的 HTTPS 源地址。开发环境也可使用本机回环 HTTP 地址。';
    originInput.focus();
    return;
  }

  errorMessage.textContent = '';
  openButton.disabled = true;
  try {
    localStorage.setItem(originKey, origin);
  } catch {
    // Saving the origin is optional for each launch.
  }

  try {
    await chrome.tabs.create({ url: new URL('/web', origin).href });
  } catch {
    errorMessage.textContent = '无法打开网页被控页面，请重试。';
  } finally {
    openButton.disabled = false;
  }
});
