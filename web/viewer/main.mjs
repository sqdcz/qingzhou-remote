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
const layer = document.querySelector('#screen-layer');
const remotePointer = document.querySelector('#remote-pointer');
const remoteButtons = document.querySelector('#remote-buttons');
const touchPointer = document.querySelector('#touch-pointer');
const inverseLayer = new Map([remotePointer, touchPointer].map(el => [el, document.getElementById(el.id + '-inverse')]));
const placeholder = document.querySelector('#placeholder');
const dimensions = document.querySelector('#dimensions');
const hint = document.querySelector('#control-hint');
const status = document.querySelector('#status');
let current;
let address;
const quality = document.querySelector('#quality');
let requestedQuality;
qualityForm(quality, settings => {
  requestedQuality = settings;
  return current?.setQuality(settings) ? '已发送画质请求。' : '连接后将发送画质请求。';
});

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
    quality.querySelector('output').textContent = '';
    placeholder.hidden = false;
    monitor.classList.remove('live');
    layer.hidden = remoteButtons.hidden = remotePointer.hidden = touchPointer.hidden = true;
    for (const el of inverseLayer.values()) el.hidden = true;
    screen.style.cursor = '';
    workspace.classList.remove('connected');
    waiting.textContent = '等待设备连接';
    dimensions.textContent = '';
    showStatus(message, error);
    if (document.activeElement === document.body) password.focus({ preventScroll: true });
  };
  let renderer;
  let cursor;
  let cleanFrame;
  let waitingForCleanFrame = false;
  let shape;
  let xorPixels = [];
  let hasInverse = false;
  let local;
  try {
    renderer = new JpegScreen(screen, (width, height) => {
      session.frameReady();
      if (waitingForCleanFrame || xorPixels.length) drawCursor();
      stats.record(0, 1);
      const size = width + ' × ' + height;
      if (drawnSize === size) return;
      if (!drawnSize) {
        placeholder.hidden = true;
        if (requestedQuality) session.setQuality(requestedQuality);
        layer.hidden = screen.hidden = refresh.hidden = hint.hidden = false;
        monitor.classList.add('live');
        const canControl = session.inputScreen?.platform !== WEB;
        screen.tabIndex = canControl ? 0 : -1;
        hint.textContent = canControl ? '点击画面控制键鼠，按 Esc 退出控制。' : '仅观看 · 对方正在共享浏览器画面。';
        if (canControl) removeInput = installInput(screen, session, () => ({ width: screen.width, height: screen.height, platform: session.inputScreen.platform }), () => disconnect.focus(), point => { local = point; drawCursor(); });
        disconnect.textContent = '断开连接';
        showStatus('已连接设备 ' + target);
      }
      dimensions.textContent = drawnSize = size;
    }, () => session.requestKeyframe());
  } catch (error) {
    showStatus(error.message, true);
    return;
  }
  function drawCursor() {
    if (!cursor) return;
    const { x, y, sourceWidth, sourceHeight, visible } = cursor;
    waitingForCleanFrame = renderer.drawn < cleanFrame;
    screen.style.cursor = waitingForCleanFrame ? '' : 'none';
    // Match the host's encoded-input to cropped-source mapping, including both endpoints.
    const axis = (fraction, encoded, source) => encoded <= 1 ? 0 :
      Math.round(Math.min(encoded - 1, Math.floor(fraction * encoded)) * (source - 1) / (encoded - 1));
    const lx = local && axis(local[0], screen.width, sourceWidth);
    const ly = local && axis(local[1], screen.height, sourceHeight);
    remotePointer.hidden = !visible || !shape || waitingForCleanFrame;
    touchPointer.hidden = remotePointer.hidden || !local || (lx === x && ly === y);
    remoteButtons.hidden = remotePointer.hidden || !cursor.buttons;
    if (!remoteButtons.hidden) remoteButtons.textContent = ['左', '中', '右'].filter((_, i) => cursor.buttons & (1 << i)).join('+');
    for (const [element, mask] of inverseLayer) mask.hidden = element.hidden || !hasInverse;
    if (!remotePointer.hidden) place(remotePointer, x, y);
    if (!touchPointer.hidden) place(touchPointer, lx, ly);

    function place(element, px, py) {
      const left = px - shape.hotX, top = py - shape.hotY;
      element.style.left = 100 * left / sourceWidth + '%';
      element.style.top = 100 * top / sourceHeight + '%';
      element.style.width = 100 * shape.width / sourceWidth + '%';
      element.style.height = 100 * shape.height / sourceHeight + '%';
      if (hasInverse) {
        const mask = inverseLayer.get(element);
        for (const key of ['left', 'top', 'width', 'height']) mask.style[key] = element.style[key];
      }
      if (!xorPixels.length) return;
      // Read only the patch beneath this icon, including transparent pixels at clipped edges.
      const sx = screen.width / sourceWidth, sy = screen.height / sourceHeight;
      const bx = Math.floor(left * sx), by = Math.floor(top * sy);
      const bw = Math.ceil((left + shape.width) * sx) - bx, bh = Math.ceil((top + shape.height) * sy) - by;
      if (bw * bh > 1_048_576) return;
      const bg = screen.getContext('2d').getImageData(bx, by, bw, bh).data;
      const image = new ImageData(new Uint8ClampedArray(shape.pixels), shape.width, shape.height);
      for (const i of xorPixels) {
        const dx = Math.floor((left + (i % shape.width)) * sx) - bx;
        const dy = Math.floor((top + Math.floor(i / shape.width)) * sy) - by;
        for (let c = 0; c < 3; c++) image.data[4*i+c] ^= bg[4*(dy*bw+dx)+c];
        image.data[4*i+3] = 255;
      }
      element.getContext('2d').putImageData(image, 0, 0);
    }
  }
  const session = new ViewerSession({
    device: target, password: password.value, address, status: showStatus,
    cursorFeedback: update => {
      if (update.seq <= (cursor?.seq ?? 0n)) return;
      if (!cursor || update.shape || cursor.sourceWidth !== update.sourceWidth || cursor.sourceHeight !== update.sourceHeight) {
        cleanFrame = Math.max(1, renderer.received);
      }
      cursor = update;
      if (update.shape) {
        shape = update.shape;
        const { width, height, pixels } = shape;
        xorPixels = [];
        hasInverse = false;
        const mask = new ImageData(width, height);
        for (let i = 0; i < width * height; i++) {
          if (pixels[4*i+3] || !(pixels[4*i] || pixels[4*i+1] || pixels[4*i+2])) continue;
          if (pixels[4*i] === 255 && pixels[4*i+1] === 255 && pixels[4*i+2] === 255) {
            mask.data.fill(255, 4*i, 4*i+4);
            hasInverse = true;
          } else xorPixels.push(i);
        }
        if (hasInverse) for (const el of inverseLayer.values()) {
          el.width = width;
          el.height = height;
          el.getContext('2d').putImageData(mask, 0, 0);
        }
        const image = new ImageData(new Uint8ClampedArray(pixels), width, height);
        for (const el of [remotePointer, touchPointer]) {
          el.width = width;
          el.height = height;
          el.getContext('2d').putImageData(image, 0, 0);
        }
      }
      drawCursor();
    },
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
