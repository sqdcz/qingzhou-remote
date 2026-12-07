import { qualityForm, videoStats } from './quality.mjs';
import { installInput } from './input.mjs';
import { WEB, trimPassword } from './protocol.mjs';
import { endpoints, ViewerSession } from './session.mjs';
import { JpegScreen } from './video.mjs';

const stats = videoStats(document.querySelector('#video-stats'), '接收');
const workspace = document.querySelector('#workspace');
const waiting = document.querySelector('#waiting');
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
const quality = document.querySelector('#quality');
qualityForm(quality, settings => current?.setQuality(settings)
  ? (settings.custom ? '已发送自定义请求。旧版设备将使用清晰档。' : '已发送画质请求。') : '连接已结束。');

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
    stats.clear();
    current = undefined;
    device.disabled = password.disabled = connect.disabled = false;
    connect.hidden = false;
    disconnect.hidden = refresh.hidden = screen.hidden = hint.hidden = true;
    quality.open = false;
    quality.hidden = true;
    quality.querySelector('output').textContent = '';
    placeholder.hidden = false;
    monitor.classList.remove('live');
    screen.classList.remove('embedded-cursor');
    workspace.classList.remove('connected');
    waiting.textContent = '等待设备连接';
    dimensions.textContent = '';
    showStatus(message, error);
    if (document.activeElement === document.body) password.focus({ preventScroll: true });
  };
  let renderer;
  try {
    renderer = new JpegScreen(screen, (width, height) => {
      session.frameReady();
      stats.record(0, 1);
      const size = width + ' × ' + height;
      if (drawnSize === size) return;
      if (!drawnSize) {
        placeholder.hidden = true;
        quality.hidden = screen.hidden = refresh.hidden = hint.hidden = false;
        monitor.classList.add('live');
        const canControl = session.inputScreen?.platform !== WEB;
        screen.tabIndex = canControl ? 0 : -1;
        hint.textContent = canControl ? '点击画面控制键鼠，按 Esc 退出控制。' : '仅观看 · 对方正在共享浏览器画面。';
        if (canControl) removeInput = installInput(screen, session, () => ({ width: screen.width, height: screen.height, platform: session.inputScreen.platform }), () => disconnect.focus());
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
    cursorEmbedded: () => screen.classList.add('embedded-cursor'),
    video: (reader, bytes) => { stats.record(bytes, 0); renderer.receive(reader); }, ended: end,
  });
  password.value = '';
  device.disabled = password.disabled = connect.disabled = true;
  connect.hidden = true;
  disconnect.textContent = '取消连接';
  disconnect.hidden = false;
  waiting.textContent = '正在建立连接';
  workspace.classList.add('connected');
  disconnect.focus({ preventScroll: true });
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
