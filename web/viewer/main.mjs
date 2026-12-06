import { installInput } from './input.mjs';
import { trimPassword } from './protocol.mjs';
import { endpoints, ViewerSession } from './session.mjs';
import { JpegScreen } from './video.mjs';

const form = document.querySelector('#connection-form');
const device = document.querySelector('#device');
const password = document.querySelector('#password');
const connect = document.querySelector('#connect');
const disconnect = document.querySelector('#disconnect');
const refresh = document.querySelector('#refresh');
const screen = document.querySelector('#screen');
const monitor = document.querySelector('#monitor');
const placeholder = document.querySelector('#placeholder');
const dimensions = document.querySelector('#dimensions');
const hint = document.querySelector('#control-hint');
const status = document.querySelector('#status');
let current;
let address;

function showStatus(text, error = false) {
  status.textContent = text;
  status.toggleAttribute('data-error', error);
}

try {
  address = endpoints(window.location);
  if (!globalThis.crypto?.subtle || !globalThis.WebSocket || !globalThis.createImageBitmap) {
    throw new Error('当前浏览器缺少安全连接或 JPEG 解码支持。');
  }
  connect.disabled = false;
  showStatus('尚未连接');
} catch (error) {
  showStatus(error.message, true);
}

form.addEventListener('submit', event => {
  event.preventDefault();
  if (!address || current || connect.disabled) return;
  if (!trimPassword(password.value)) {
    showStatus('请输入远端设备的连接密码。', true);
    password.focus();
    return;
  }
  const target = device.value;
  let removeInput;
  let drawnSize = '';
  const end = (message, error) => {
    removeInput?.();
    renderer.close();
    current = undefined;
    device.disabled = password.disabled = connect.disabled = false;
    connect.hidden = false;
    disconnect.hidden = refresh.hidden = screen.hidden = hint.hidden = true;
    placeholder.hidden = false;
    monitor.classList.remove('live');
    dimensions.textContent = '';
    showStatus(message, error);
    if (document.activeElement === document.body) password.focus({ preventScroll: true });
  };
  let renderer;
  try {
    renderer = new JpegScreen(screen, (width, height) => {
      session.frameReady();
      const size = width + ' × ' + height;
      if (drawnSize === size) return;
      if (!drawnSize) {
        placeholder.hidden = true;
        screen.hidden = refresh.hidden = hint.hidden = false;
        monitor.classList.add('live');
        disconnect.textContent = '断开连接';
        showStatus('已连接设备 ' + target);
      }
      dimensions.textContent = drawnSize = size;
    }, () => session.requestKeyframe());
  } catch (error) {
    showStatus(error.message, true);
    return;
  }
  const session = new ViewerSession({
    device: target, password: password.value, address, status: showStatus,
    video: reader => renderer.receive(reader), ended: end,
  });
  removeInput = installInput(screen, session, () => session.inputScreen, () => disconnect.focus());
  password.value = '';
  device.disabled = password.disabled = connect.disabled = true;
  connect.hidden = true;
  disconnect.textContent = '取消连接';
  disconnect.hidden = false;
  current = session;
  void session.start();
});

disconnect.addEventListener('click', () => {
  screen.blur();
  current?.stop();
});
refresh.addEventListener('click', () => current?.requestKeyframe());
window.addEventListener('pagehide', () => {
  screen.blur();
  current?.stop();
});
