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
  const status = document.getElementById('release-status');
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

showRelease();
