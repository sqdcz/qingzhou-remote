import { packageFilename, RangeUnavailable, readManifest, saveRanges } from './range-download.mjs';

const verified = new Map();
const origin = location.origin;
const statusPanel = document.getElementById('range-download');
const stableVersion = /^\d+\.\d+\.\d+$/;
const previewDirectory = /(?:^|\/)previews\/v\d+\.\d+\.\d+-[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)*\/$/;
const digest = /^[a-f0-9]{64}$/i;

function register(url, sha256, size) {
  const name = packageFilename(url, origin);
  if (name && typeof sha256 === 'string' && digest.test(sha256) &&
      (size === undefined || (Number.isSafeInteger(size) && size > 0))) {
    verified.set(url.href, { url: url.href, name, sha256: sha256.toLowerCase(), size });
  }
}

function registerJson(text, base, directory) {
  const release = JSON.parse(text);
  if (!release || typeof release.version !== 'string') return;
  const root = directory || (stableVersion.test(release.version) && new URL('releases/v' + release.version + '/', base));
  if (!root || (directory && !directory.pathname.endsWith('/v' + release.version + '/'))) return;
  for (const entry of Object.values(release.packages || {})) {
    if (typeof entry?.url !== 'string' || !Number.isSafeInteger(entry.size)) continue;
    let url;
    try {
      url = new URL(entry.url, base);
    } catch {
      continue;
    }
    if (packageFilename(url, origin) && new URL('.', url).href === root.href) register(url, entry.sha256, entry.size);
  }
}

function registerChecksums(text, manifest) {
  const hashes = new Map();
  for (const line of text.split(/\r?\n/)) {
    const fields = /^([a-f0-9]{64})[ \t]+\*?(QingzhouRemote-[A-Za-z0-9.-]+)$/i.exec(line.trim());
    if (!fields) continue;
    const [, sha256, filename] = fields;
    hashes.set(filename, hashes.has(filename) ? null : sha256);
  }
  for (const [filename, sha256] of hashes) register(new URL(filename, manifest), sha256);
}

async function loadPreview(element) {
  const manifest = new URL(element.href);
  if (manifest.origin !== origin || manifest.username || manifest.password || manifest.search || manifest.hash) return;
  const directory = new URL('.', manifest);
  if (!previewDirectory.test(directory.pathname)) return;
  const filename = manifest.pathname.slice(directory.pathname.length);
  if (filename === 'SHA256SUMS.txt') {
    registerChecksums(await readManifest(manifest), manifest);
  } else if (filename === 'download-manifest.json') {
    registerJson(await readManifest(manifest), location.href, directory);
  }
}

function enableDownloads() {
  const status = statusPanel.querySelector('[data-range-status]');
  const fallback = statusPanel.querySelector('[data-range-fallback]');
  const cancel = statusPanel.querySelector('[data-range-cancel]');
  if (!status || !fallback || !cancel) return;
  let controller;

  const stable = new URL('updates.json', location.href);
  readManifest(stable).then(text => registerJson(text, stable)).catch(() => {});
  for (const manifest of document.querySelectorAll('[data-range-manifest][href]')) {
    loadPreview(manifest).catch(() => {});
  }

  const optIn = document.getElementById('parallel-download-opt-in');
  if (!optIn) return;
  optIn.checked = false;
  document.getElementById('parallel-download-choice').hidden = false;
  cancel.addEventListener('click', () => controller?.abort());
  document.addEventListener('click', async event => {
    const link = event.target.closest('a[href]');
    if (!link || link === fallback || event.defaultPrevented || event.button !== 0 ||
        event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    if (!optIn.checked) return;
    const entry = verified.get(link.href);
    if (!entry) return;
    event.preventDefault();
    if (controller) return;

    controller = new AbortController();
    statusPanel.hidden = false;
    fallback.hidden = true;
    fallback.href = entry.url;
    fallback.download = entry.name;
    status.textContent = '请选择保存位置。';
    let picking = true;
    try {
      const handle = await window.showSaveFilePicker({ suggestedName: entry.name });
      picking = false;
      status.textContent = '正在检查服务器的分段下载支持。';
      cancel.hidden = false;
      const started = performance.now();
      let lastPaint = 0;
      await saveRanges(entry, handle, controller.signal, (received, size) => {
        const now = performance.now();
        if (received && received < size && now - lastPaint < 200) return;
        lastPaint = now;
        if (received === size) {
          status.textContent = '正在校验并保存文件。';
        } else {
          const speed = received * 1000 / Math.max(500, now - started) / 1024;
          const rate = speed > 1024 ? (speed / 1024).toFixed(1) + ' MiB/s' : Math.round(speed) + ' KiB/s';
          status.textContent = '正在并行下载 ' + Math.floor(received / size * 100) + '% · ' + rate;
        }
      });
      status.textContent = '文件已校验并保存。';
    } catch (error) {
      if ((picking && error?.name === 'AbortError') || controller.signal.aborted) {
        status.textContent = '已取消下载。';
      } else {
        status.textContent = error instanceof RangeUnavailable || (picking && error?.name === 'SecurityError')
          ? '当前环境不支持并行保存，可使用普通下载。'
          : '并行下载失败，可使用普通下载。';
        fallback.hidden = false;
      }
    } finally {
      cancel.hidden = true;
      controller = undefined;
    }
  });
}

if (statusPanel && typeof window.showSaveFilePicker === 'function') enableDownloads();
