import { qualityForm, videoStats } from '../viewer/quality.mjs';
import { DisplayCapture, selectDisplay } from './capture.mjs';
import { HostSession } from './session.mjs';

const get = id => document.getElementById(id);
const stats = videoStats(get('video-stats'), '发送');
const start = get('start');
const offline = get('offline');
const credentials = get('credentials');
const request = get('request');
const preview = get('preview');
const choose = get('choose');
const accept = get('accept');
const stop = get('stop');
const logout = get('logout');
const status = get('status');

function render({ state, message, choosing, id, password, peer }) {
  if (state !== 'streaming') stats.clear();
  const online = state !== 'offline' && state !== 'opening';
  offline.hidden = online;
  start.disabled = state !== 'offline' || choosing;
  credentials.hidden = state !== 'idle';
  get('device').textContent = state === 'idle' ? id : '';
  get('password').textContent = state === 'idle' ? password : '';
  request.hidden = !peer;
  get('peer').textContent = peer ?? '';
  choose.hidden = state !== 'pending';
  accept.hidden = state !== 'preview';
  accept.disabled = choosing;
  const awaitingConsent = ['pending', 'choosing', 'preview'].includes(state);
  stop.textContent = awaitingConsent ? '拒绝本次请求' : '立即停止共享';
  preview.hidden = !peer || state === 'pending' || state === 'choosing';
  get('placeholder').hidden = !preview.hidden;
  logout.hidden = !online;
  status.dataset.state = state;
  status.textContent = message;
}

function localClick(button, action) {
  button.addEventListener('click', event => {
    if (event.isTrusted) action();
  });
}

const supportedOrigin = location.protocol === 'https:' ||
  (location.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname));

if (!supportedOrigin || !self.isSecureContext || self !== top) {
  status.textContent = '请在浏览器独立标签页通过 HTTPS 打开本页。';
} else if (!navigator.mediaDevices?.getDisplayMedia || !crypto.subtle) {
  status.textContent = '当前浏览器无法共享画面。请使用支持屏幕共享的桌面浏览器。';
} else {
  const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:';
  const address = {
    signal: scheme + '//' + location.host + '/ws',
    relay: scheme + '//' + location.host + '/relay-ws',
  };
  const host = new HostSession({ address, selectDisplay, capture: new DisplayCapture(preview), changed: render,
    qualityChanged: settings => showQuality(settings),
    sent: (bytes, width, height) => stats.record(bytes, 1, width, height) });
  const showQuality = qualityForm(get('quality'), settings => {
    host.setQuality(settings);
    return '已应用共享画质。';
  });
  localClick(start, () => host.start());
  localClick(choose, () => void host.choose());
  localClick(accept, () => void host.accept());
  localClick(stop, () => host.endShare());
  localClick(logout, () => host.stop());
  window.addEventListener('pagehide', () => host.stop());
  render({ state: 'offline', message: '尚未上线。' });
}
