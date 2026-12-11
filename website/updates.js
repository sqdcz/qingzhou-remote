// The browser receives only the installed version, never the device ID or server password.
function versionStatus(installed, stable) {
  const parts = /^([0-9]{1,6})[.]([0-9]{1,6})[.]([0-9]{1,6})(?:-([0-9A-Za-z.-]+))?$/.exec(installed || '');
  if (!parts) return '服务器正式版 v' + stable + ' · 选择设备下载安装';
  const target = stable.split('.').map(Number);
  const current = parts.slice(1, 4).map(Number);
  const difference = target.findIndex((part, i) => part !== current[i]);
  const relation = difference < 0 ? (parts[4] ? 1 : 0) : target[difference] - current[difference];
  if (relation > 0) return '当前 v' + installed + ' · 可更新至正式版 v' + stable;
  if (relation === 0) return '当前 v' + installed + ' · 已是服务器正式版';
  return '当前 v' + installed + ' · 服务器正式版为 v' + stable + '，无需降级';
}

async function showRelease() {
  const status = document.getElementById('stable-status');
  const links = [...document.querySelectorAll('[data-package]')];
  try {
    const response = await fetch('updates.json', { cache: 'no-cache' });
    if (!response.ok) throw new Error('Update catalog unavailable');
    const release = await response.json();
    if (!/^[0-9]+[.][0-9]+[.][0-9]+$/.test(release.version)) throw new Error('Invalid version');
    const prefix = 'releases/v' + release.version + '/';
    const packages = links.map(link => {
      const entry = release.packages[link.dataset.package];
      if (!entry || !entry.url.startsWith(prefix) || !/^QingzhouRemote-[A-Za-z0-9.-]+$/.test(entry.url.slice(prefix.length)) ||
          !/^[a-f0-9]{64}$/.test(entry.sha256) || !Number.isSafeInteger(entry.size) || entry.size <= 0) {
        throw new Error('Invalid package entry');
      }
      return entry;
    });
    const hashes = document.getElementById('release-hashes');
    packages.forEach((entry, index) => {
      links[index].href = entry.url;
      links[index].download = entry.url.slice(prefix.length);
      const row = document.createElement('li');
      const hash = document.createElement('code');
      hash.textContent = entry.sha256;
      row.append(links[index].download + ' · ' + (entry.size / 1048576).toFixed(1) + ' MiB ', hash);
      hashes.append(row);
    });
    document.getElementById('upstream-release').href = 'https://github.com/sqdcz/qingzhou-remote/releases/tag/v' + release.version;
    status.textContent = versionStatus(new URLSearchParams(location.search).get('installed'), release.version);
  } catch {
    status.textContent = '未能读取服务器版本，可使用下方 GitHub 下载入口。';
  }
}

async function devicePackage(device) {
  const ua = device.userAgent || '';
  const info = device.userAgentData;
  if (/Android/i.test(ua) || info?.platform === 'Android') {
    const version = /Android (\d+)/i.exec(ua);
    if (version && Number(version[1]) >= 8) return ['android-preview', '下载 Android 新版', 'Android 8.0 及以上。新版是独立预览应用，可与旧正式版并存。'];
    return [null, '查看可用安装包', 'Android 版本低于 8.0，或浏览器未提供系统版本。请查看下方下载说明。'];
  }
  if (/Windows/i.test(ua) || info?.platform === 'Windows') {
    let canUseLegacyAgent = true;
    if (info?.getHighEntropyValues) {
      const details = await info.getHighEntropyValues(['architecture', 'bitness', 'platformVersion']).catch(() => ({}));
      canUseLegacyAgent = !details.architecture && !details.bitness && !details.platformVersion;
      if (details.architecture === 'x86' && details.bitness === '64' && Number(details.platformVersion?.split('.')[0]) >= 1) {
        return ['windows-preview', '下载 Windows x64 新版', '如需免安装版，请在下方选择。'];
      }
    }
    if (/Windows NT 6[.]1/i.test(ua)) {
      return [null, '查看 Win7 测试包', 'Windows 7 需要单独的兼容测试包。请在下方预览版中选择。', 'win7'];
    }
    if (canUseLegacyAgent && /Windows NT 10[.]0/i.test(ua) && /Win64; x64/i.test(ua) && !/ARM|AArch64|WOW64/i.test(ua)) {
      return ['windows-preview', '下载 Windows x64 新版', '按浏览器报告的系统和架构匹配。其他版本可在下方选择。'];
    }
    return [null, '查看 Windows 安装包', '无法确认 Windows 版本或架构，请在下方手动选择。'];
  }
  const linux = /Linux/i.test(ua) || info?.platform === 'Linux';
  return [null, '查看可用安装包', linux ? 'Linux 提供自托管服务端，请在下方按服务器架构选择。' : '当前平台没有可自动推荐的客户端，请查看下方支持的平台。'];
}

async function configureDeviceDownload() {
  const button = document.getElementById('device-download');
  const note = document.getElementById('device-download-note');
  const [platform, label, message, section = 'download'] = await devicePackage(navigator);
  const target = platform === 'android-preview'
    ? document.getElementById('android-preview-download')
    : platform === 'windows-preview' ? document.getElementById('windows-preview-download')
    : platform && document.querySelector('[data-package="' + platform + '"]');
  button.textContent = label + ' ↓';
  note.textContent = message;
  if (target) {
    button.href = target.href;
    if (target.hasAttribute('download')) button.download = target.download;
  } else {
    button.href = '#' + section;
    if (section === 'win7') button.addEventListener('click', () => {
      const previews = document.getElementById('preview');
      if (previews) previews.open = true;
      const compatibility = document.getElementById('compatibility-preview');
      if (compatibility) compatibility.open = true;
    });
  }
}

function showPreviewUpdate() {
  const status = document.getElementById('release-status');
  const parse = value => {
    const match = /^(\d{1,6})\.(\d{1,6})\.(\d{1,6})(?:-beta\.(\d{1,6}))?$/.exec(value || '');
    return match && [Number(match[1]), Number(match[2]), Number(match[3]), match[4] === undefined ? Infinity : Number(match[4])];
  };
  const latest = status?.dataset.previewVersion;
  const current = new URLSearchParams(location.search).get('installed');
  const a = parse(current);
  const b = parse(latest);
  if (!a || !b) return;
  const change = a.findIndex((part, i) => part !== b[i]);
  const message = change < 0 ? '已是官网最新预览版'
    : a[change] < b[change] ? '可下载新版 v' + latest : '官网提供 v' + latest + '，无需降级';
  status.textContent = '当前 v' + current + ' · ' + message;
}

showPreviewUpdate();
showRelease().finally(() => configureDeviceDownload());

const webActions = document.getElementById('web-actions');
const webStatus = document.getElementById('web-status');
let webExpiry;
let webRequest = 0;

function closeWebEntry() {
  clearTimeout(webExpiry);
  webActions.hidden = true;
  document.getElementById('web-viewer').removeAttribute('href');
  document.getElementById('web-host').removeAttribute('href');
  webStatus.textContent = '暂未获取到可用的公网入口，页面将自动重试。';
}

async function refreshWebEntry() {
  const request = ++webRequest;
  try {
    const response = await fetch('web-entry.json', { cache: 'no-store' });
    if (!response.ok) throw new Error();
    const entry = await response.json();
    const origin = new URL(entry.origin);
    const remaining = Date.parse(entry.expiresAt) - Date.now();
    if (origin.protocol !== 'https:' || origin.origin !== entry.origin ||
        !(remaining > 0 && remaining <= 600000)) throw new Error();
    if (request !== webRequest) return;
    clearTimeout(webExpiry);
    webExpiry = setTimeout(closeWebEntry, remaining);
    document.getElementById('web-viewer').href = new URL('/viewer', origin).href;
    document.getElementById('web-host').href = new URL('/web', origin).href;
    webActions.hidden = false;
    webStatus.textContent = '公网预览在线';
  } catch {
    if (request === webRequest) closeWebEntry();
  }
}
refreshWebEntry();
setInterval(refreshWebEntry, 60000);
window.addEventListener('pageshow', event => { if (event.persisted) refreshWebEntry(); });

// Open the timeline when navigating directly to its contents.
function revealTimeline() {
  if (location.hash === '#timeline') {
    const timeline = document.getElementById('timeline');
    if (timeline) timeline.open = true;
  }
}
window.addEventListener('hashchange', revealTimeline);
revealTimeline();
